// SPDX-License-Identifier: Apache-2.0
//! The second factor (api-spec §1.3, §3): RFC 6238 TOTP — HMAC-SHA1, 6 digits, 30-second
//! steps, one step of clock skew either way — required of provider owners, admins and billing
//! members, of operators where the provider says so, and of every Ever Ops staff member.
//!
//! - **Seeds** (160 bits) are sealed with XChaCha20-Poly1305 under `EVER_OPS_TOTP_KEY` (32 bytes,
//!   held outside the database; the user id is the associated data, so a sealed seed copied onto
//!   another user does not open) in `user_totp`.
//! - **One acceptance per time step:** a code is accepted only if its step is newer than the last
//!   accepted one (compare-and-set on `user_totp.last_accepted_step`), so a code cannot be replayed.
//! - **Enrolment** writes the seed; **confirmation** (the first good code) makes it the factor and
//!   returns ten one-time recovery codes (only their SHA-256 is kept); **presenting** a code (or a
//!   recovery code) stamps `auth_sessions.factor_presented_at` on that one session.
//!
//! The RFC 6238 algorithm, implemented here.

use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use hmac::{Hmac, Mac};
use rand::RngCore as _;
use sha1::Sha1;
use sqlx::{PgConnection, Row};
use time::OffsetDateTime;
use uuid::Uuid;

use crate::{AuthError, tokens};

/// Seconds per step.
pub const STEP_SECONDS: i64 = 30;
/// Digits per code.
pub const DIGITS: u32 = 6;
/// Recovery codes handed out at confirmation.
pub const RECOVERY_CODES: usize = 10;

/// The sealing key (`EVER_OPS_TOTP_KEY`).
#[derive(Clone)]
pub struct TotpKey([u8; 32]);

impl std::fmt::Debug for TotpKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("TotpKey(<redacted>)")
    }
}

impl TotpKey {
    /// Parses 32 bytes given as 64 hex characters or as base64 (standard or URL-safe).
    pub fn parse(raw: &str) -> Result<Self, String> {
        let raw = raw.trim();
        let bytes = if raw.len() == 64 && raw.chars().all(|c| c.is_ascii_hexdigit()) {
            hex::decode(raw).map_err(|e| e.to_string())?
        } else {
            STANDARD
                .decode(raw)
                .or_else(|_| URL_SAFE_NO_PAD.decode(raw.trim_end_matches('=')))
                .map_err(|_| "EVER_OPS_TOTP_KEY must be 32 bytes as hex or base64".to_owned())?
        };
        let key: [u8; 32] = bytes
            .try_into()
            .map_err(|_| "EVER_OPS_TOTP_KEY must be exactly 32 bytes".to_owned())?;
        Ok(Self(key))
    }

    fn cipher(&self) -> XChaCha20Poly1305 {
        XChaCha20Poly1305::new((&self.0).into())
    }

    /// A separate 32-byte key for `purpose` (HMAC-SHA256 of the purpose under this key), so other secrets
    /// (e.g. the per-IP hash of public forms) never reuse the sealing key itself.
    #[must_use]
    pub fn derive(&self, purpose: &str) -> [u8; 32] {
        use hmac::Mac as _;
        let mut mac = <hmac::Hmac<sha2::Sha256> as hmac::Mac>::new_from_slice(&self.0)
            .unwrap_or_else(|_| unreachable!("HMAC takes any key length"));
        mac.update(purpose.as_bytes());
        mac.finalize().into_bytes().into()
    }

    fn seal(&self, user_id: Uuid, seed: &[u8]) -> Result<(Vec<u8>, [u8; 24]), AuthError> {
        let mut nonce = [0_u8; 24];
        rand::rng().fill_bytes(&mut nonce);
        let sealed = self
            .cipher()
            .encrypt(
                &XNonce::from(nonce),
                Payload {
                    msg: seed,
                    aad: user_id.as_bytes(),
                },
            )
            .map_err(|_| AuthError::TotpUnavailable)?;
        Ok((sealed, nonce))
    }

    fn open(&self, user_id: Uuid, sealed: &[u8], nonce: &[u8]) -> Result<Vec<u8>, AuthError> {
        let nonce: [u8; 24] = nonce.try_into().map_err(|_| AuthError::InvalidCode)?;
        self.cipher()
            .decrypt(
                &XNonce::from(nonce),
                Payload {
                    msg: sealed,
                    aad: user_id.as_bytes(),
                },
            )
            .map_err(|_| AuthError::InvalidCode)
    }
}

