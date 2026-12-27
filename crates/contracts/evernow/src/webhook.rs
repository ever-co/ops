// SPDX-License-Identifier: Apache-2.0
//! Standard Webhooks signing (`webhook-id`, `webhook-timestamp`, `webhook-signature:
//! v1,<base64 HMAC-SHA256("{id}.{timestamp}.{body}")>`, 5-minute tolerance; the secret is `whsec_` +
//! base64 key bytes). Ever Now (and `ever-now-fake`) sign; Ever Ops's `hooks` role verifies.

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use hmac::{Hmac, Mac};
use sha2::Sha256;

/// How far a delivery's timestamp may be from now (seconds).
pub const TOLERANCE_SECS: i64 = 300;

/// Why a delivery is refused.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum VerifyError {
    /// A header is missing or malformed.
    #[error("missing or malformed {0}")]
    Header(&'static str),
    /// Outside the tolerance window.
    #[error("stale or future timestamp")]
    Stale,
    /// No signature matches.
    #[error("no signature matches")]
    Signature,
    /// The secret is not `whsec_<base64>`.
    #[error("the signing secret is malformed")]
    Secret,
}

fn key_of(secret: &str) -> Result<Vec<u8>, VerifyError> {
    let b64 = secret.strip_prefix("whsec_").unwrap_or(secret);
    STANDARD.decode(b64).map_err(|_| VerifyError::Secret)
}

/// The `v1,<base64>` signature of a delivery.
///
/// # Errors
/// [`VerifyError::Secret`] for a malformed secret.
pub fn sign(secret: &str, id: &str, timestamp: i64, body: &[u8]) -> Result<String, VerifyError> {
    let key = key_of(secret)?;
    let mut mac = Hmac::<Sha256>::new_from_slice(&key).map_err(|_| VerifyError::Secret)?;
    mac.update(format!("{id}.{timestamp}.").as_bytes());
    mac.update(body);
    Ok(format!(
        "v1,{}",
        STANDARD.encode(mac.finalize().into_bytes())
    ))
}

/// Verifies a delivery: the timestamp within [`TOLERANCE_SECS`] of `now` and one of the
/// space-separated `v1,` signatures matching (constant-time compare).
///
/// # Errors
/// [`VerifyError`].
pub fn verify(
    secret: &str,
    id: Option<&str>,
    timestamp: Option<&str>,
    signatures: Option<&str>,
    body: &[u8],
    now: i64,
) -> Result<(), VerifyError> {
    let id = id
        .filter(|s| !s.is_empty())
        .ok_or(VerifyError::Header("webhook-id"))?;
    if id.len() > MAX_ID_LEN {
        return Err(VerifyError::Header("webhook-id"));
    }
    let ts: i64 = timestamp
        .and_then(|t| t.parse().ok())
        .ok_or(VerifyError::Header("webhook-timestamp"))?;
    if now.abs_diff(ts) > TOLERANCE_SECS.unsigned_abs() {
        return Err(VerifyError::Stale);
    }
    let signatures = signatures
        .filter(|s| s.len() <= MAX_SIGNATURE_HEADER)
        .ok_or(VerifyError::Header("webhook-signature"))?;
    let candidates: Vec<&str> = signatures.split_whitespace().collect();
    if candidates.len() > MAX_SIGNATURES {
        return Err(VerifyError::Header("webhook-signature"));
    }
    // the body is hashed once; each candidate only finalises a copy of that state (constant-time compare)
    let key = key_of(secret)?;
    let mut mac = Hmac::<Sha256>::new_from_slice(&key).map_err(|_| VerifyError::Secret)?;
    mac.update(format!("{id}.{ts}.").as_bytes());
    mac.update(body);
    for sig in candidates {
        let Some(b64) = sig.strip_prefix("v1,") else {
            continue;
        };
        let Ok(given) = STANDARD.decode(b64) else {
            continue;
        };
        if mac.clone().verify_slice(&given).is_ok() {
            return Ok(());
        }
    }
    Err(VerifyError::Signature)
}

