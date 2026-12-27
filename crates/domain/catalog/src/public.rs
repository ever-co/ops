// SPDX-License-Identifier: Apache-2.0
//! Public reads of the catalogue (api-spec §4.1, §4.4a; catalogue-spec §2, §7): the **operational
//! facts** of published, moderation-approved profiles of active providers, and their Ever Now links.
//! **No price and no availability**: third-party pages take those from Ever Now's embed API.
//!
//! Runs with no tenant in scope (`app.org_ids = app.provider_ids = {}`): the catalogue RLS policies
//! show published + approved rows only, and every query repeats the filters explicitly.

use serde::Serialize;
use serde_json::Value;
use sqlx::postgres::PgRow;
use sqlx::{PgConnection, Row};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::agents::TrackRecord;
use crate::{Avatar, CatalogError, EverNowLink, PersonRef, tr_list, tr_str};

/// "operated by …" on every public object.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct ProviderRef {
    /// The provider's slug.
    pub slug: String,
    /// Its display name.
    pub name: String,
    /// Its website.
    pub website_url: String,
}

/// How many published profiles a provider shows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct Counts {
    /// Agents.
    pub agents: i64,
    /// Humans.
    pub humans: i64,
    /// Teams.
    pub teams: i64,
}

/// A provider's public card.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct PublicProvider {
    /// Slug.
    pub slug: String,
    /// Display name.
    pub name: String,
    /// Website.
    pub website_url: String,
    /// Tagline.
    pub tagline: String,
    /// About.
    pub about: String,
    /// Published profiles.
    pub counts: Counts,
}

/// A team an agent or person belongs to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct TeamRef {
    /// Slug.
    pub slug: String,
    /// Name.
    pub name: String,
}

/// An agent's public card (no price, no availability).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct AgentCard {
    /// Slug.
    pub slug: String,
    /// Name.
    pub name: String,
    /// "Virtual …" title.
    pub title: String,
    /// `engineer` | `senior` | `lead` | `specialist`.
    pub tier: String,
    /// Category facet.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub category: Option<String>,
    /// Technology chips.
    pub chips: Vec<String>,
    /// Avatar pair.
    pub avatar: Avatar,
    /// "operated by …".
    pub provider: ProviderRef,
    /// The operator (absent when automated).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub operator: Option<PersonRef>,
    /// Whether a trial is offered (on Ever Now).
    pub trialable: bool,
    /// Featured.
    pub featured: bool,
    /// `true` = human-operated.
    pub managed: bool,
    /// `operated` | `automated` (UI "Operated" — the small label Ops — / "Automated").
    pub badge: String,
    /// One sentence under the badge.
    pub badge_explainer: String,
    /// Teams it belongs to.
    pub teams: Vec<TeamRef>,
    /// The Ever Now profile (hire, trial slot and top-ups happen there).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ever_now: Option<EverNowLink>,
}

/// An agent's public profile.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct AgentProfile {
    /// The card.
    #[serde(flatten)]
    pub card: AgentCard,
    /// Bio.
    pub bio: String,
    /// What it is good at.
    pub good_at: Vec<String>,
    /// Skills.
    pub skills: Vec<String>,
    /// Experience summary.
    pub experience_summary: String,
    /// Track record with its operators.
    pub track_record: Vec<TrackRecord>,
    /// The current release (version and date).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub current_release: Option<String>,
}

/// A human's public card (no price, no availability).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct PersonCard {
    /// Slug.
    pub slug: String,
    /// "Rhea S.".
    pub name: String,
    /// Title.
    pub title: String,
    /// `employee` | `contractor` | `alumni`.
    pub kind: String,
    /// "operated by …".
    pub provider: ProviderRef,
    /// Operates agents.
    pub is_operator: bool,
    /// Upwork link (kept).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub upwork_url: Option<String>,
    /// The Ever Now human profile ("Hire on Ever Now") — a link, never a price.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ever_now_url: Option<String>,
    /// Teams.
    pub teams: Vec<TeamRef>,
    /// The Ever Now human profile.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ever_now: Option<EverNowLink>,
    /// Bio (detail only).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bio: Option<String>,
}

/// The badge sentence for an operated / automated agent (api-spec §2.2).
#[must_use]
pub fn badge_explainer(managed: bool) -> &'static str {
    if managed {
        "A human operator reviews this agent's work before it reaches you."
    } else {
        "Fully automated: no operator; actions that can't be undone wait for your approval."
    }
}

/// Splits a tech line into chips (`Rust · Postgres, TypeScript`).
#[must_use]
pub fn chips(tech_list: &str) -> Vec<String> {
    tech_list
        .split([',', '·', '|'])
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .take(8)
        .collect()
}

