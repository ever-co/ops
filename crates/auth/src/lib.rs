// SPDX-License-Identifier: Apache-2.0
//! Ever Ops sign-in (tier T2).
//!
//! **Identity:** the **magic link** always works; OIDC issuers — Ever ID (ZITADEL) and Rauthy
//! identity (or a self-host's own IdP) — are offered per origin as [`issuers`] configures them, through
//! the relying party in [`oidc`]. Every sign-in method lands on one `users` row through an
//! `identities` row `(issuer url, subject)`: [`redeem_magic_link`] and [`sign_in_federated`].
//!
//! Second factors (api-spec §1.3): [`totp`] — RFC 6238 codes, seeds sealed with
//! XChaCha20-Poly1305 under `EVER_OPS_TOTP_KEY`, one acceptance per time step, recovery codes.
//! API keys (`ops_live_` / `ops_test_` customer, `ops_prov_` provider): [`keys`].
//!
//! Tokens are random 256-bit values shown once; only their SHA-256 is stored. These functions run
//! on the **system** pool (`ever_ops_worker`): the app role has no access to the auth tables.

pub mod issuers;
pub mod keys;
pub mod oidc;
pub mod sealed;
pub mod tokens;
pub mod totp;

use ever_ops_core::principal::{OrgRole, Principal, ProviderRole, TenantScope};
use serde::Serialize;
use sqlx::{PgPool, Row};
use time::OffsetDateTime;
use uuid::Uuid;

/// Magic links live 15 minutes and work once.
pub const MAGIC_LINK_TTL_MINUTES: i32 = 15;
/// Sessions live 30 days (`web`); staff sessions (`admin`) at most 12 hours (api-spec §1.3).
pub const SESSION_TTL_DAYS: i32 = 30;
/// At most this many magic links per e-mail address per 10 minutes (rate limit).
pub const MAGIC_LINKS_PER_EMAIL_PER_10_MIN: i64 = 5;

/// Auth errors.
#[derive(Debug, thiserror::Error)]
pub enum AuthError {
    /// The e-mail address is not plausible.
    #[error("invalid e-mail address")]
    InvalidEmail,
    /// Too many requests for this address.
    #[error("too many sign-in links requested; try again in a few minutes")]
    RateLimited,
    /// The link is unknown, used or expired.
    #[error("this sign-in link is invalid or has expired")]
    InvalidLink,
    /// No such live session (or API key).
    #[error("not signed in")]
    NoSession,
    /// The OIDC issuer is not offered on this origin (`EVER_OPS_OIDC_[ADMIN_]ISSUERS`).
    #[error("sign-in with {0} is not offered here")]
    OidcIssuerUnknown(String),
    /// The sign-in attempt (state cookie) is missing, expired, tampered, or for another issuer,
    /// origin or `state`.
    #[error("this sign-in attempt has expired or does not match; start again")]
    OidcState,
    /// The issuer refused the code, or its ID token failed a check (the reason names the check,
    /// never a token).
    #[error("the identity provider's answer was refused: {0}")]
    OidcRejected(String),
    /// The issuer could not be reached or answered something unusable.
    #[error("the identity provider is unavailable: {0}")]
    OidcUnavailable(String),
    /// The issuer did not vouch for the e-mail address (`email_verified` absent or false).
    #[error("the identity provider has not verified this e-mail address")]
    EmailUnverified,
    /// The identity cannot be linked to the account of its e-mail address without Ever Ops staff
    /// (automatic only for a domain verified by one of the user's orgs), or the account already
    /// holds another identity of this issuer, or the identity was revoked (`409 identity_link_conflict`).
    #[error("this sign-in method belongs to another account; contact Ever Ops support")]
    IdentityLinkConflict,
    /// A staff sign-in of a person who holds no live `platform.*` grant (`403 not_staff`).
    #[error("this account has no Ever Ops staff access")]
    NotStaff,
    /// A second factor is already enrolled (`409 factor_enrolled`).
    #[error("a second factor is already enrolled")]
    FactorEnrolled,
    /// No second factor is enrolled (`403 factor_not_enrolled`).
    #[error("no second factor is enrolled")]
    FactorNotEnrolled,
    /// The code (TOTP or recovery) is wrong, reused or expired (`401 invalid_code`).
    #[error("the code is not valid")]
    InvalidCode,
    /// Second factors are not configured on this instance (`EVER_OPS_TOTP_KEY` unset).
    #[error("second factors are not configured on this instance (EVER_OPS_TOTP_KEY)")]
    TotpUnavailable,
    /// Database failure.
    #[error(transparent)]
    Db(#[from] sqlx::Error),
}

/// Which origin a session belongs to (one cookie per origin, architecture §12 P2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum Origin {
    /// `ops-app.ever.co` (customer app, operator console, provider portal).
    Web,
    /// `ops-admin.ever.co` (staff).
    Admin,
}