/// The time step of a Unix time.
#[must_use]
pub fn step_of(unix_seconds: i64) -> i64 {
    unix_seconds.div_euclid(STEP_SECONDS)
}

/// The code of `seed` at `step` (RFC 4226 dynamic truncation, [`DIGITS`] digits).
#[must_use]
pub fn code_at(seed: &[u8], step: i64) -> u32 {
    let Ok(mut mac) = <Hmac<Sha1> as Mac>::new_from_slice(seed) else {
        return u32::MAX; // never a valid code: HMAC accepts any key length
    };
    mac.update(&step.to_be_bytes());
    let digest = mac.finalize().into_bytes();
    let offset = usize::from(digest[19] & 0x0f);
    let binary = (u32::from(digest[offset]) & 0x7f) << 24
        | u32::from(digest[offset + 1]) << 16
        | u32::from(digest[offset + 2]) << 8
        | u32::from(digest[offset + 3]);
    binary % 10_u32.pow(DIGITS)
}

/// The step at which `code` is valid around `now_step` (±1), if any.
fn matching_step(seed: &[u8], code: &str, now_step: i64) -> Option<i64> {
    let code = code.trim().replace(' ', "");
    if code.len() != DIGITS as usize || !code.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let wanted: u32 = code.parse().ok()?;
    [now_step - 1, now_step, now_step + 1]
        .into_iter()
        .find(|s| code_at(seed, *s) == wanted)
}

const BASE32: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";

/// RFC 4648 base32 without padding (the `secret=` of an `otpauth://` URI).
#[must_use]
pub fn base32(bytes: &[u8]) -> String {
    let mut out = String::new();
    let (mut buffer, mut bits) = (0_u32, 0_u32);
    for b in bytes {
        buffer = (buffer << 8) | u32::from(*b);
        bits += 8;
        while bits >= 5 {
            out.push(char::from(BASE32[((buffer >> (bits - 5)) & 31) as usize]));
            bits -= 5;
        }
    }
    if bits > 0 {
        out.push(char::from(BASE32[((buffer << (5 - bits)) & 31) as usize]));
    }
    out
}

/// Decodes [`base32`] (case-insensitive, padding and spaces ignored).
#[must_use]
pub fn base32_decode(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let (mut buffer, mut bits) = (0_u32, 0_u32);
    for c in text.chars().filter(|c| !matches!(c, '=' | ' ')) {
        let up = c.to_ascii_uppercase();
        let v = BASE32.iter().position(|b| char::from(*b) == up)?;
        buffer = (buffer << 5) | u32::try_from(v).ok()?;
        bits += 5;
        if bits >= 8 {
            out.push(u8::try_from((buffer >> (bits - 8)) & 0xff).ok()?);
            bits -= 8;
        }
    }
    Some(out)
}

/// What enrolment hands the person once.
#[derive(Debug, Clone)]
pub struct Enrolment {
    /// `otpauth://totp/…` for an authenticator app.
    pub otpauth_uri: String,
    /// The base32 secret (for manual entry).
    pub secret: String,
}

fn url_encode(text: &str) -> String {
    url::form_urlencoded::byte_serialize(text.as_bytes())
        .collect::<String>()
        .replace('+', "%20")
}

