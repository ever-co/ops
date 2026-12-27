// SPDX-License-Identifier: Apache-2.0
//! Customer organizations as their members see and change them (api-spec §5.1).
//!
//! Reads and updates run in a tenant transaction on the app pool: an organization the caller does
//! not belong to does not exist here (T6). Creation runs on the system pool — the new tenant is not
//! in anybody's scope until its first membership row exists.

use serde::{Deserialize, Serialize};
use sqlx::postgres::PgRow;
use sqlx::{PgConnection, Row};
use time::OffsetDateTime;
use utoipa::ToSchema;
use uuid::Uuid;

/// An organization (customer DTO, `Org`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct Org {
    /// Id (UUIDv7, bare on the wire).
    pub id: Uuid,
    /// Slug.
    pub slug: String,
    /// Name.
    pub name: String,
    /// `client` | `internal` (a provider's own dogfooding organization).
    pub kind: String,
    /// `pending_claim` | `active` | `suspended`.
    pub status: String,
    /// Website.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub website: Option<String>,
    /// Whether every member must present a second factor.
    pub require_mfa: bool,
    /// Created.
    #[serde(with = "time::serde::rfc3339")]
    #[schema(value_type = String, format = DateTime)]
    pub created_at: OffsetDateTime,
    /// The revision to send back as `If-Match` (api-spec §1.9).
    pub rev: String,
}

/// A member of an organization (customer DTO, `Member`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct Member {
    /// The member's user id.
    pub user_id: Uuid,
    /// Display name.
    pub display_name: String,
    /// The member's e-mail (visible to the organization's own members).
    pub email: String,
    /// `owner` | `member` | `viewer` | `staff`.
    pub role: String,
    /// When the membership started.
    #[serde(with = "time::serde::rfc3339")]
    #[schema(value_type = String, format = DateTime)]
    pub joined_at: OffsetDateTime,
}

/// What `PATCH /v1/client/orgs/{org}` may change.
#[allow(
    clippy::option_option,
    reason = "PATCH: absent = keep, null = clear (api-spec §1.4)"
)]
#[derive(Debug, Clone, Default, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct OrgPatch {
    /// New name (1–120 characters).
    pub name: Option<String>,
    /// New website (`https://…`); `null` clears it.
    #[serde(default, deserialize_with = "double_option")]
    #[schema(value_type = Option<String>)]
    pub website: Option<Option<String>>,
}

/// `null` → `Some(None)` (clear), absent → `None` (keep): api-spec §1.4.
#[allow(
    clippy::option_option,
    reason = "PATCH: absent = keep, null = clear (api-spec §1.4)"
)]
pub fn double_option<'de, D, T>(de: D) -> Result<Option<Option<T>>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(de).map(Some)
}

/// The revision of a row: its `updated_at` in microseconds (opaque to clients).
#[must_use]
pub fn rev_of(updated_at: OffsetDateTime) -> String {
    (updated_at.unix_timestamp_nanos() / 1_000).to_string()
}

const ORG_COLUMNS: &str =
    "id, slug::text AS slug, name, kind, status, website, require_mfa, created_at, updated_at";

fn org_from(r: &PgRow) -> Result<Org, sqlx::Error> {
    Ok(Org {
        id: r.try_get("id")?,
        slug: r.try_get("slug")?,
        name: r.try_get("name")?,
        kind: r.try_get("kind")?,
        status: r.try_get("status")?,
        website: r.try_get("website")?,
        require_mfa: r.try_get("require_mfa")?,
        created_at: r.try_get("created_at")?,
        rev: rev_of(r.try_get("updated_at")?),
    })
}

/// The organizations in the caller's scope.
pub async fn list(conn: &mut PgConnection) -> Result<Vec<Org>, sqlx::Error> {
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {ORG_COLUMNS} FROM organizations WHERE archived_at IS NULL AND id = ANY (app_org_ids()) ORDER BY slug"
    )))
    .fetch_all(conn)
    .await?;
    rows.iter().map(org_from).collect()
}

/// One organization, `None` when it is not in the caller's scope (→ 404).
pub async fn get(conn: &mut PgConnection, org_id: Uuid) -> Result<Option<Org>, sqlx::Error> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {ORG_COLUMNS} FROM organizations WHERE id = $1 AND id = ANY (app_org_ids()) AND archived_at IS NULL"
    )))
    .bind(org_id)
    .fetch_optional(conn)
    .await?;
    row.as_ref().map(org_from).transpose()
}

/// Why an update did not happen.
#[derive(Debug, thiserror::Error)]
pub enum UpdateError {
    /// Not in the caller's scope.
    #[error("not found")]
    NotFound,
    /// `If-Match` is not the current revision.
    #[error("stale revision; current is {0}")]
    Stale(String),
    /// A field is invalid (`field`, `code`).
    #[error("invalid {0}: {1}")]
    Invalid(&'static str, &'static str),
    /// Database failure.
    #[error(transparent)]
    Db(#[from] sqlx::Error),
}

/// Applies `patch` if `if_match` is the current revision (row locked for the check).
pub async fn update(
    conn: &mut PgConnection,
    org_id: Uuid,
    if_match: &str,
    patch: &OrgPatch,
) -> Result<(Org, Org), UpdateError> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {ORG_COLUMNS} FROM organizations WHERE id = $1 AND id = ANY (app_org_ids()) AND archived_at IS NULL FOR UPDATE"
    )))
    .bind(org_id)
    .fetch_optional(&mut *conn)
    .await?;
    let Some(before) = row.as_ref().map(org_from).transpose()? else {
        return Err(UpdateError::NotFound);
    };
    if before.rev != if_match {
        return Err(UpdateError::Stale(before.rev));
    }
    if let Some(name) = &patch.name
        && (name.trim().is_empty() || name.chars().count() > 120)
    {
        return Err(UpdateError::Invalid("name", "out_of_range"));
    }
    if let Some(Some(site)) = &patch.website
        && !(site.starts_with("https://") || site.starts_with("http://"))
    {
        return Err(UpdateError::Invalid("website", "url_invalid"));
    }
    let website = match &patch.website {
        Some(w) => w.clone(),
        None => before.website.clone(),
    };
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "UPDATE organizations SET name = $2, website = $3 \
         WHERE id = $1 AND id = ANY (app_org_ids()) RETURNING {ORG_COLUMNS}"
    )))
    .bind(org_id)
    .bind(
        patch
            .name
            .as_deref()
            .map_or(before.name.as_str(), str::trim),
    )
    .bind(website)
    .fetch_one(conn)
    .await?;
    Ok((before, org_from(&row)?))
}