const PUBLIC_PROVIDER: &str = "p.status = 'active' AND p.archived_at IS NULL";

/// Active providers with their published counts.
pub async fn providers(
    conn: &mut PgConnection,
    slug: Option<&str>,
) -> Result<Vec<PublicProvider>, CatalogError> {
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "/* tenancy: public read — active providers only */ \
         SELECT p.slug::text AS slug, p.display_name, p.website_url, p.tr, \
           (SELECT count(*) FROM agent_profiles a WHERE a.provider_id = p.id AND a.publication = 'published' \
              AND a.moderation = 'approved' AND a.archived_at IS NULL AND a.listed) AS agents, \
           (SELECT count(*) FROM people h WHERE h.provider_id = p.id AND h.publication = 'published' \
              AND h.moderation = 'approved' AND h.archived_at IS NULL) AS humans, \
           (SELECT count(*) FROM teams t WHERE t.provider_id = p.id AND t.publication = 'published' \
              AND t.moderation = 'approved' AND t.archived_at IS NULL AND t.listed) AS teams \
         FROM providers p WHERE {PUBLIC_PROVIDER} AND ($1::text IS NULL OR p.slug = $1) ORDER BY p.slug"
    )))
    .bind(slug)
    .fetch_all(conn)
    .await?;
    rows.iter()
        .map(|r| {
            let tr: Value = r.try_get("tr")?;
            Ok(PublicProvider {
                slug: r.try_get("slug")?,
                name: r.try_get("display_name")?,
                website_url: r.try_get("website_url")?,
                tagline: tr_str(&tr, "tagline"),
                about: tr_str(&tr, "about"),
                counts: Counts {
                    agents: r.try_get("agents")?,
                    humans: r.try_get("humans")?,
                    teams: r.try_get("teams")?,
                },
            })
        })
        .collect::<Result<_, sqlx::Error>>()
        .map_err(CatalogError::from)
}

/// The id of an active provider by slug (public).
pub async fn provider_id(
    conn: &mut PgConnection,
    slug: &str,
) -> Result<Option<Uuid>, CatalogError> {
    Ok(sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "/* tenancy: public read — active providers only */ SELECT p.id FROM providers p WHERE p.slug = $1 AND {PUBLIC_PROVIDER}"
    )))
    .bind(slug)
    .fetch_optional(conn)
    .await?)
}

const AGENT_COLS: &str = "/* tenancy: public read — published + approved */ a.id, a.slug::text AS slug, a.name, a.tier::text AS tier, a.category_slug::text AS category, \
    a.tech_list, a.avatar_path, a.avatar_dark_path, a.featured, a.managed, a.trial_minutes, a.skills, a.track_record, a.tr, \
    p.slug::text AS provider_slug, p.display_name AS provider_name, p.website_url AS provider_site, \
    o.slug::text AS operator_slug, o.display_name AS operator_display, r.version AS release_version, \
    l.handle::text AS handle, l.profile_url, l.kind AS link_kind, l.badges, l.sync_state, \
    coalesce((SELECT jsonb_agg(jsonb_build_object('slug', t.slug, 'name', t.name) ORDER BY t.slug) \
              FROM team_members tm JOIN teams t ON t.id = tm.team_id \
              WHERE tm.agent_profile_id = a.id AND upper_inf(tm.active_during) AND t.publication = 'published' \
                AND t.moderation = 'approved' AND t.archived_at IS NULL AND t.listed), '[]'::jsonb) AS teams";

const AGENT_FROM: &str = "agent_profiles a JOIN providers p ON p.id = a.provider_id \
    LEFT JOIN people o ON o.id = a.default_operator_person_id AND a.managed \
    LEFT JOIN agent_releases r ON r.id = a.current_release_id AND r.status = 'available' \
    LEFT JOIN ever_now_profile_links l ON l.subject_kind = 'agent' AND l.subject_id = a.id AND l.sync_state = 'active' \n    AND l.archived_at IS NULL";

const AGENT_PUBLIC: &str = "a.publication = 'published' AND a.moderation = 'approved' AND a.archived_at IS NULL \
    AND a.listed AND p.status = 'active' AND p.archived_at IS NULL";

