// SPDX-License-Identifier: Apache-2.0
//! Linked profiles + operational definitions (tier T3; catalogue-spec §1–§4, §9; api-spec §4.1,
//! §5A.2, §6.2): people, agents (operated / automated), the read-only Ever Now listing mirror and
//! the Ever Now profile links. Teams live in `ever-ops-domain-teams`.
//!
//! **No price of its own (Now-vs-Ops).** Nothing here writes a price; the only prices Ever Ops holds are
//! rows of `ever_now_price_mirror`, read through `ever_now_listing_current` with their `read_at`
//! ([`mirror`]). Public reads ([`public`]) carry no price and no availability.
//!
//! Provider reads and writes run in a provider-scoped tenant transaction (`app.provider_ids =
//! {provider}`): the catalogue RLS policies let a provider see and change its own rows only; the
//! same-provider triggers refuse a team member, operator or default operator of another provider.
//! Public reads run with no tenant at all and filter published + approved + active explicitly
//! (defence in depth over the catalogue policies).

#![allow(
    clippy::struct_excessive_bools,
    reason = "the DTOs carry the API's boolean flags (featured, listed, managed …)"
)]

pub mod agents;
pub mod evernow;
pub mod links;
pub mod lock;
pub mod mirror;
pub mod people;
pub mod policy;
pub mod public;
pub mod releases;
pub mod roster;
pub mod staff;

use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use utoipa::ToSchema;
use uuid::Uuid;

/// Catalogue errors.
#[derive(Debug, thiserror::Error)]
pub enum CatalogError {
    /// Not in the caller's scope.
    #[error("not found")]
    NotFound,
    /// `If-Match` is not the current revision.
    #[error("stale revision; current is {0}")]
    Stale(String),
    /// A field is invalid (`field`, `code`, message).
    #[error("invalid {0}: {2}")]
    Invalid(&'static str, &'static str, String),
    /// The slug is taken (people, agents and teams share Ever Now's handle space).
    #[error("slug taken")]
    SlugTaken,
    /// A referenced person / agent belongs to another provider.
    #[error("{0}")]
    ProviderMismatch(String),
    /// Switching to Automated without the provider's explicit acceptance.
    #[error("automated agents need the provider's acceptance of responsibility")]
    UnmanagedNotAccepted,
    /// A state refusal (`{state}`).
    #[error("{0}")]
    InvalidState(String),
    /// A value that must be unique is already in use (not a slug: `repo_full_name` …).
    #[error("{0} is already in use")]
    Taken(String),
    /// A team change or publication that the composition guard refuses (`checks`).
    #[error("the team's composition guard failed")]
    TeamIncomplete(Vec<String>),
    /// Database failure.
    #[error(transparent)]
    Db(sqlx::Error),
}

impl From<sqlx::Error> for CatalogError {
    fn from(err: sqlx::Error) -> Self {
        if let sqlx::Error::Database(db) = &err {
            let msg = db.message().to_owned();
            if db.code().as_deref() == Some("23505") {
                // Only a slug collision says "slug taken"; any other unique value names its column
                // (never the row that holds it: that row may be another provider's).
                let constraint = db.constraint().unwrap_or_default();
                if constraint.is_empty() || constraint.contains("slug") {
                    return Self::SlugTaken;
                }
                let field = ["repo_full_name", "handle", "email", "workspace_ref"]
                    .into_iter()
                    .find(|f| constraint.contains(f))
                    .unwrap_or("value");
                return Self::Taken(field.to_owned());
            }
            if msg.contains("belongs to provider")
                || msg.contains("does not exist") && msg.contains("person")
            {
                return Self::ProviderMismatch(msg);
            }
            if db.code().as_deref() == Some("23514") || db.code().as_deref() == Some("P0001") {
                return Self::Invalid("body", "out_of_range", msg);
            }
        }
        Self::Db(err)
    }
}

/// The revision of a row: its `updated_at` in microseconds (opaque to clients).
#[must_use]
pub fn rev_of(updated_at: OffsetDateTime) -> String {
    (updated_at.unix_timestamp_nanos() / 1_000).to_string()
}

/// A person, as referenced from an agent or team (slug + display name).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct PersonRef {
    /// The person's slug.
    pub slug: String,
    /// "Rhea S.".
    pub display: String,
}

/// An avatar pair (paths of the light and the optional dark variant).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct Avatar {
    /// The light variant.
    pub light: String,
    /// The dark variant.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dark: Option<String>,
}

/// The Ever Now link of a profile (the commerce surface: hire, trial slot, top-ups happen there).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct EverNowLink {
    /// The handle in Ever Now's shared handle space.
    pub handle: String,
    /// The public profile URL on Ever Now (once the account exists).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub profile_url: Option<String>,
    /// `agent` | `team` | `human`.
    pub kind: String,
    /// `agent`, `operated` (the small label "Ops", label Operated), `automated`, `team`, `human`.
    pub badges: Vec<String>,
    /// `requested` | `creating` | `active` | `paused` | `suspended` | `error` | `closed`.
    pub sync_state: String,
}

/// The publication states a provider sees (`draft` | `published` | `hidden` | `archived`) and the
/// moderation states (`pending` | `approved` | `changes_requested` | `hidden`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct Publication {
    /// Publication state.
    pub state: String,
    /// Moderation state.
    pub moderation: String,
}

/// Text of a `tr` JSON object (`{en:{…}}`).
pub(crate) fn tr_str(tr: &serde_json::Value, field: &str) -> String {
    tr.get("en")
        .and_then(|en| en.get(field))
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default()
        .to_owned()
}

/// A list of strings of a `tr` JSON object.
pub(crate) fn tr_list(tr: &serde_json::Value, field: &str) -> Vec<String> {
    tr.get("en")
        .and_then(|en| en.get(field))
        .and_then(serde_json::Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(serde_json::Value::as_str)
                .map(ToOwned::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

/// Whether a slug fits `^[a-z0-9][a-z0-9-]{1,62}$`.
#[must_use]
pub fn valid_slug(slug: &str) -> bool {
    let b = slug.as_bytes();
    (2..=63).contains(&b.len())
        && (b[0].is_ascii_lowercase() || b[0].is_ascii_digit())
        && b.iter()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'-')
}

/// The Ever Now link of a subject, if any (RLS decides visibility).
pub(crate) async fn link_of(
    conn: &mut sqlx::PgConnection,
    kind: &str,
    subject: Uuid,
) -> Result<Option<EverNowLink>, sqlx::Error> {
    use sqlx::Row as _;
    let row = sqlx::query(
        "SELECT handle::text AS handle, profile_url, kind, badges, sync_state FROM ever_now_profile_links \
         WHERE subject_kind = $1 AND subject_id = $2 AND archived_at IS NULL \
           AND (provider_id = ANY (app_provider_ids()) OR catalogue_subject_public(subject_kind, subject_id))",
    )
    .bind(kind)
    .bind(subject)
    .fetch_optional(conn)
    .await?;
    row.map(|r| {
        Ok(EverNowLink {
            handle: r.try_get("handle")?,
            profile_url: r.try_get("profile_url")?,
            kind: r.try_get("kind")?,
            badges: r.try_get("badges")?,
            sync_state: r.try_get("sync_state")?,
        })
    })
    .transpose()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slugs() {
        assert!(valid_slug("jolt-crane"));
        assert!(!valid_slug("Jolt"));
        assert!(!valid_slug("-x"));
    }
}
