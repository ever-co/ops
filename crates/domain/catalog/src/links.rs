// SPDX-License-Identifier: Apache-2.0
//! The provider's Ever Now profile links (api-spec §5A.2 `/catalog/ever-now-links`): one Ever Now
//! account (= one handle) per agent, team or human inside the provider's seller workspace. Created by "List on Ever Now"; read here.

use serde::Serialize;
use sqlx::{PgConnection, Row};
use time::OffsetDateTime;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::CatalogError;

/// An Ever Now profile link as its provider sees it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct ProfileLink {
    /// Id.
    pub id: Uuid,
    /// `agent` | `person` | `team`.
    pub subject_kind: String,
    /// The subject's slug.
    pub subject_slug: String,
    /// The handle in Ever Now's shared handle space.
    pub handle: String,
    /// `agent` | `team` | `human`.
    pub kind: String,
    /// Badges pushed to Ever Now.
    pub badges: Vec<String>,
    /// Ever Now profile URL.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub profile_url: Option<String>,
    /// `requested` | `creating` | `active` | `paused` | `suspended` | `error` | `closed`.
    pub sync_state: String,
    /// Last push to Ever Now.
    #[serde(
        with = "time::serde::rfc3339::option",
        skip_serializing_if = "Option::is_none"
    )]
    #[schema(value_type = Option<String>, format = DateTime)]
    pub last_pushed_at: Option<OffsetDateTime>,
    /// Last mirror read from Ever Now.
    #[serde(
        with = "time::serde::rfc3339::option",
        skip_serializing_if = "Option::is_none"
    )]
    #[schema(value_type = Option<String>, format = DateTime)]
    pub last_mirrored_at: Option<OffsetDateTime>,
    /// The last error, if any.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
}

/// The provider's links.
pub async fn list(
    conn: &mut PgConnection,
    provider_id: Uuid,
) -> Result<Vec<ProfileLink>, CatalogError> {
    let rows = sqlx::query(
        "SELECT l.id, l.subject_kind, coalesce(a.slug, h.slug, t.slug)::text AS subject_slug, l.handle::text AS handle, \
                l.kind, l.badges, l.profile_url, l.sync_state, l.last_pushed_at, l.last_mirrored_at, l.last_error \
         FROM ever_now_profile_links l \
         LEFT JOIN agent_profiles a ON l.subject_kind = 'agent' AND a.id = l.subject_id \
         LEFT JOIN people h ON l.subject_kind = 'person' AND h.id = l.subject_id \
         LEFT JOIN teams t ON l.subject_kind = 'team' AND t.id = l.subject_id \
         WHERE l.provider_id = $1 AND l.provider_id = ANY (app_provider_ids()) AND l.archived_at IS NULL \
         ORDER BY l.subject_kind, l.handle",
    )
    .bind(provider_id)
    .fetch_all(conn)
    .await?;
    rows.iter()
        .map(|r| {
            Ok(ProfileLink {
                id: r.try_get("id")?,
                subject_kind: r.try_get("subject_kind")?,
                subject_slug: r
                    .try_get::<Option<String>, _>("subject_slug")?
                    .unwrap_or_default(),
                handle: r.try_get("handle")?,
                kind: r.try_get("kind")?,
                badges: r.try_get("badges")?,
                profile_url: r.try_get("profile_url")?,
                sync_state: r.try_get("sync_state")?,
                last_pushed_at: r.try_get("last_pushed_at")?,
                last_mirrored_at: r.try_get("last_mirrored_at")?,
                last_error: r.try_get("last_error")?,
            })
        })
        .collect::<Result<_, sqlx::Error>>()
        .map_err(CatalogError::from)
}