/// Derives a slug candidate from a name (`Acme Robotics, Inc.` → `acme-robotics-inc`).
#[must_use]
pub fn slug_from(name: &str) -> String {
    let mut slug = String::new();
    for c in name.trim().to_lowercase().chars() {
        if c.is_ascii_alphanumeric() {
            slug.push(c);
        } else if !slug.ends_with('-') && !slug.is_empty() {
            slug.push('-');
        }
    }
    let slug: String = slug.trim_end_matches('-').chars().take(48).collect();
    if slug.len() < 2 {
        format!("org-{slug}")
    } else {
        slug
    }
}

/// Whether a slug fits `^[a-z0-9][a-z0-9-]{1,62}$`.
#[must_use]
pub fn valid_slug(slug: &str) -> bool {
    let b = slug.as_bytes();
    (2..=63).contains(&b.len())
        && b[0].is_ascii_lowercase() | b[0].is_ascii_digit()
        && b.iter()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'-')
}

/// Creates an organization with `owner` as its owner (system pool; the caller becomes a member).
/// A taken slug gets a short suffix; returns the new organization.
pub async fn create(
    sys: &mut PgConnection,
    name: &str,
    slug: Option<&str>,
    website: Option<&str>,
    owner: Uuid,
) -> Result<Org, UpdateError> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > 120 {
        return Err(UpdateError::Invalid("name", "out_of_range"));
    }
    if let Some(site) = website
        && !(site.starts_with("https://") || site.starts_with("http://"))
    {
        return Err(UpdateError::Invalid("website", "url_invalid"));
    }
    let base = match slug {
        Some(s) if !valid_slug(s) => return Err(UpdateError::Invalid("slug", "enum_invalid")),
        Some(s) => s.to_owned(),
        None => slug_from(name),
    };
    let mut candidate = base.clone();
    for attempt in 0..5 {
        let row = sqlx::query(sqlx::AssertSqlSafe(format!(
            "/* tenancy: creates the tenant (system pool) */ \
             INSERT INTO organizations (slug, name, website, created_via) VALUES ($1, $2, $3, 'direct') \
             ON CONFLICT (slug) DO NOTHING RETURNING {ORG_COLUMNS}"
        )))
        .bind(&candidate)
        .bind(name)
        .bind(website)
        .fetch_optional(&mut *sys)
        .await?;
        if let Some(row) = row {
            let org = org_from(&row)?;
            sqlx::query("INSERT INTO memberships (org_id, user_id, role) VALUES ($1, $2, 'owner')")
                .bind(org.id)
                .bind(owner)
                .execute(&mut *sys)
                .await?;
            return Ok(org);
        }
        if slug.is_some() {
            return Err(UpdateError::Invalid("slug", "taken"));
        }
        let suffix = &Uuid::now_v7().simple().to_string()[28..32];
        candidate = format!(
            "{}-{suffix}{}",
            base.chars().take(56).collect::<String>(),
            if attempt > 2 { "x" } else { "" }
        );
    }
    Err(UpdateError::Invalid("slug", "taken"))
}

/// The members of `org_id` (`None` → not in the caller's scope).
pub async fn members(
    conn: &mut PgConnection,
    org_id: Uuid,
) -> Result<Option<Vec<Member>>, sqlx::Error> {
    if get(conn, org_id).await?.is_none() {
        return Ok(None);
    }
    let rows = sqlx::query(
        "SELECT m.user_id, u.display_name, u.email::text AS email, m.role::text AS role, m.created_at \
         FROM memberships m JOIN users u ON u.id = m.user_id \
         WHERE m.org_id = $1 AND m.archived_at IS NULL ORDER BY m.created_at, m.user_id",
    )
    .bind(org_id)
    .fetch_all(conn)
    .await?;
    rows.into_iter()
        .map(|r| {
            Ok(Member {
                user_id: r.try_get("user_id")?,
                display_name: r.try_get("display_name")?,
                email: r.try_get("email")?,
                role: r.try_get("role")?,
                joined_at: r.try_get("created_at")?,
            })
        })
        .collect::<Result<Vec<_>, sqlx::Error>>()
        .map(Some)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slugs_from_names() {
        assert_eq!(slug_from("Acme Robotics, Inc."), "acme-robotics-inc");
        assert_eq!(slug_from("  X "), "org-x");
        assert!(valid_slug(&slug_from("Ünïcode Ltd")));
        assert!(valid_slug("acme"));
        assert!(!valid_slug("-acme"));
        assert!(!valid_slug("Acme"));
        assert!(!valid_slug("a"));
    }

    #[test]
    fn revisions_are_microseconds() {
        let t = OffsetDateTime::from_unix_timestamp(1_700_000_000)
            .unwrap_or(OffsetDateTime::UNIX_EPOCH);
        assert_eq!(rev_of(t), "1700000000000000");
    }
}