/// Starts (or restarts, while unconfirmed) enrolment for `user_id`. `409 factor_enrolled` once a
/// factor is confirmed: a confirmed seed is replaced only by a staff factor reset. Runs in the
/// caller's transaction; a concurrent confirmation holds the factor row, so this waits and then
/// sees it confirmed.
pub async fn enrol(
    conn: &mut PgConnection,
    key: &TotpKey,
    user_id: Uuid,
    account: &str,
    issuer: &str,
) -> Result<Enrolment, AuthError> {
    let mut seed = [0_u8; 20];
    rand::rng().fill_bytes(&mut seed);
    let (sealed, nonce) = key.seal(user_id, &seed)?;
    let row = sqlx::query(
        "INSERT INTO user_totp (user_id, seed_ciphertext, nonce) VALUES ($1, $2, $3) \
         ON CONFLICT (user_id) DO UPDATE SET seed_ciphertext = EXCLUDED.seed_ciphertext, \
           nonce = EXCLUDED.nonce, enrolled_at = now() \
         WHERE user_totp.last_accepted_step IS NULL \
         RETURNING user_id",
    )
    .bind(user_id)
    .bind(sealed)
    .bind(nonce.as_slice())
    .fetch_optional(conn)
    .await?;
    if row.is_none() {
        return Err(AuthError::FactorEnrolled);
    }
    let secret = base32(&seed);
    let label = format!("{}:{}", url_encode(issuer), url_encode(account));
    Ok(Enrolment {
        otpauth_uri: format!(
            "otpauth://totp/{label}?secret={secret}&issuer={}&algorithm=SHA1&digits={DIGITS}&period={STEP_SECONDS}",
            url_encode(issuer)
        ),
        secret,
    })
}

/// Accepts `code` for `user_id` at `now_step`; `confirming` = the first code. The factor row is
/// locked (`FOR UPDATE`) for the rest of the caller's transaction, so a parallel enrolment cannot
/// swap the seed under the check and two parallel confirmations cannot both succeed; the accepted
/// step only moves forward, so a code is never accepted twice.
async fn accept(
    conn: &mut PgConnection,
    key: &TotpKey,
    user_id: Uuid,
    code: &str,
    now_step: i64,
    confirming: bool,
) -> Result<(), AuthError> {
    let row = sqlx::query(
        "SELECT seed_ciphertext, nonce, last_accepted_step FROM user_totp WHERE user_id = $1 FOR UPDATE",
    )
    .bind(user_id)
    .fetch_optional(&mut *conn)
    .await?;
    let Some(row) = row else {
        return Err(AuthError::FactorNotEnrolled);
    };
    let last: Option<i64> = row.try_get("last_accepted_step")?;
    match (confirming, last) {
        (true, Some(_)) => return Err(AuthError::FactorEnrolled),
        (false, None) => return Err(AuthError::FactorNotEnrolled),
        _ => {}
    }
    let sealed: Vec<u8> = row.try_get("seed_ciphertext")?;
    let nonce: Vec<u8> = row.try_get("nonce")?;
    let seed = key.open(user_id, &sealed, &nonce)?;
    let step = matching_step(&seed, code, now_step).ok_or(AuthError::InvalidCode)?;
    if last.is_some_and(|l| step <= l) {
        return Err(AuthError::InvalidCode); // replayed inside its step
    }
    sqlx::query("UPDATE user_totp SET last_accepted_step = $2 WHERE user_id = $1")
        .bind(user_id)
        .bind(step)
        .execute(conn)
        .await?;
    Ok(())
}

async fn stamp_session(
    conn: &mut PgConnection,
    session_id: Uuid,
) -> Result<OffsetDateTime, AuthError> {
    Ok(sqlx::query_scalar(
        "UPDATE auth_sessions SET factor_presented_at = now() WHERE id = $1 RETURNING factor_presented_at",
    )
    .bind(session_id)
    .fetch_one(conn)
    .await?)
}

fn now_step() -> i64 {
    step_of(OffsetDateTime::now_utc().unix_timestamp())
}

/// Confirms enrolment with the first good code (in the caller's transaction): the factor becomes
/// active, any earlier recovery codes are spent, ten new ones are returned once, and the session
/// counts as presented. Nothing of it is visible unless the caller commits.
pub async fn confirm(
    conn: &mut PgConnection,
    key: &TotpKey,
    user_id: Uuid,
    session_id: Uuid,
    code: &str,
) -> Result<Vec<String>, AuthError> {
    accept(conn, key, user_id, code, now_step(), true).await?;
    sqlx::query(
        "UPDATE user_recovery_codes SET used_at = now() WHERE user_id = $1 AND used_at IS NULL",
    )
    .bind(user_id)
    .execute(&mut *conn)
    .await?;
    let mut codes = Vec::with_capacity(RECOVERY_CODES);
    for _ in 0..RECOVERY_CODES {
        let mut raw = [0_u8; 10];
        rand::rng().fill_bytes(&mut raw);
        let text = base32(&raw).to_lowercase();
        let code = format!(
            "{}-{}-{}-{}",
            &text[0..4],
            &text[4..8],
            &text[8..12],
            &text[12..16]
        );
        sqlx::query("INSERT INTO user_recovery_codes (user_id, code_sha256) VALUES ($1, $2)")
            .bind(user_id)
            .bind(tokens::sha256(&code).as_slice())
            .execute(&mut *conn)
            .await?;
        codes.push(code);
    }
    stamp_session(conn, session_id).await?;
    Ok(codes)
}