/// At most this many space-separated signatures (secret rotation needs two or three).
pub const MAX_SIGNATURES: usize = 8;
/// The longest `webhook-signature` header accepted (bytes).
pub const MAX_SIGNATURE_HEADER: usize = 1024;
/// The longest `webhook-id` accepted (bytes).
pub const MAX_ID_LEN: usize = 256;

/// A new random secret (`whsec_` + 32 random bytes, base64).
#[must_use]
pub fn new_secret(random: &[u8; 32]) -> String {
    format!("whsec_{}", STANDARD.encode(random))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_and_controls() {
        let secret = new_secret(&[7; 32]);
        let body = br#"{"id":"01J","type":"listing.updated"}"#;
        let sig = sign(&secret, "msg_1", 1_700_000_000, body).unwrap_or_default();
        assert!(
            verify(
                &secret,
                Some("msg_1"),
                Some("1700000000"),
                Some(&sig),
                body,
                1_700_000_100
            )
            .is_ok()
        );
        // tampered body, other id, stale, other secret, no header
        assert_eq!(
            verify(
                &secret,
                Some("msg_1"),
                Some("1700000000"),
                Some(&sig),
                b"{}",
                1_700_000_100
            ),
            Err(VerifyError::Signature)
        );
        assert_eq!(
            verify(
                &secret,
                Some("msg_2"),
                Some("1700000000"),
                Some(&sig),
                body,
                1_700_000_100
            ),
            Err(VerifyError::Signature)
        );
        assert_eq!(
            verify(
                &secret,
                Some("msg_1"),
                Some("1700000000"),
                Some(&sig),
                body,
                1_700_000_400
            ),
            Err(VerifyError::Stale)
        );
        let other = new_secret(&[8; 32]);
        assert_eq!(
            verify(
                &other,
                Some("msg_1"),
                Some("1700000000"),
                Some(&sig),
                body,
                1_700_000_100
            ),
            Err(VerifyError::Signature)
        );
        assert_eq!(
            verify(
                &secret,
                Some("msg_1"),
                Some("1700000000"),
                None,
                body,
                1_700_000_100
            ),
            Err(VerifyError::Header("webhook-signature"))
        );
        // several signatures: any one matching is enough (secret rotation)
        let both = format!("v1,AAAA {sig}");
        assert!(
            verify(
                &secret,
                Some("msg_1"),
                Some("1700000000"),
                Some(&both),
                body,
                1_700_000_000
            )
            .is_ok()
        );
    }

    #[test]
    fn bounded_work_and_extreme_timestamps() {
        let secret = new_secret(&[7; 32]);
        let body = br#"{"id":"01J","type":"listing.updated"}"#;
        let sig = sign(&secret, "msg_1", 1_700_000_000, body).unwrap_or_default();
        // bounded work: too many candidates or too long a header is refused before any hashing
        let many = format!("{} {sig}", ["v1,AAAA"; MAX_SIGNATURES].join(" "));
        assert_eq!(
            verify(
                &secret,
                Some("msg_1"),
                Some("1700000000"),
                Some(&many),
                body,
                1_700_000_000
            ),
            Err(VerifyError::Header("webhook-signature"))
        );
        let long = format!("{} {sig}", "x".repeat(MAX_SIGNATURE_HEADER));
        assert_eq!(
            verify(
                &secret,
                Some("msg_1"),
                Some("1700000000"),
                Some(&long),
                body,
                1_700_000_000
            ),
            Err(VerifyError::Header("webhook-signature"))
        );
        // an extreme timestamp is stale, never an overflow
        assert_eq!(
            verify(
                &secret,
                Some("msg_1"),
                Some(&i64::MIN.to_string()),
                Some(&sig),
                body,
                1_700_000_000
            ),
            Err(VerifyError::Stale)
        );
    }
}