impl Origin {
    /// `web` | `admin` (as stored and as sent on the wire).
    #[must_use]
    pub const fn as_db(self) -> &'static str {
        match self {
            Self::Web => "web",
            Self::Admin => "admin",
        }
    }

    fn from_db(raw: &str) -> Self {
        if raw == "admin" {
            Self::Admin
        } else {
            Self::Web
        }
    }
}

/// A new session, returned once.
#[derive(Debug, Clone, Serialize)]
pub struct NewSession {
    /// The raw session token (the web server keeps it in an HTTP-only cookie).
    pub token: String,
    /// Expiry.
    #[serde(with = "time::serde::rfc3339")]
    pub expires_at: OffsetDateTime,
    /// The signed-in user.
    pub user_id: Uuid,
    /// Whether this sign-in created the user.
    pub new_user: bool,
}

/// A live session: the person plus what the session itself proves (origin, second factor).
#[derive(Debug, Clone)]
pub struct SessionContext {
    /// The person.
    pub principal: Principal,
    /// `auth_sessions.id`.
    pub session_id: Uuid,
    /// The origin the session was opened on (`web` = customers and providers, `admin` = staff).
    pub origin: Origin,
    /// When the person authenticated.
    pub auth_time: OffsetDateTime,
    /// When a second factor was last presented on this session.
    pub factor_presented_at: Option<OffsetDateTime>,
    /// Whether the person has a confirmed TOTP factor.
    pub factor_enrolled: bool,
}

/// Normalises an e-mail address (trim + lower case) and checks its shape.
pub fn normalise_email(raw: &str) -> Result<String, AuthError> {
    let email = raw.trim().to_lowercase();
    let valid = email.len() <= 254
        && !email.chars().any(char::is_whitespace)
        && email.split_once('@').is_some_and(|(local, domain)| {
            !local.is_empty()
                && domain.contains('.')
                && !domain.starts_with('.')
                && !domain.ends_with('.')
                && !domain.contains('@')
        });
    if valid {
        Ok(email)
    } else {
        Err(AuthError::InvalidEmail)
    }
}

/// Issues a magic link for `email` on `origin` and returns the raw token (to be mailed, never
/// logged). The link opens a session on that origin only.
pub async fn issue_magic_link(
    sys: &PgPool,
    raw_email: &str,
    origin: Origin,
) -> Result<String, AuthError> {
    let email = normalise_email(raw_email)?;
    let recent: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM login_tokens WHERE email = $1 AND created_at > now() - interval '10 minutes'",
    )
    .bind(&email)
    .fetch_one(sys)
    .await?;
    if recent >= MAGIC_LINKS_PER_EMAIL_PER_10_MIN {
        return Err(AuthError::RateLimited);
    }
    let token = tokens::Token::new(tokens::MAGIC_LINK_PREFIX);
    sqlx::query(
        "INSERT INTO login_tokens (token_sha256, email, expires_at, origin) \
         VALUES ($1, $2, now() + make_interval(mins => $3), $4)",
    )
    .bind(token.sha256.as_slice())
    .bind(&email)
    .bind(MAGIC_LINK_TTL_MINUTES)
    .bind(origin.as_db())
    .execute(sys)
    .await?;
    Ok(token.raw)
}