fn teams_of(v: &Value) -> Vec<TeamRef> {
    v.as_array()
        .map(|a| {
            a.iter()
                .filter_map(|t| {
                    Some(TeamRef {
                        slug: t.get("slug")?.as_str()?.to_owned(),
                        name: t.get("name")?.as_str()?.to_owned(),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

fn link_from(r: &PgRow) -> Result<Option<EverNowLink>, sqlx::Error> {
    let handle: Option<String> = r.try_get("handle")?;
    Ok(match handle {
        Some(handle) => Some(EverNowLink {
            handle,
            profile_url: r.try_get("profile_url")?,
            kind: r.try_get("link_kind")?,
            badges: r.try_get("badges")?,
            sync_state: r.try_get("sync_state")?,
        }),
        None => None,
    })
}

fn agent_from(r: &PgRow) -> Result<AgentProfile, sqlx::Error> {
    let tr: Value = r.try_get("tr")?;
    let managed: bool = r.try_get("managed")?;
    let operator_slug: Option<String> = r.try_get("operator_slug")?;
    let trial: i32 = r.try_get("trial_minutes")?;
    let track: Value = r.try_get("track_record")?;
    let card = AgentCard {
        slug: r.try_get("slug")?,
        name: r.try_get("name")?,
        title: tr_str(&tr, "title"),
        tier: r.try_get("tier")?,
        category: r.try_get("category")?,
        chips: chips(&r.try_get::<String, _>("tech_list")?),
        avatar: Avatar {
            light: r.try_get("avatar_path")?,
            dark: r.try_get("avatar_dark_path")?,
        },
        provider: ProviderRef {
            slug: r.try_get("provider_slug")?,
            name: r.try_get("provider_name")?,
            website_url: r.try_get("provider_site")?,
        },
        operator: match operator_slug {
            Some(slug) => Some(PersonRef {
                slug,
                display: r.try_get("operator_display")?,
            }),
            None => None,
        },
        trialable: trial > 0,
        featured: r.try_get("featured")?,
        managed,
        badge: if managed { "operated" } else { "automated" }.to_owned(),
        badge_explainer: badge_explainer(managed).to_owned(),
        teams: teams_of(&r.try_get("teams")?),
        ever_now: link_from(r)?,
    };
    Ok(AgentProfile {
        card,
        bio: tr_str(&tr, "bio"),
        good_at: tr_list(&tr, "good_at"),
        skills: r.try_get("skills")?,
        experience_summary: tr_str(&tr, "experience_summary"),
        track_record: serde_json::from_value(track).unwrap_or_default(),
        current_release: r.try_get("release_version")?,
    })
}

/// Filters of the public agent list.
#[derive(Debug, Clone, Default, serde::Deserialize, utoipa::IntoParams)]
pub struct AgentQuery {
    /// Provider slug.
    pub provider: Option<String>,
    /// Category facet.
    pub category: Option<String>,
    /// Tier.
    pub tier: Option<String>,
    /// Only featured.
    pub featured: Option<bool>,
    /// Only trialable.
    pub trialable: Option<bool>,
}

/// Published agents (cards).
pub async fn agents(
    conn: &mut PgConnection,
    q: &AgentQuery,
) -> Result<Vec<AgentCard>, CatalogError> {
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "/* tenancy: public read — published + approved */ SELECT {AGENT_COLS} FROM {AGENT_FROM} \
         WHERE {AGENT_PUBLIC} AND ($1::text IS NULL OR p.slug = $1) AND ($2::text IS NULL OR a.category_slug = $2) \
           AND ($3::text IS NULL OR a.tier::text = $3) AND ($4::bool IS NULL OR a.featured = $4) \
           AND ($5::bool IS NULL OR (a.trial_minutes > 0) = $5) \
         ORDER BY p.slug, a.position_order, a.slug"
    )))
    .bind(&q.provider)
    .bind(&q.category)
    .bind(&q.tier)
    .bind(q.featured)
    .bind(q.trialable)
    .fetch_all(conn)
    .await?;
    rows.iter()
        .map(|r| agent_from(r).map(|a| a.card))
        .collect::<Result<_, _>>()
        .map_err(CatalogError::from)
}

/// One published agent.
pub async fn agent(
    conn: &mut PgConnection,
    slug: &str,
) -> Result<Option<AgentProfile>, CatalogError> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "/* tenancy: public read — published + approved */ SELECT {AGENT_COLS} FROM {AGENT_FROM} \
         WHERE {AGENT_PUBLIC} AND a.slug = $1"
    )))
    .bind(slug)
    .fetch_optional(conn)
    .await?;
    row.as_ref()
        .map(agent_from)
        .transpose()
        .map_err(CatalogError::from)
}

/// The published agents of one provider (feed).
pub async fn agents_of(
    conn: &mut PgConnection,
    provider: Uuid,
) -> Result<Vec<AgentProfile>, CatalogError> {
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "/* tenancy: public read — published + approved */ SELECT {AGENT_COLS} FROM {AGENT_FROM} \
         WHERE {AGENT_PUBLIC} AND a.provider_id = $1 ORDER BY a.position_order, a.slug"
    )))
    .bind(provider)
    .fetch_all(conn)
    .await?;
    rows.iter()
        .map(agent_from)
        .collect::<Result<_, _>>()
        .map_err(CatalogError::from)
}

