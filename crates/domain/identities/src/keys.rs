// SPDX-License-Identifier: Apache-2.0
//! API keys as their owners manage them (api-spec §5.1 customer keys, §5A.1 provider keys).
//!
//! Runs in a tenant transaction on the app pool: `api_keys` is RLS-scoped (`key_isolation`), so an
//! organization's keys are invisible to a provider and vice versa. The raw key is minted by
//! `ever_ops_auth::keys::mint` and returned once by the API; only its hash and prefix are stored.

use serde::Serialize;
use sqlx::postgres::PgRow;
use sqlx::{PgConnection, Row};
use time::OffsetDateTime;
use utoipa::ToSchema;
use uuid::Uuid;

/// Whose key it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyOwner {
    /// A customer organization.
    Org(Uuid),
    /// A provider.
    Provider(Uuid),
}

/// A key as listed (the raw value is never shown again).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct ApiKey {
    /// Id.
    pub id: Uuid,
    /// Name given at creation.
    pub name: String,
    /// The display prefix (`ops_live_AbCd`).
    pub prefix: String,
    /// The scopes the key carries.
    pub scopes: Vec<String>,
    /// Created.
    #[serde(with = "time::serde::rfc3339")]
    #[schema(value_type = String, format = DateTime)]
    pub created_at: OffsetDateTime,
    /// Last used (refreshed at most every 5 minutes).
    #[serde(
        with = "time::serde::rfc3339::option",
        skip_serializing_if = "Option::is_none"
    )]
    #[schema(value_type = Option<String>, format = DateTime)]
    pub last_used_at: Option<OffsetDateTime>,
    /// Expiry, if any.
    #[serde(
        with = "time::serde::rfc3339::option",
        skip_serializing_if = "Option::is_none"
    )]
    #[schema(value_type = Option<String>, format = DateTime)]
    pub expires_at: Option<OffsetDateTime>,
    /// Revoked (the row is kept: nothing is hard-deleted).
    #[serde(
        with = "time::serde::rfc3339::option",
        skip_serializing_if = "Option::is_none"
    )]
    #[schema(value_type = Option<String>, format = DateTime)]
    pub revoked_at: Option<OffsetDateTime>,
}

const COLUMNS: &str = "id, name, prefix, scopes, created_at, last_used_at, expires_at, revoked_at";

fn key_from(r: &PgRow) -> Result<ApiKey, sqlx::Error> {
    Ok(ApiKey {
        id: r.try_get("id")?,
        name: r.try_get("name")?,
        prefix: r.try_get("prefix")?,
        scopes: r.try_get("scopes")?,
        created_at: r.try_get("created_at")?,
        last_used_at: r.try_get("last_used_at")?,
        expires_at: r.try_get("expires_at")?,
        revoked_at: r.try_get("revoked_at")?,
    })
}

fn owner_filter(owner: KeyOwner) -> (&'static str, Uuid) {
    match owner {
        KeyOwner::Org(id) => ("org_id = $1 AND org_id = ANY (app_org_ids())", id),
        KeyOwner::Provider(id) => (
            "provider_id = $1 AND provider_id = ANY (app_provider_ids())",
            id,
        ),
    }
}

/// The owner's keys, newest first.
pub async fn list(conn: &mut PgConnection, owner: KeyOwner) -> Result<Vec<ApiKey>, sqlx::Error> {
    let (filter, id) = owner_filter(owner);
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "/* tenancy: {filter} names org_id / provider_id and app_*_ids() */ SELECT {COLUMNS} FROM api_keys WHERE {filter} ORDER BY created_at DESC, id"
    )))
    .bind(id)
    .fetch_all(conn)
    .await?;
    rows.iter().map(key_from).collect()
}

/// A minted key to store.
#[derive(Debug, Clone)]
pub struct NewKey<'a> {
    /// Whose key.
    pub owner: KeyOwner,
    /// The person creating it.
    pub created_by: Uuid,
    /// Its name.
    pub name: &'a str,
    /// The display prefix.
    pub prefix: &'a str,
    /// SHA-256 of the raw key.
    pub sha256: &'a [u8; 32],
    /// Scopes.
    pub scopes: &'a [String],
    /// Optional expiry.
    pub expires_at: Option<OffsetDateTime>,
}

/// Stores a minted key.
pub async fn insert(conn: &mut PgConnection, k: &NewKey<'_>) -> Result<ApiKey, sqlx::Error> {
    let NewKey {
        owner,
        created_by,
        name,
        prefix,
        sha256,
        scopes,
        expires_at,
    } = *k;
    let (org_id, provider_id) = match owner {
        KeyOwner::Org(id) => (Some(id), None),
        KeyOwner::Provider(id) => (None, Some(id)),
    };
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "INSERT INTO api_keys (org_id, provider_id, created_by, name, prefix, key_sha256, scopes, expires_at) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8) RETURNING {COLUMNS}"
    )))
    .bind(org_id)
    .bind(provider_id)
    .bind(created_by)
    .bind(name)
    .bind(prefix)
    .bind(sha256.as_slice())
    .bind(scopes)
    .bind(expires_at)
    .fetch_one(conn)
    .await?;
    key_from(&row)
}

/// Revokes a key of `owner` (soft: `revoked_at`); `false` when no such live key is in scope.
pub async fn revoke(
    conn: &mut PgConnection,
    owner: KeyOwner,
    key_id: Uuid,
) -> Result<bool, sqlx::Error> {
    let (filter, id) = owner_filter(owner);
    let done = sqlx::query(sqlx::AssertSqlSafe(format!(
        "/* tenancy: {filter} names org_id / provider_id and app_*_ids() */ UPDATE api_keys SET revoked_at = now() WHERE {filter} AND id = $2 AND revoked_at IS NULL"
    )))
    .bind(id)
    .bind(key_id)
    .execute(conn)
    .await?;
    Ok(done.rows_affected() == 1)
}