/// Redeems a magic link: marks it used, finds or creates the user and its `magic_link`
/// identity, and opens a session on `origin`.
pub async fn redeem_magic_link(
    sys: &PgPool,
    raw_token: &str,
    origin: Origin,
    user_agent: Option<&str>,
    ip: Option<&str>,
) -> Result<NewSession, AuthError> {
    let hash = tokens::sha256(raw_token);
    let mut tx = sys.begin().await?;
    let email: Option<String> = sqlx::query_scalar(
        "UPDATE login_tokens SET used_at = now() \
         WHERE token_sha256 = $1 AND used_at IS NULL AND expires_at > now() \
           AND (origin IS NULL OR origin = $2) \
         RETURNING email::text",
    )
    .bind(hash.as_slice())
    .bind(origin.as_db())
    .fetch_optional(&mut *tx)
    .await?;
    let Some(email) = email else {
        return Err(AuthError::InvalidLink);
    };

    let display_name = email.split('@').next().unwrap_or("member").to_owned();
    let row = sqlx::query(
        "INSERT INTO users (email, display_name, last_login_at) VALUES ($1, $2, now()) \
         ON CONFLICT (email) DO UPDATE SET last_login_at = now() \
         RETURNING id, (xmax = 0) AS inserted",
    )
    .bind(&email)
    .bind(&display_name)
    .fetch_one(&mut *tx)
    .await?;
    let user_id: Uuid = row.try_get("id")?;
    let new_user: bool = row.try_get("inserted")?;

    let identity_id: Uuid = sqlx::query_scalar(
        "INSERT INTO identities (user_id, issuer, issuer_url, subject, email_at_link, email_verified, is_primary) \
         VALUES ($1, 'magic_link', 'magic-link', $2, $2, true, \
                 NOT EXISTS (SELECT 1 FROM identities WHERE user_id = $1 AND is_primary AND revoked_at IS NULL)) \
         ON CONFLICT (issuer_url, subject) DO UPDATE SET last_used_at = now() \
         RETURNING id",
    )
    .bind(user_id)
    .bind(&email)
    .fetch_one(&mut *tx)
    .await?;

    let (token, expires_at) = open_session(
        &mut tx,
        &SessionSpec {
            user_id,
            origin,
            issuer: "magic_link",
            identity_id,
            amr: &["email".to_owned()],
            auth_time: None,
            user_agent,
            ip,
        },
    )
    .await?;
    tx.commit().await?;
    Ok(NewSession {
        token,
        expires_at,
        user_id,
        new_user,
    })
}

/// What a new session records.
struct SessionSpec<'a> {
    user_id: Uuid,
    origin: Origin,
    /// `magic_link` | `rauthy` | `ever_id`.
    issuer: &'a str,
    identity_id: Uuid,
    amr: &'a [String],
    /// When the person authenticated (`None` = now).
    auth_time: Option<OffsetDateTime>,
    user_agent: Option<&'a str>,
    ip: Option<&'a str>,
}