const PERSON_COLS: &str = "/* tenancy: public read — published + approved */ h.slug::text AS slug, h.display_name, h.kind::text AS kind, h.tr, h.is_operator, h.upwork_url, h.ever_now_url, \
    p.slug::text AS provider_slug, p.display_name AS provider_name, p.website_url AS provider_site, \
    l.handle::text AS handle, l.profile_url, l.kind AS link_kind, l.badges, l.sync_state, \
    coalesce((SELECT jsonb_agg(jsonb_build_object('slug', t.slug, 'name', t.name) ORDER BY t.slug) \
              FROM team_members tm JOIN teams t ON t.id = tm.team_id \
              WHERE tm.person_id = h.id AND upper_inf(tm.active_during) AND t.publication = 'published' \
                AND t.moderation = 'approved' AND t.archived_at IS NULL AND t.listed), '[]'::jsonb) AS teams";

const PERSON_FROM: &str = "people h JOIN providers p ON p.id = h.provider_id \
    LEFT JOIN ever_now_profile_links l ON l.subject_kind = 'person' AND l.subject_id = h.id AND l.sync_state = 'active' \n    AND l.archived_at IS NULL";

const PERSON_PUBLIC: &str = "h.publication = 'published' AND h.moderation = 'approved' AND h.archived_at IS NULL \
    AND p.status = 'active' AND p.archived_at IS NULL";

fn person_from(r: &PgRow, detail: bool) -> Result<PersonCard, sqlx::Error> {
    let tr: Value = r.try_get("tr")?;
    Ok(PersonCard {
        slug: r.try_get("slug")?,
        name: r.try_get("display_name")?,
        title: tr_str(&tr, "title"),
        kind: r.try_get("kind")?,
        provider: ProviderRef {
            slug: r.try_get("provider_slug")?,
            name: r.try_get("provider_name")?,
            website_url: r.try_get("provider_site")?,
        },
        is_operator: r.try_get("is_operator")?,
        upwork_url: r.try_get("upwork_url")?,
        ever_now_url: r.try_get("ever_now_url")?,
        teams: teams_of(&r.try_get("teams")?),
        ever_now: link_from(r)?,
        bio: detail.then(|| tr_str(&tr, "bio")),
    })
}

/// Published people (cards), optionally of one provider.
pub async fn people(
    conn: &mut PgConnection,
    provider: Option<&str>,
    operators_only: bool,
) -> Result<Vec<PersonCard>, CatalogError> {
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "/* tenancy: public read — published + approved */ SELECT {PERSON_COLS} FROM {PERSON_FROM} \
         WHERE {PERSON_PUBLIC} AND ($1::text IS NULL OR p.slug = $1) AND (NOT $2 OR h.is_operator) \
         ORDER BY p.slug, h.position_order, h.slug"
    )))
    .bind(provider)
    .bind(operators_only)
    .fetch_all(conn)
    .await?;
    rows.iter()
        .map(|r| person_from(r, false))
        .collect::<Result<_, _>>()
        .map_err(CatalogError::from)
}

/// One published person.
pub async fn person(
    conn: &mut PgConnection,
    slug: &str,
) -> Result<Option<PersonCard>, CatalogError> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "/* tenancy: public read — published + approved */ SELECT {PERSON_COLS} FROM {PERSON_FROM} \
         WHERE {PERSON_PUBLIC} AND h.slug = $1"
    )))
    .bind(slug)
    .fetch_optional(conn)
    .await?;
    row.as_ref()
        .map(|r| person_from(r, true))
        .transpose()
        .map_err(CatalogError::from)
}

/// The newest change among a provider's published profiles and links (the feed's `updated_at`, so
/// its ETag changes on a publish or a link change and only then).
pub async fn last_change(
    conn: &mut PgConnection,
    provider: Uuid,
) -> Result<Option<time::OffsetDateTime>, CatalogError> {
    Ok(sqlx::query_scalar(
        "/* tenancy: public read — published + approved */ \
         SELECT greatest( \
           (SELECT max(updated_at) FROM providers WHERE id = $1), \
           (SELECT max(updated_at) FROM agent_profiles WHERE provider_id = $1 AND publication = 'published' AND moderation = 'approved'), \
           (SELECT max(updated_at) FROM people WHERE provider_id = $1 AND publication = 'published' AND moderation = 'approved'), \
           (SELECT max(updated_at) FROM teams WHERE provider_id = $1 AND publication = 'published' AND moderation = 'approved'), \
           (SELECT max(updated_at) FROM ever_now_profile_links WHERE provider_id = $1 AND sync_state = 'active'))",
    )
    .bind(provider)
    .fetch_one(conn)
    .await?)
}
