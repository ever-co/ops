// SPDX-License-Identifier: Apache-2.0
//! Ever Ops staff over every provider's catalogue (api-spec §6.2, §6.10; catalogue-spec §9.3): the list
//! across providers and the moderation decision (approve / request changes / hide). Prices are never
//! moderated by Ever Ops (they are Ever Now's). System pool; the caller audits.

use serde::{Deserialize, Serialize};
use sqlx::{PgConnection, Row};
use time::OffsetDateTime;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::CatalogError;

/// One catalogue entry as staff see it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct StaffEntry {
    /// Id.
    pub id: Uuid,
    /// `agents` | `humans` | `teams`.
    pub kind: String,
    /// The provider's slug.
    pub provider: String,
    /// The entry's slug.
    pub slug: String,
    /// Name.
    pub name: String,
    /// Publication state.
    pub publication: String,
    /// Moderation state.
    pub moderation: String,
    /// Last change.
    #[serde(with = "time::serde::rfc3339")]
    #[schema(value_type = String, format = DateTime)]
    pub updated_at: OffsetDateTime,
}

/// The table and name column of a catalogue kind.
fn table(kind: &str) -> Result<(&'static str, &'static str), CatalogError> {
    match kind {
        "agents" => Ok(("agent_profiles", "name")),
        "humans" => Ok(("people", "display_name")),
        "teams" => Ok(("teams", "name")),
        _ => Err(CatalogError::NotFound),
    }
}

/// Every provider's entries of `kind` (filters: provider slug, moderation state).
pub async fn list(
    sys: &mut PgConnection,
    kind: &str,
    provider: Option<&str>,
    moderation: Option<&str>,
) -> Result<Vec<StaffEntry>, CatalogError> {
    let (table, name) = table(kind)?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "/* tenancy: staff read through the system pool (security-spec §6.2.3) */ \
         SELECT e.id, p.slug::text AS provider, e.slug::text AS slug, e.{name} AS name, e.publication::text AS publication, \
                e.moderation::text AS moderation, e.updated_at \
         FROM {table} e JOIN providers p ON p.id = e.provider_id \
         WHERE e.archived_at IS NULL AND ($1::text IS NULL OR p.slug = $1) AND ($2::text IS NULL OR e.moderation::text = $2) \
         ORDER BY p.slug, e.slug"
    )))
    .bind(provider)
    .bind(moderation)
    .fetch_all(sys)
    .await?;
    rows.iter()
        .map(|r| {
            Ok(StaffEntry {
                id: r.try_get("id")?,
                kind: kind.to_owned(),
                provider: r.try_get("provider")?,
                slug: r.try_get("slug")?,
                name: r.try_get("name")?,
                publication: r.try_get("publication")?,
                moderation: r.try_get("moderation")?,
                updated_at: r.try_get("updated_at")?,
            })
        })
        .collect::<Result<_, sqlx::Error>>()
        .map_err(CatalogError::from)
}

/// A moderation decision.
#[derive(Debug, Clone, Deserialize, Serialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct Decision {
    /// `approve` | `request_changes` | `hide`.
    pub decision: String,
    /// A note for the provider (required for `request_changes` and `hide`).
    #[serde(default)]
    pub note: Option<String>,
}

/// Applies a decision; returns `(id, provider_id, publication, moderation)`. `hide` also unpublishes.
pub async fn moderate(
    sys: &mut PgConnection,
    kind: &str,
    slug: &str,
    d: &Decision,
) -> Result<(Uuid, Uuid, String, String), CatalogError> {
    let (table, _) = table(kind)?;
    let target = match d.decision.as_str() {
        "approve" => "approved",
        "request_changes" => "changes_requested",
        "hide" => "hidden",
        _ => {
            return Err(CatalogError::Invalid(
                "decision",
                "enum_invalid",
                "decision is approve, request_changes or hide".to_owned(),
            ));
        }
    };
    if target != "approved" && d.note.as_deref().is_none_or(|n| n.trim().is_empty()) {
        return Err(CatalogError::Invalid(
            "note",
            "comment_required",
            "say what the provider should change".to_owned(),
        ));
    }
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "/* tenancy: staff moderation through the system pool */ \
         UPDATE {table} SET moderation = $2::moderation_state, \
           publication = CASE WHEN $2 = 'hidden' THEN 'hidden'::publication_state ELSE publication END \
         WHERE slug = $1 AND archived_at IS NULL \
         RETURNING id, provider_id, publication::text AS publication, moderation::text AS moderation"
    )))
    .bind(slug)
    .bind(target)
    .fetch_optional(sys)
    .await?;
    let Some(r) = row else {
        return Err(CatalogError::NotFound);
    };
    Ok((
        r.try_get("id")?,
        r.try_get("provider_id")?,
        r.try_get("publication")?,
        r.try_get("moderation")?,
    ))
}