/// Inserts a session and returns its raw token (shown once) and expiry. Staff sessions (`admin`) are
/// absolute-capped at 12 h, web sessions at [`SESSION_TTL_DAYS`].
async fn open_session(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    spec: &SessionSpec<'_>,
) -> Result<(String, OffsetDateTime), AuthError> {
    let session = tokens::Token::new(tokens::SESSION_PREFIX);
    let expires_at: OffsetDateTime = sqlx::query_scalar(
        "INSERT INTO auth_sessions (user_id, token_sha256, origin, issuer, identity_id, amr, auth_time, \
                                    expires_at, user_agent, ip) \
         VALUES ($1, $2, $3, $4, $5, $6, coalesce($7, now()), \
                 CASE WHEN $3 = 'admin' THEN now() + interval '12 hours' \
                      ELSE now() + make_interval(days => $8) END, \
                 $9, $10::inet) \
         RETURNING expires_at",
    )
    .bind(spec.user_id)
    .bind(session.sha256.as_slice())
    .bind(spec.origin.as_db())
    .bind(spec.issuer)
    .bind(spec.identity_id)
    .bind(spec.amr)
    .bind(spec.auth_time)
    .bind(SESSION_TTL_DAYS)
    .bind(
        spec.user_agent
            .map(|ua| ua.chars().take(512).collect::<String>()),
    )
    .bind(spec.ip.filter(|s| s.parse::<std::net::IpAddr>().is_ok()))
    .fetch_one(&mut **tx)
    .await?;
    Ok((session.raw, expires_at))
}

/// Signs a person in with a verified OIDC identity ([`oidc::RelyingParty::exchange`]) on `origin`:
/// binds `(issuer url, sub)` to a user and opens the session, exactly as the magic link does.
///
/// - A bound, live identity signs its user in.
/// - An unknown subject whose e-mail has no account creates the user and its identity (`web` only).
/// - An unknown subject whose e-mail has an account links to it only when (api-spec §1.3) that
///   e-mail's domain is verified by one of the user's orgs (`web`), or the account is Ever Ops staff
///   (`admin`, admin-spec §2.1 step 4), and the account holds no other live identity of this issuer;
///   otherwise `409 identity_link_conflict` and nothing is written.
/// - `admin`: the person must hold a live `platform.*` grant (`403 not_staff`, no session, no user
///   created); the second factor follows on the session as for any staff sign-in.
pub async fn sign_in_federated(
    sys: &PgPool,
    who: &oidc::VerifiedIdentity,
    origin: Origin,
    user_agent: Option<&str>,
    ip: Option<&str>,
) -> Result<NewSession, AuthError> {
    let mut tx = sys.begin().await?;
    let bound = sqlx::query(
        "SELECT i.id, i.user_id, i.revoked_at IS NOT NULL AS revoked, u.archived_at IS NOT NULL AS archived \
         FROM identities i JOIN users u ON u.id = i.user_id \
         WHERE i.issuer_url = $1 AND i.subject = $2 FOR UPDATE OF i",
    )
    .bind(&who.issuer_url)
    .bind(&who.subject)
    .fetch_optional(&mut *tx)
    .await?;
    let (user_id, identity_id, new_user) = if let Some(row) = bound {
        if row.try_get::<bool, _>("revoked")? {
            return Err(AuthError::IdentityLinkConflict);
        }
        if row.try_get::<bool, _>("archived")? {
            return Err(AuthError::NoSession);
        }
        let identity_id: Uuid = row.try_get("id")?;
        sqlx::query("UPDATE identities SET last_used_at = now() WHERE id = $1")
            .bind(identity_id)
            .execute(&mut *tx)
            .await?;
        (row.try_get("user_id")?, identity_id, false)
    } else {
        let (user_id, new_user, linked_by) = link_target(&mut tx, who, origin).await?;
        let identity_id: Option<Uuid> = sqlx::query_scalar(
            "INSERT INTO identities (user_id, issuer, issuer_url, subject, email_at_link, email_verified, \
                                     is_primary, linked_by, last_used_at) \
             VALUES ($1, $2::identity_issuer, $3, $4, $5, true, \
                     NOT EXISTS (SELECT 1 FROM identities WHERE user_id = $1 AND is_primary AND revoked_at IS NULL), \
                     $6, now()) \
             ON CONFLICT (issuer_url, subject) DO NOTHING \
             RETURNING id",
        )
        .bind(user_id)
        .bind(&who.issuer_id)
        .bind(&who.issuer_url)
        .bind(&who.subject)
        .bind(&who.email)
        .bind(linked_by)
        .fetch_optional(&mut *tx)
        .await?;
        // a concurrent sign-in bound the subject first: refuse, the next attempt signs in
        let identity_id = identity_id.ok_or(AuthError::IdentityLinkConflict)?;
        (user_id, identity_id, new_user)
    };
    if origin == Origin::Admin && !is_staff(&mut tx, user_id).await? {
        return Err(AuthError::NotStaff);
    }
    sqlx::query("UPDATE users SET last_login_at = now() WHERE id = $1")
        .bind(user_id)
        .execute(&mut *tx)
        .await?;
    let (token, expires_at) = open_session(
        &mut tx,
        &SessionSpec {
            user_id,
            origin,
            issuer: &who.issuer_id,
            identity_id,
            amr: &who.amr,
            auth_time: who.auth_time,
            user_agent,
            ip,
        },
    )
    .await?;
    tx.commit().await?;
    Ok(NewSession {
        token,
        expires_at,
        user_id,
        new_user,
    })
}