/// Presents a code on `session_id` (in the caller's transaction): returns when it was stamped.
pub async fn present(
    conn: &mut PgConnection,
    key: &TotpKey,
    user_id: Uuid,
    session_id: Uuid,
    code: &str,
) -> Result<OffsetDateTime, AuthError> {
    accept(conn, key, user_id, code, now_step(), false).await?;
    stamp_session(conn, session_id).await
}

/// Presents a one-time recovery code instead of a TOTP code (in the caller's transaction).
pub async fn recover(
    conn: &mut PgConnection,
    user_id: Uuid,
    session_id: Uuid,
    recovery_code: &str,
) -> Result<OffsetDateTime, AuthError> {
    let normalised = recovery_code.trim().to_lowercase();
    let used = sqlx::query(
        "UPDATE user_recovery_codes SET used_at = now() WHERE user_id = $1 AND code_sha256 = $2 AND used_at IS NULL",
    )
    .bind(user_id)
    .bind(tokens::sha256(&normalised).as_slice())
    .execute(&mut *conn)
    .await?;
    if used.rows_affected() != 1 {
        return Err(AuthError::InvalidCode);
    }
    stamp_session(conn, session_id).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rfc6238_sha1_vectors() {
        // RFC 6238 Appendix B, SHA-1 seed "12345678901234567890", last 6 of the 8-digit values.
        let seed = b"12345678901234567890";
        for (time, eight) in [
            (59_i64, 94_287_082_u32),
            (1_111_111_109, 7_081_804),
            (1_111_111_111, 14_050_471),
            (1_234_567_890, 89_005_924),
            (2_000_000_000, 69_279_037),
        ] {
            assert_eq!(
                code_at(seed, step_of(time)),
                eight % 1_000_000,
                "T = {time}"
            );
        }
    }

    #[test]
    fn skew_window_is_one_step() {
        let seed = [7_u8; 20];
        let at = 1_000_000;
        let code = format!("{:06}", code_at(&seed, at));
        assert_eq!(matching_step(&seed, &code, at), Some(at));
        assert_eq!(matching_step(&seed, &code, at + 1), Some(at));
        assert_eq!(matching_step(&seed, &code, at - 1), Some(at));
        assert_eq!(matching_step(&seed, &code, at + 2), None);
        assert_eq!(matching_step(&seed, "12a456", at), None);
        assert_eq!(matching_step(&seed, "1234567", at), None);
    }

    #[test]
    fn base32_round_trip_and_rfc4648() {
        assert_eq!(base32(b"foobar"), "MZXW6YTBOI");
        for len in 0..24 {
            let bytes: Vec<u8> = (0..len)
                .map(|i| u8::try_from(i * 37 % 256).unwrap_or(0))
                .collect();
            assert_eq!(base32_decode(&base32(&bytes)), Some(bytes));
        }
        assert_eq!(base32_decode("1"), None);
    }

    #[test]
    fn sealed_seeds_open_only_for_their_user() {
        let key = TotpKey([9; 32]);
        let (a, b) = (Uuid::now_v7(), Uuid::now_v7());
        let (sealed, nonce) = key.seal(a, b"seed-seed-seed-seed!").unwrap_or_default();
        assert_eq!(
            key.open(a, &sealed, &nonce).ok().as_deref(),
            Some(&b"seed-seed-seed-seed!"[..])
        );
        assert!(
            key.open(b, &sealed, &nonce).is_err(),
            "AAD binds the seed to its user"
        );
        assert!(TotpKey::parse(&"ab".repeat(32)).is_ok());
        assert!(TotpKey::parse(&STANDARD.encode([1_u8; 32])).is_ok());
        assert!(TotpKey::parse("short").is_err());
        assert_eq!(format!("{key:?}"), "TotpKey(<redacted>)");
    }
}
