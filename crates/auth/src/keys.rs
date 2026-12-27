// SPDX-License-Identifier: Apache-2.0
//! API keys (api-spec §1.3): `ops_live_` / `ops_test_` keys belong to one customer organization,
//! `ops_prov_` keys to one provider. A key is 256 random bits shown once; only its SHA-256 and a
//! short display prefix are stored (`api_keys`). Keys carry an explicit scope list; customer keys
//! are refused on session-only routes (`403 key_not_allowed`), provider keys never carry the
//! scopes that need a person (members, payout accounts, console, attach).
//!
//! Resolution runs on the system pool (the app role reads `api_keys` only inside its tenant).

use sqlx::{PgPool, Row};
use time::OffsetDateTime;
use uuid::Uuid;

use crate::AuthError;
use crate::tokens::{self, Token};

/// Prefix of customer keys.
pub const CUSTOMER_LIVE_PREFIX: &str = "ops_live_";
/// Prefix of customer test keys (Ever Ops moves no money: a test key is just another customer key).
pub const CUSTOMER_TEST_PREFIX: &str = "ops_test_";
/// Prefix of provider keys.
pub const PROVIDER_PREFIX: &str = "ops_prov_";

/// The closed customer key scopes (api-spec §1.3.3).
pub const CUSTOMER_KEY_SCOPES: [&str; 10] = [
    "engagements:read",
    "instances:read",
    "instances:control",
    "tasks:read",
    "diary:read",
    "approvals:decide",
    "billing:read",
    "audit:read",
    "exports:create",
    "webhooks:manage",
];

/// Provider scopes a key may never carry (they need a person: api-spec §1.3).
pub const PROVIDER_SCOPES_NEVER_ON_KEYS: [&str; 4] = [
    "provider.members.manage",
    "provider.payouts.manage",
    "provider.console.operate",
    "provider.instances.attach",
];

/// What a key resolves to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyContext {
    /// `api_keys.id`.
    pub id: Uuid,
    /// The customer organization (customer keys).
    pub org_id: Option<Uuid>,
    /// The provider (provider keys).
    pub provider_id: Option<Uuid>,
    /// The scopes the key carries.
    pub scopes: Vec<String>,
    /// The person who created it.
    pub created_by: Uuid,
}

impl KeyContext {
    /// Whether the key carries `scope`.
    #[must_use]
    pub fn has(&self, scope: &str) -> bool {
        self.scopes.iter().any(|s| s == scope)
    }
}

/// A freshly minted key: the raw value (shown once) and what is stored.
#[derive(Debug, Clone)]
pub struct MintedKey {
    /// The raw key.
    pub raw: String,
    /// The display prefix (`ops_live_AbCd`).
    pub prefix: String,
    /// SHA-256 of the raw key.
    pub sha256: [u8; 32],
}

/// Mints a key with `prefix` (one of the three prefixes above).
#[must_use]
pub fn mint(prefix: &str) -> MintedKey {
    let token = Token::new(prefix);
    let shown = token.raw.chars().take(prefix.len() + 4).collect();
    MintedKey {
        raw: token.raw,
        prefix: shown,
        sha256: token.sha256,
    }
}

/// Whether a bearer value looks like an API key (any of the prefixes).
#[must_use]
pub fn is_api_key(raw: &str) -> bool {
    [CUSTOMER_LIVE_PREFIX, CUSTOMER_TEST_PREFIX, PROVIDER_PREFIX]
        .iter()
        .any(|p| raw.starts_with(p))
}

/// Resolves a raw key (system pool). Revoked, expired and unknown keys, and keys of an archived
/// organization or provider, are all `NoSession`. `last_used_at` is refreshed at most every 5 min.
pub async fn resolve(sys: &PgPool, raw: &str) -> Result<KeyContext, AuthError> {
    if !is_api_key(raw) {
        return Err(AuthError::NoSession);
    }
    let row = sqlx::query(
        "SELECT k.id, k.org_id, k.provider_id, k.scopes, k.created_by, k.last_used_at FROM api_keys k \
         LEFT JOIN organizations o ON o.id = k.org_id LEFT JOIN providers p ON p.id = k.provider_id \
         WHERE k.key_sha256 = $1 AND k.revoked_at IS NULL AND (k.expires_at IS NULL OR k.expires_at > now()) \
           AND (k.org_id IS NULL OR o.archived_at IS NULL) AND (k.provider_id IS NULL OR p.archived_at IS NULL)",
    )
    .bind(tokens::sha256(raw).as_slice())
    .fetch_optional(sys)
    .await?;
    let Some(row) = row else {
        return Err(AuthError::NoSession);
    };
    let ctx = KeyContext {
        id: row.try_get("id")?,
        org_id: row.try_get("org_id")?,
        provider_id: row.try_get("provider_id")?,
        scopes: row.try_get("scopes")?,
        created_by: row.try_get("created_by")?,
    };
    // Prefix and owner kind must agree (a provider prefix on a customer row is a forgery).
    let prefix_ok = if raw.starts_with(PROVIDER_PREFIX) {
        ctx.provider_id.is_some()
    } else {
        ctx.org_id.is_some()
    };
    if !prefix_ok {
        return Err(AuthError::NoSession);
    }
    let last: Option<OffsetDateTime> = row.try_get("last_used_at")?;
    if last.is_none_or(|t| OffsetDateTime::now_utc() - t > time::Duration::minutes(5)) {
        sqlx::query("/* tenancy: system pool, the resolved key's own row */ UPDATE api_keys SET last_used_at = now() WHERE id = $1")
            .bind(ctx.id)
            .execute(sys)
            .await?;
    }
    Ok(ctx)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn minted_keys_are_prefixed_and_hashed() {
        let k = mint(PROVIDER_PREFIX);
        assert!(k.raw.starts_with(PROVIDER_PREFIX));
        assert_eq!(k.prefix.len(), PROVIDER_PREFIX.len() + 4);
        assert!(k.raw.starts_with(&k.prefix));
        assert_eq!(tokens::sha256(&k.raw), k.sha256);
        assert!(is_api_key(&k.raw));
        assert!(!is_api_key("ops_sess_x"));
    }
}