/// The user an unbound OIDC subject links to: `(user, created, linked_by)` (see [`sign_in_federated`]).
async fn link_target(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    who: &oidc::VerifiedIdentity,
    origin: Origin,
) -> Result<(Uuid, bool, &'static str), AuthError> {
    let existing = sqlx::query(
        "SELECT id, archived_at IS NOT NULL AS archived FROM users WHERE email = $1::citext FOR UPDATE",
    )
    .bind(&who.email)
    .fetch_optional(&mut **tx)
    .await?;
    let Some(row) = existing else {
        if origin == Origin::Admin {
            // staff accounts are invited, never created by a sign-in
            return Err(AuthError::NotStaff);
        }
        let display_name = who
            .name
            .clone()
            .unwrap_or_else(|| who.email.split('@').next().unwrap_or("member").to_owned());
        let created: Option<Uuid> = sqlx::query_scalar(
            "INSERT INTO users (email, display_name, last_login_at) VALUES ($1, $2, now()) \
             ON CONFLICT (email) DO NOTHING RETURNING id",
        )
        .bind(&who.email)
        .bind(&display_name)
        .fetch_optional(&mut **tx)
        .await?;
        // a concurrent sign-up took the address: refuse, the next attempt links or conflicts properly
        let user_id = created.ok_or(AuthError::IdentityLinkConflict)?;
        return Ok((user_id, true, "self"));
    };
    let user_id: Uuid = row.try_get("id")?;
    if row.try_get::<bool, _>("archived")? {
        return Err(AuthError::NoSession);
    }
    let slot_taken: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM identities \
                        WHERE user_id = $1 AND issuer = $2::identity_issuer AND revoked_at IS NULL)",
    )
    .bind(user_id)
    .bind(&who.issuer_id)
    .fetch_one(&mut **tx)
    .await?;
    if slot_taken {
        return Err(AuthError::IdentityLinkConflict);
    }
    let allowed = match origin {
        Origin::Admin => {
            if !is_staff(tx, user_id).await? {
                return Err(AuthError::NotStaff);
            }
            true
        }
        Origin::Web => {
            let domain = who.email.rsplit_once('@').map_or("", |(_, d)| d);
            sqlx::query_scalar(
                "SELECT EXISTS (SELECT 1 FROM memberships m JOIN organizations o ON o.id = m.org_id \
                                WHERE m.user_id = $1 AND m.archived_at IS NULL AND o.archived_at IS NULL \
                                  AND o.email_domain_verified_at IS NOT NULL \
                                  AND o.email_domain = $2::citext)",
            )
            .bind(user_id)
            .bind(domain)
            .fetch_one(&mut **tx)
            .await?
        }
    };
    if allowed {
        Ok((user_id, false, "email_match"))
    } else {
        Err(AuthError::IdentityLinkConflict)
    }
}

/// Whether the user holds at least one live staff grant (being staff = holding a `platform.*` grant).
async fn is_staff(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    user_id: Uuid,
) -> Result<bool, AuthError> {
    Ok(sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM staff_scope_grants WHERE user_id = $1 AND revoked_at IS NULL)",
    )
    .bind(user_id)
    .fetch_one(&mut **tx)
    .await?)
}

/// Resolves a session token to its context: the person, its tenants, roles and staff scopes,
/// and what this session proved. Staff (`admin`) sessions expire after 2 idle hours, `web`
/// sessions after 7 idle days (api-spec §1.3).
pub async fn resolve_session(sys: &PgPool, raw_token: &str) -> Result<SessionContext, AuthError> {
    if !raw_token.starts_with(tokens::SESSION_PREFIX) {
        return Err(AuthError::NoSession);
    }
    let hash = tokens::sha256(raw_token);
    let row = sqlx::query(
        "UPDATE auth_sessions s SET last_seen_at = now() FROM users u \
         WHERE s.token_sha256 = $1 AND s.revoked_at IS NULL AND s.expires_at > now() \
           AND coalesce(s.last_seen_at, s.created_at) > now() - \
               CASE s.origin WHEN 'admin' THEN interval '2 hours' ELSE interval '7 days' END \
           AND u.id = s.user_id AND u.archived_at IS NULL \
         RETURNING u.id, u.email::text AS email, u.display_name, s.id AS session_id, s.origin, \
                   s.auth_time, s.factor_presented_at, \
                   EXISTS (SELECT 1 FROM user_totp t \
                           WHERE t.user_id = u.id AND t.last_accepted_step IS NOT NULL) AS factor_enrolled",
    )
    .bind(hash.as_slice())
    .fetch_optional(sys)
    .await?;
    let Some(row) = row else {
        return Err(AuthError::NoSession);
    };
    let user_id: Uuid = row.try_get("id")?;
    let principal = principal_for(
        sys,
        user_id,
        row.try_get("email")?,
        row.try_get("display_name")?,
    )
    .await?;
    let origin: String = row.try_get("origin")?;
    Ok(SessionContext {
        principal,
        session_id: row.try_get("session_id")?,
        origin: Origin::from_db(&origin),
        auth_time: row.try_get("auth_time")?,
        factor_presented_at: row.try_get("factor_presented_at")?,
        factor_enrolled: row.try_get("factor_enrolled")?,
    })
}

/// Checks a session without touching it (`last_seen_at` unchanged): what an open event stream re-checks, so a
/// forgotten stream never keeps an idle session alive. The same rules as [`resolve_session`].
///
/// # Errors
/// [`AuthError::NoSession`] when it is revoked, expired or idle; database failures.
pub async fn check_session(sys: &PgPool, raw_token: &str) -> Result<SessionContext, AuthError> {
    if !raw_token.starts_with(tokens::SESSION_PREFIX) {
        return Err(AuthError::NoSession);
    }
    let hash = tokens::sha256(raw_token);
    let row = sqlx::query(
        "SELECT u.id, u.email::text AS email, u.display_name, s.id AS session_id, s.origin,                 s.auth_time, s.factor_presented_at,                 EXISTS (SELECT 1 FROM user_totp t                         WHERE t.user_id = u.id AND t.last_accepted_step IS NOT NULL) AS factor_enrolled          FROM auth_sessions s JOIN users u ON u.id = s.user_id          WHERE s.token_sha256 = $1 AND s.revoked_at IS NULL AND s.expires_at > now()            AND coalesce(s.last_seen_at, s.created_at) > now() -                CASE s.origin WHEN 'admin' THEN interval '2 hours' ELSE interval '7 days' END            AND u.archived_at IS NULL",
    )
    .bind(hash.as_slice())
    .fetch_optional(sys)
    .await?;
    let Some(row) = row else {
        return Err(AuthError::NoSession);
    };
    let user_id: Uuid = row.try_get("id")?;
    let principal = principal_for(
        sys,
        user_id,
        row.try_get("email")?,
        row.try_get("display_name")?,
    )
    .await?;
    let origin: String = row.try_get("origin")?;
    Ok(SessionContext {
        principal,
        session_id: row.try_get("session_id")?,
        origin: Origin::from_db(&origin),
        auth_time: row.try_get("auth_time")?,
        factor_presented_at: row.try_get("factor_presented_at")?,
        factor_enrolled: row.try_get("factor_enrolled")?,
    })
}

/// Builds the principal of a user (system pool: memberships are RLS-protected for the app role).
pub async fn principal_for(
    sys: &PgPool,
    user_id: Uuid,
    email: String,
    display_name: String,
) -> Result<Principal, AuthError> {
    let org_rows = sqlx::query(
        "SELECT m.org_id, m.role::text AS role FROM memberships m JOIN organizations o ON o.id = m.org_id \
         WHERE m.user_id = $1 AND m.archived_at IS NULL AND o.archived_at IS NULL ORDER BY m.org_id",
    )
    .bind(user_id)
    .fetch_all(sys)
    .await?;
    let mut org_roles = Vec::with_capacity(org_rows.len());
    for r in org_rows {
        org_roles.push(OrgRole {
            org_id: r.try_get("org_id")?,
            role: r.try_get("role")?,
        });
    }
    let provider_rows = sqlx::query(
        "SELECT pm.provider_id, pm.role::text AS role, pm.supervised FROM provider_members pm \
         JOIN providers p ON p.id = pm.provider_id \
         WHERE pm.user_id = $1 AND pm.archived_at IS NULL AND p.archived_at IS NULL \
         ORDER BY pm.provider_id, pm.role",
    )
    .bind(user_id)
    .fetch_all(sys)
    .await?;
    let mut provider_roles = Vec::with_capacity(provider_rows.len());
    for r in provider_rows {
        provider_roles.push(ProviderRole {
            provider_id: r.try_get("provider_id")?,
            role: r.try_get("role")?,
            supervised: r.try_get("supervised")?,
        });
    }
    let staff_scopes: Vec<String> = sqlx::query_scalar(
        "SELECT scope FROM staff_scope_grants WHERE user_id = $1 AND revoked_at IS NULL ORDER BY scope",
    )
    .bind(user_id)
    .fetch_all(sys)
    .await?;
    let org_ids: Vec<Uuid> = org_roles.iter().map(|m| m.org_id).collect();
    let mut provider_ids: Vec<Uuid> = provider_roles.iter().map(|m| m.provider_id).collect();
    provider_ids.dedup();
    Ok(Principal {
        user_id,
        email,
        display_name,
        scope: TenantScope {
            org_ids,
            provider_ids,
        },
        staff_scopes,
        org_roles,
        provider_roles,
    })
}

/// Revokes a session (sign-out). Unknown tokens are ignored.
pub async fn revoke_session(sys: &PgPool, raw_token: &str) -> Result<(), AuthError> {
    sqlx::query("UPDATE auth_sessions SET revoked_at = now() WHERE token_sha256 = $1 AND revoked_at IS NULL")
        .bind(tokens::sha256(raw_token).as_slice())
        .execute(sys)
        .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn emails_are_normalised_and_checked() {
        assert_eq!(
            normalise_email("  Owner@Example.COM ").ok(),
            Some("owner@example.com".to_owned())
        );
        for bad in [
            "",
            "x",
            "a@b",
            "@example.com",
            "a b@example.com",
            "a@.com",
            "a@example.",
            "a@b@c.com",
        ] {
            assert!(normalise_email(bad).is_err(), "{bad} should be refused");
        }
    }
}
