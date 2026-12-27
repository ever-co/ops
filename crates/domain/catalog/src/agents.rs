// SPDX-License-Identifier: Apache-2.0
//! Agent definitions as their provider manages them (api-spec §5A.2; catalogue-spec §1, §4):
//! operated (`managed = true`, a default operator of the same provider) or automated (`managed =
//! false`, the provider's explicit acceptance of responsibility — wire name `managed`).
//! Prices are never part of an agent definition: they are Ever Now's (see `mirror`).

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::postgres::PgRow;
use sqlx::{PgConnection, Row};
use time::OffsetDateTime;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::{
    Avatar, CatalogError, EverNowLink, PersonRef, link_of, rev_of, tr_list, tr_str, valid_slug,
};

/// One past project of an agent with its operator.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct TrackRecord {
    /// The project.
    pub project: String,
    /// The agent's role in it.
    pub role: String,
    /// The operator who drove the agent (person slug).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub operator: Option<String>,
    /// The outcome.
    pub outcome: String,
    /// Start (`YYYY-MM` or a date).
    pub from: String,
    /// End, if over.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<String>,
}

/// The current release of an agent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct ReleaseRef {
    /// `x.y.z`.
    pub version: String,
    /// `available` | `deprecated` | `blocked`.
    pub status: String,
    /// When it was registered.
    #[serde(with = "time::serde::rfc3339")]
    #[schema(value_type = String, format = DateTime)]
    pub released_at: OffsetDateTime,
}

/// An agent definition (provider and staff DTO).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct AgentDef {
    /// Id.
    pub id: Uuid,
    /// The provider's slug.
    pub provider: String,
    /// Slug (also the Ever Now handle by default).
    pub slug: String,
    /// Name ("Jolt Crane").
    pub name: String,
    /// "Virtual " + the human title with its seniority.
    pub title: String,
    /// `engineer` | `senior` | `lead` | `specialist`.
    pub tier: String,
    /// Category facet.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub category: Option<String>,
    /// The agent repo in the provider's GitHub org.
    pub repo_full_name: String,
    /// Whether the repo is public.
    pub repo_public: bool,
    /// Avatar pair.
    pub avatar: Avatar,
    /// Featured on the provider's pages.
    pub featured: bool,
    /// Listed (sellable / bookable).
    pub listed: bool,
    /// `true` = operated (badge Operated), `false` = automated.
    pub managed: bool,
    /// `operated` | `automated`.
    pub badge: String,
    /// The default operator (operated agents).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default_operator: Option<PersonRef>,
    /// Runtimes this agent runs on.
    pub runtimes_supported: Vec<String>,
    /// The default runtime.
    pub runtime_default: String,
    /// Concurrent instances cap.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_instances: Option<i32>,
    /// The tech line shown on cards.
    pub tech_list: String,
    /// Skills.
    pub skills: Vec<String>,
    /// Experience summary.
    pub experience_summary: String,
    /// Track record.
    pub track_record: Vec<TrackRecord>,
    /// Bio (≤ 320 characters).
    pub bio: String,
    /// What it is good at (3 items).
    pub good_at: Vec<String>,
    /// Card blurb.
    pub card_blurb: String,
    /// Trial size as mirrored from the Ever Now trial slot (≤ 240 minutes).
    pub trial_minutes: i32,
    /// `draft` | `published` | `hidden` | `archived`.
    pub publication: String,
    /// `pending` | `approved` | `changes_requested` | `hidden`.
    pub moderation: String,
    /// Sort position.
    pub position_order: i32,
    /// The current release, if one is registered.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub current_release: Option<ReleaseRef>,
    /// The Ever Now profile link, once listed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ever_now: Option<EverNowLink>,
    /// The revision to send back as `If-Match`.
    pub rev: String,
}

pub(crate) const RUNTIMES: [&str; 5] =
    ["claude-code", "codex", "openclaw", "openhands", "ever-zero"];
const TIERS: [&str; 4] = ["engineer", "senior", "lead", "specialist"];

const COLUMNS: &str = "a.id, p.slug::text AS provider, a.slug::text AS slug, a.name, a.tier::text AS tier, \
    a.category_slug::text AS category, a.repo_full_name, a.repo_public, a.avatar_path, a.avatar_dark_path, a.featured, \
    a.listed, a.managed, o.slug::text AS operator_slug, o.display_name AS operator_display, a.runtimes_supported, \
    a.runtime_default, a.max_instances, a.tech_list, a.skills, a.track_record, a.tr, a.trial_minutes, \
    a.publication::text AS publication, a.moderation::text AS moderation, a.position_order, \
    r.version AS release_version, r.status AS release_status, r.released_at, a.updated_at";

const FROM: &str = "agent_profiles a JOIN providers p ON p.id = a.provider_id \
    LEFT JOIN people o ON o.id = a.default_operator_person_id \
    LEFT JOIN agent_releases r ON r.id = a.current_release_id";

fn def_from(r: &PgRow) -> Result<AgentDef, sqlx::Error> {
    let tr: Value = r.try_get("tr")?;
    let managed: bool = r.try_get("managed")?;
    let operator_slug: Option<String> = r.try_get("operator_slug")?;
    let track: Value = r.try_get("track_record")?;
    let version: Option<String> = r.try_get("release_version")?;
    Ok(AgentDef {
        id: r.try_get("id")?,
        provider: r.try_get("provider")?,
        slug: r.try_get("slug")?,
        name: r.try_get("name")?,
        title: tr_str(&tr, "title"),
        tier: r.try_get("tier")?,
        category: r.try_get("category")?,
        repo_full_name: r.try_get("repo_full_name")?,
        repo_public: r.try_get("repo_public")?,
        avatar: Avatar {
            light: r.try_get("avatar_path")?,
            dark: r.try_get("avatar_dark_path")?,
        },
        featured: r.try_get("featured")?,
        listed: r.try_get("listed")?,
        managed,
        badge: if managed { "operated" } else { "automated" }.to_owned(),
        default_operator: match operator_slug {
            Some(slug) => Some(PersonRef {
                slug,
                display: r.try_get("operator_display")?,
            }),
            None => None,
        },
        runtimes_supported: r.try_get("runtimes_supported")?,
        runtime_default: r.try_get("runtime_default")?,
        max_instances: r.try_get("max_instances")?,
        tech_list: r.try_get("tech_list")?,
        skills: r.try_get("skills")?,
        experience_summary: tr_str(&tr, "experience_summary"),
        track_record: serde_json::from_value(track).unwrap_or_default(),
        bio: tr_str(&tr, "bio"),
        good_at: tr_list(&tr, "good_at"),
        card_blurb: tr_str(&tr, "card_blurb"),
        trial_minutes: r.try_get("trial_minutes")?,
        publication: r.try_get("publication")?,
        moderation: r.try_get("moderation")?,
        position_order: r.try_get("position_order")?,
        current_release: match version {
            Some(version) => Some(ReleaseRef {
                version,
                status: r.try_get("release_status")?,
                released_at: r.try_get("released_at")?,
            }),
            None => None,
        },
        ever_now: None,
        rev: rev_of(r.try_get("updated_at")?),
    })
}

/// Filters of the provider's agent list.
#[derive(Debug, Clone, Default, Deserialize, utoipa::IntoParams)]
pub struct AgentFilter {
    /// `draft` | `published` | `hidden` | `archived`.
    pub publication: Option<String>,
    /// `pending` | `approved` | `changes_requested` | `hidden`.
    pub moderation: Option<String>,
    /// `engineer` | `senior` | `lead` | `specialist`.
    pub tier: Option<String>,
    /// Only featured ones.
    pub featured: Option<bool>,
}

/// The provider's agents (provider-scoped transaction).
pub async fn list(
    conn: &mut PgConnection,
    provider_id: Uuid,
    f: &AgentFilter,
) -> Result<Vec<AgentDef>, CatalogError> {
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {COLUMNS} FROM {FROM} WHERE a.provider_id = $1 AND a.provider_id = ANY (app_provider_ids()) \
           AND a.archived_at IS NULL AND ($2::text IS NULL OR a.publication::text = $2) \
           AND ($3::text IS NULL OR a.moderation::text = $3) AND ($4::text IS NULL OR a.tier::text = $4) \
           AND ($5::bool IS NULL OR a.featured = $5) \
         ORDER BY a.position_order, a.slug"
    )))
    .bind(provider_id)
    .bind(&f.publication)
    .bind(&f.moderation)
    .bind(&f.tier)
    .bind(f.featured)
    .fetch_all(conn)
    .await?;
    Ok(rows.iter().map(def_from).collect::<Result<_, _>>()?)
}

/// One agent of the provider by slug (`None` outside its scope).
pub async fn get(
    conn: &mut PgConnection,
    provider_id: Uuid,
    slug: &str,
) -> Result<Option<AgentDef>, CatalogError> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {COLUMNS} FROM {FROM} WHERE a.slug = $2 AND a.provider_id = $1 AND a.provider_id = ANY (app_provider_ids()) \
           AND a.archived_at IS NULL"
    )))
    .bind(provider_id)
    .bind(slug)
    .fetch_optional(&mut *conn)
    .await?;
    let Some(mut def) = row.as_ref().map(def_from).transpose()? else {
        return Ok(None);
    };
    def.ever_now = link_of(conn, "agent", def.id).await?;
    Ok(Some(def))
}

/// `POST …/catalog/agents` — a new draft (no price field exists, by construction).
#[derive(Debug, Clone, Deserialize, Serialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct AgentDraft {
    /// Slug (`^[a-z0-9][a-z0-9-]{1,62}$`, global: the Ever Now handle space).
    pub slug: String,
    /// Name.
    pub name: String,
    /// "Virtual " + the human title with its seniority.
    pub title: String,
    /// `engineer` | `senior` | `lead` | `specialist`.
    pub tier: String,
    /// `owner/repo` in the provider's GitHub org.
    pub repo_full_name: String,
    /// Avatar path (light).
    pub avatar_path: String,
    /// Runtimes (subset of `claude-code`, `codex`, `openclaw`, `openhands`).
    pub runtimes_supported: Vec<String>,
    /// Default runtime (one of `runtimes_supported`).
    pub runtime_default: String,
    /// The tech line.
    pub tech_list: String,
    /// The default operator (person slug of this provider); required for an operated agent.
    #[serde(default)]
    pub default_operator: Option<String>,
    /// `true` (default) = operated; `false` = automated and needs `accept_responsibility: true`.
    #[serde(default)]
    pub managed: Option<bool>,
    /// The provider's explicit acceptance of responsibility for an automated agent.
    #[serde(default)]
    pub accept_responsibility: Option<bool>,
    /// Bio (≤ 320 characters).
    #[serde(default)]
    pub bio: Option<String>,
    /// Exactly 3 items, ≤ 80 characters each.
    #[serde(default)]
    pub good_at: Option<Vec<String>>,
    /// Card blurb.
    #[serde(default)]
    pub card_blurb: Option<String>,
    /// Experience summary.
    #[serde(default)]
    pub experience_summary: Option<String>,
    /// Skills.
    #[serde(default)]
    pub skills: Option<Vec<String>>,
    /// Track record.
    #[serde(default)]
    pub track_record: Option<Vec<TrackRecord>>,
    /// Category facet.
    #[serde(default)]
    pub category: Option<String>,
    /// Dark avatar path.
    #[serde(default)]
    pub avatar_dark_path: Option<String>,
    /// Public repo.
    #[serde(default)]
    pub repo_public: Option<bool>,
    /// Featured.
    #[serde(default)]
    pub featured: Option<bool>,
    /// Concurrent instances cap.
    #[serde(default)]
    pub max_instances: Option<i32>,
    /// Sort position.
    #[serde(default)]
    pub position_order: Option<i32>,
}

/// `PATCH …/catalog/agents/{slug}` (`managed` has its own route; prices are Ever Now's).
#[derive(Debug, Clone, Default, Deserialize, Serialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct AgentPatch {
    /// Name.
    pub name: Option<String>,
    /// Title.
    pub title: Option<String>,
    /// Tier.
    pub tier: Option<String>,
    /// Repo.
    pub repo_full_name: Option<String>,
    /// Public repo.
    pub repo_public: Option<bool>,
    /// Avatar path (light).
    pub avatar_path: Option<String>,
    /// Avatar path (dark).
    pub avatar_dark_path: Option<String>,
    /// Runtimes.
    pub runtimes_supported: Option<Vec<String>>,
    /// Default runtime.
    pub runtime_default: Option<String>,
    /// Tech line.
    pub tech_list: Option<String>,
    /// Default operator (person slug; operated agents).
    pub default_operator: Option<String>,
    /// Bio.
    pub bio: Option<String>,
    /// Good at (3).
    pub good_at: Option<Vec<String>>,
    /// Card blurb.
    pub card_blurb: Option<String>,
    /// Experience summary.
    pub experience_summary: Option<String>,
    /// Skills.
    pub skills: Option<Vec<String>>,
    /// Track record.
    pub track_record: Option<Vec<TrackRecord>>,
    /// Category facet.
    pub category: Option<String>,
    /// Featured.
    pub featured: Option<bool>,
    /// Listed.
    pub listed: Option<bool>,
    /// Concurrent instances cap.
    pub max_instances: Option<i32>,
    /// Sort position.
    pub position_order: Option<i32>,
}

fn invalid(field: &'static str, code: &'static str, msg: &str) -> CatalogError {
    CatalogError::Invalid(field, code, msg.to_owned())
}

/// The validation rules of catalogue-spec §4 that need no database.
fn check_fields(
    title: Option<&str>,
    tier: Option<&str>,
    runtimes: Option<&[String]>,
    runtime_default: Option<&str>,
    bio: Option<&str>,
    good_at: Option<&[String]>,
    track: Option<&[TrackRecord]>,
) -> Result<(), CatalogError> {
    if title.is_some_and(|t| !t.starts_with("Virtual ") || t.chars().count() > 120) {
        return Err(invalid(
            "title",
            "enum_invalid",
            "an agent title is \"Virtual \" + the human title with its seniority",
        ));
    }
    if tier.is_some_and(|t| !TIERS.contains(&t)) {
        return Err(invalid(
            "tier",
            "enum_invalid",
            "tier is engineer, senior, lead or specialist",
        ));
    }
    if let Some(rs) = runtimes
        && (rs.is_empty() || rs.iter().any(|r| !RUNTIMES.contains(&r.as_str())))
    {
        return Err(invalid(
            "runtimes_supported",
            "enum_invalid",
            "runtimes are claude-code, codex, openclaw, openhands",
        ));
    }
    if let (Some(rs), Some(d)) = (runtimes, runtime_default)
        && !rs.iter().any(|r| r == d)
    {
        return Err(invalid(
            "runtime_default",
            "enum_invalid",
            "the default runtime must be one of runtimes_supported",
        ));
    }
    if bio.is_some_and(|b| b.chars().count() > 320) {
        return Err(invalid("bio", "too_long", "bio is at most 320 characters"));
    }
    if good_at.is_some_and(|g| {
        g.len() != 3
            || g.iter()
                .any(|x| x.trim().is_empty() || x.chars().count() > 80)
    }) {
        return Err(invalid(
            "good_at",
            "out_of_range",
            "good_at is exactly 3 items of at most 80 characters",
        ));
    }
    if track.is_some_and(|t| {
        t.len() > 20
            || t.iter()
                .any(|x| x.project.trim().is_empty() || x.outcome.trim().is_empty())
    }) {
        return Err(invalid(
            "track_record",
            "out_of_range",
            "track_record: at most 20 entries, each with a project and an outcome",
        ));
    }
    Ok(())
}

/// Creates a draft for `provider_id` (provider-scoped transaction); `actor` accepts responsibility
/// for an automated draft.
pub async fn create(
    conn: &mut PgConnection,
    provider_id: Uuid,
    actor: Uuid,
    d: &AgentDraft,
) -> Result<AgentDef, CatalogError> {
    if !valid_slug(&d.slug) {
        return Err(invalid(
            "slug",
            "enum_invalid",
            "slug must match ^[a-z0-9][a-z0-9-]{1,62}$",
        ));
    }
    if d.name.trim().is_empty() || d.name.chars().count() > 80 {
        return Err(invalid("name", "out_of_range", "name is 1–80 characters"));
    }
    check_fields(
        Some(&d.title),
        Some(&d.tier),
        Some(&d.runtimes_supported),
        Some(&d.runtime_default),
        d.bio.as_deref(),
        d.good_at.as_deref(),
        d.track_record.as_deref(),
    )?;
    let managed = d.managed.unwrap_or(true);
    if managed && d.default_operator.is_none() {
        return Err(invalid(
            "default_operator",
            "required",
            "an operated agent needs a default operator (a person of this provider)",
        ));
    }
    if !managed && d.accept_responsibility != Some(true) {
        return Err(CatalogError::UnmanagedNotAccepted);
    }
    let tr = json!({ "en": {
        "title": d.title, "bio": d.bio.clone().unwrap_or_default(), "good_at": d.good_at.clone().unwrap_or_default(),
        "card_blurb": d.card_blurb.clone().unwrap_or_default(),
        "experience_summary": d.experience_summary.clone().unwrap_or_default(),
    }});
    let operator = match (&d.default_operator, managed) {
        (Some(slug), true) => Some(person_id(conn, provider_id, slug).await?),
        _ => None,
    };
    check_track_operators(conn, provider_id, d.track_record.as_deref()).await?;
    let id: Uuid = sqlx::query_scalar(
        "INSERT INTO agent_profiles (provider_id, slug, name, tier, category_slug, repo_full_name, repo_public, avatar_path, \
           avatar_dark_path, featured, max_instances, default_operator_person_id, managed, unmanaged_accepted_by, \
           unmanaged_accepted_at, runtimes_supported, runtime_default, tech_list, skills, track_record, position_order, tr) \
         VALUES ($1, $2, $3, $4::tier, $5, $6, $7, $8, $9, $10, $11, $12, $13, \
           CASE WHEN $13 THEN NULL ELSE $14::uuid END, CASE WHEN $13 THEN NULL ELSE now() END, \
           $15, $16, $17, $18, $19, $20, $21) RETURNING id",
    )
    .bind(provider_id)
    .bind(&d.slug)
    .bind(d.name.trim())
    .bind(&d.tier)
    .bind(&d.category)
    .bind(&d.repo_full_name)
    .bind(d.repo_public.unwrap_or(false))
    .bind(&d.avatar_path)
    .bind(&d.avatar_dark_path)
    .bind(d.featured.unwrap_or(false))
    .bind(d.max_instances)
    .bind(operator)
    .bind(managed)
    .bind(actor)
    .bind(&d.runtimes_supported)
    .bind(&d.runtime_default)
    .bind(&d.tech_list)
    .bind(d.skills.clone().unwrap_or_default())
    .bind(serde_json::to_value(d.track_record.clone().unwrap_or_default()).unwrap_or_else(|_| json!([])))
    .bind(d.position_order.unwrap_or(0))
    .bind(tr)
    .fetch_one(&mut *conn)
    .await?;
    let _ = id;
    get(conn, provider_id, &d.slug)
        .await?
        .ok_or(CatalogError::NotFound)
}

/// Every `track_record[].operator` names a person of this provider (the public profile shows it).
async fn check_track_operators(
    conn: &mut PgConnection,
    provider_id: Uuid,
    track: Option<&[TrackRecord]>,
) -> Result<(), CatalogError> {
    for op in track
        .unwrap_or_default()
        .iter()
        .filter_map(|t| t.operator.as_deref())
    {
        person_id(conn, provider_id, op).await?;
    }
    Ok(())
}

/// A person of the provider by slug (for operators and team members).
pub async fn person_id(
    conn: &mut PgConnection,
    provider_id: Uuid,
    slug: &str,
) -> Result<Uuid, CatalogError> {
    let id: Option<Uuid> = sqlx::query_scalar(
        "SELECT id FROM people WHERE slug = $2 AND provider_id = $1 AND provider_id = ANY (app_provider_ids()) \
           AND archived_at IS NULL",
    )
    .bind(provider_id)
    .bind(slug)
    .fetch_optional(conn)
    .await?;
    id.ok_or_else(|| {
        CatalogError::ProviderMismatch(format!("person `{slug}` is not a person of this provider"))
    })
}

/// Applies `patch` when `if_match` is current. A material change of an approved entry of a
/// non-internal provider goes back to moderation (catalogue-spec §9.3).
pub async fn update(
    conn: &mut PgConnection,
    provider_id: Uuid,
    slug: &str,
    if_match: &str,
    p: &AgentPatch,
) -> Result<(AgentDef, AgentDef), CatalogError> {
    let before = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {COLUMNS} FROM {FROM} WHERE a.slug = $2 AND a.provider_id = $1 AND a.provider_id = ANY (app_provider_ids()) \
           AND a.archived_at IS NULL FOR UPDATE OF a"
    )))
    .bind(provider_id)
    .bind(slug)
    .fetch_optional(&mut *conn)
    .await?;
    let Some(before) = before.as_ref().map(def_from).transpose()? else {
        return Err(CatalogError::NotFound);
    };
    if before.rev != if_match {
        return Err(CatalogError::Stale(before.rev));
    }
    let runtimes = p
        .runtimes_supported
        .clone()
        .unwrap_or_else(|| before.runtimes_supported.clone());
    let runtime_default = p
        .runtime_default
        .clone()
        .unwrap_or_else(|| before.runtime_default.clone());
    check_fields(
        p.title.as_deref(),
        p.tier.as_deref(),
        Some(&runtimes),
        Some(&runtime_default),
        p.bio.as_deref(),
        p.good_at.as_deref(),
        p.track_record.as_deref(),
    )?;
    if p.name
        .as_ref()
        .is_some_and(|n| n.trim().is_empty() || n.chars().count() > 80)
    {
        return Err(invalid("name", "out_of_range", "name is 1–80 characters"));
    }
    let operator = match &p.default_operator {
        Some(slug) if before.managed => Some(person_id(conn, provider_id, slug).await?),
        Some(_) => {
            return Err(invalid(
                "default_operator",
                "enum_invalid",
                "an automated agent has no operator; switch it to Operated first",
            ));
        }
        None => None,
    };
    let pick = |new: &Option<String>, old: &str| new.clone().unwrap_or_else(|| old.to_owned());
    let tr = json!({ "en": {
        "title": pick(&p.title, &before.title), "bio": pick(&p.bio, &before.bio),
        "good_at": p.good_at.clone().unwrap_or_else(|| before.good_at.clone()),
        "card_blurb": pick(&p.card_blurb, &before.card_blurb),
        "experience_summary": pick(&p.experience_summary, &before.experience_summary),
    }});
    check_track_operators(conn, provider_id, p.track_record.as_deref()).await?;
    let material = p.is_material();
    sqlx::query(
        "UPDATE agent_profiles SET name = $3, tier = $4::tier, repo_full_name = $5, repo_public = $6, avatar_path = $7, \
           avatar_dark_path = $8, runtimes_supported = $9, runtime_default = $10, tech_list = $11, \
           default_operator_person_id = coalesce($12, default_operator_person_id), skills = $13, track_record = $14, \
           category_slug = $15, featured = $16, listed = $17, max_instances = $18, position_order = $19, tr = $20, \
           moderation = CASE WHEN $21 AND moderation = 'approved' \
                              AND (SELECT kind FROM providers WHERE id = $1) <> 'internal' \
                             THEN 'pending'::moderation_state ELSE moderation END \
         WHERE slug = $2 AND provider_id = $1 AND provider_id = ANY (app_provider_ids())",
    )
    .bind(provider_id)
    .bind(slug)
    .bind(p.name.as_deref().map_or(before.name.as_str(), str::trim))
    .bind(pick(&p.tier, &before.tier))
    .bind(pick(&p.repo_full_name, &before.repo_full_name))
    .bind(p.repo_public.unwrap_or(before.repo_public))
    .bind(pick(&p.avatar_path, &before.avatar.light))
    .bind(p.avatar_dark_path.clone().or_else(|| before.avatar.dark.clone()))
    .bind(&runtimes)
    .bind(&runtime_default)
    .bind(pick(&p.tech_list, &before.tech_list))
    .bind(operator)
    .bind(p.skills.clone().unwrap_or_else(|| before.skills.clone()))
    .bind(serde_json::to_value(p.track_record.clone().unwrap_or_else(|| before.track_record.clone())).unwrap_or_else(|_| json!([])))
    .bind(p.category.clone().or_else(|| before.category.clone()))
    .bind(p.featured.unwrap_or(before.featured))
    .bind(p.listed.unwrap_or(before.listed))
    .bind(p.max_instances.or(before.max_instances))
    .bind(p.position_order.unwrap_or(before.position_order))
    .bind(tr)
    .bind(material)
    .execute(&mut *conn)
    .await?;
    let after = get(conn, provider_id, slug)
        .await?
        .ok_or(CatalogError::NotFound)?;
    Ok((before, after))
}

impl AgentPatch {
    /// Whether the patch touches what the public profile shows. Such an edit of an approved entry of
    /// a non-internal provider goes back to moderation, published or not, so an unpublish → edit →
    /// publish round trip cannot skip moderation (catalogue-spec §9.3; avatars are a §9.3 licence
    /// check).
    #[must_use]
    pub const fn is_material(&self) -> bool {
        self.name.is_some()
            || self.title.is_some()
            || self.tier.is_some()
            || self.avatar_path.is_some()
            || self.avatar_dark_path.is_some()
            || self.bio.is_some()
            || self.card_blurb.is_some()
            || self.good_at.is_some()
            || self.experience_summary.is_some()
            || self.skills.is_some()
            || self.track_record.is_some()
            || self.tech_list.is_some()
    }
}

/// `POST …/catalog/agents/{slug}/managed` body.
#[derive(Debug, Clone, Deserialize, Serialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ManagedSwitch {
    /// `true` = Operated, `false` = Automated.
    pub managed: bool,
    /// Required (`true`) to switch to Automated.
    #[serde(default)]
    pub accept_responsibility: Option<bool>,
    /// Required to switch to Operated: a person of this provider certified for this agent.
    #[serde(default)]
    pub default_operator: Option<String>,
}

/// The consequence sentence the portal shows (api-spec §5A.2).
pub const AUTOMATED_CONSEQUENCES: &str = "No operator reviews this agent's work. Actions that cannot be undone (external messages, branch deletes, preview deploys …) follow the buyer's gate mode — by default they wait for the buyer's approval; production deploys and merges always need the buyer's explicit approval. Your agency remains responsible for what it does.";

/// Switches an agent between Operated and Automated (provider owner / admin, never a key).
pub async fn set_managed(
    conn: &mut PgConnection,
    provider_id: Uuid,
    actor: Uuid,
    slug: &str,
    s: &ManagedSwitch,
) -> Result<(AgentDef, AgentDef), CatalogError> {
    // The switch is absolute (it sets a state, it does not toggle), so it needs no `If-Match`; the row
    // lock serialises it with edits and member changes.
    let locked: Option<Uuid> = sqlx::query_scalar(
        "SELECT id FROM agent_profiles WHERE slug = $2 AND provider_id = $1 AND provider_id = ANY (app_provider_ids()) \
           AND archived_at IS NULL FOR UPDATE",
    )
    .bind(provider_id)
    .bind(slug)
    .fetch_optional(&mut *conn)
    .await?;
    if locked.is_none() {
        return Err(CatalogError::NotFound);
    }
    let before = get(conn, provider_id, slug)
        .await?
        .ok_or(CatalogError::NotFound)?;
    let operator = if s.managed {
        let Some(op) = &s.default_operator else {
            return Err(invalid(
                "default_operator",
                "required",
                "switching to Operated needs a certified default operator",
            ));
        };
        let person = person_id(conn, provider_id, op).await?;
        let certified: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM operator_certifications WHERE provider_id = $1 AND person_id = $2 \
               AND agent_profile_id = $3 AND revoked_at IS NULL)",
        )
        .bind(provider_id)
        .bind(person)
        .bind(before.id)
        .fetch_one(&mut *conn)
        .await?;
        if !certified {
            return Err(invalid(
                "default_operator",
                "enum_invalid",
                "the operator holds no live certification for this agent",
            ));
        }
        sqlx::query(
            "UPDATE agent_profiles SET managed = true, default_operator_person_id = $3, unmanaged_accepted_by = NULL, \
               unmanaged_accepted_at = NULL, \
               moderation = CASE WHEN moderation = 'approved' AND (SELECT kind FROM providers WHERE id = $1) <> 'internal' \
                                 THEN 'pending'::moderation_state ELSE moderation END \
             WHERE id = $2 AND provider_id = $1 AND provider_id = ANY (app_provider_ids())",
        )
        .bind(provider_id)
        .bind(before.id)
        .bind(person)
        .execute(&mut *conn)
        .await?;
        Some(person)
    } else {
        if s.accept_responsibility != Some(true) {
            return Err(CatalogError::UnmanagedNotAccepted);
        }
        // V25 against the release it would run: an automated agent auto-approves class A kinds only
        let manifest: Option<serde_json::Value> = sqlx::query_scalar(
            "SELECT r.manifest FROM agent_releases r JOIN agent_profiles a ON a.current_release_id = r.id \
             WHERE a.id = $1 AND a.provider_id = $2",
        )
        .bind(before.id)
        .bind(provider_id)
        .fetch_optional(&mut *conn)
        .await?;
        if let Some(m) = manifest
            && let Err((code, msg)) = crate::policy::automated_auto_approved(&m)
        {
            return Err(invalid(
                "managed",
                code,
                &format!("{msg}; register a release built as automated first"),
            ));
        }
        sqlx::query(
            "UPDATE agent_profiles SET managed = false, default_operator_person_id = NULL, unmanaged_accepted_by = $3, \
               unmanaged_accepted_at = now(), \
               moderation = CASE WHEN moderation = 'approved' AND (SELECT kind FROM providers WHERE id = $1) <> 'internal' \
                                 THEN 'pending'::moderation_state ELSE moderation END \
             WHERE id = $2 AND provider_id = $1 AND provider_id = ANY (app_provider_ids())",
        )
        .bind(provider_id)
        .bind(before.id)
        .bind(actor)
        .execute(&mut *conn)
        .await?;
        None
    };
    sync_team_seats(conn, provider_id, before.id, s.managed, operator, actor).await?;
    let after = get(conn, provider_id, slug)
        .await?
        .ok_or(CatalogError::NotFound)?;
    Ok((before, after))
}

/// The agent's live team seats follow a managed switch (their `managed` is a copy): an
/// operated seat gets the default operator, an automated one the acceptance just given. Running
/// instances keep their frozen mode until their next engagement (`agent_instances.managed`). The
/// teams it sits in are a new version: approved ones of a non-internal provider go back to moderation.
async fn sync_team_seats(
    conn: &mut PgConnection,
    provider_id: Uuid,
    agent: Uuid,
    managed: bool,
    operator: Option<Uuid>,
    actor: Uuid,
) -> Result<(), CatalogError> {
    sqlx::query(
        "UPDATE team_members SET managed = $3, operator_person_id = $4, \
           unmanaged_accepted_by = CASE WHEN $3 THEN NULL ELSE $5::uuid END, \
           unmanaged_accepted_at = CASE WHEN $3 THEN NULL ELSE now() END \
         WHERE agent_profile_id = $2 AND provider_id = $1 AND provider_id = ANY (app_provider_ids()) \
           AND upper_inf(active_during) AND managed IS DISTINCT FROM $3",
    )
    .bind(provider_id)
    .bind(agent)
    .bind(managed)
    .bind(operator)
    .bind(actor)
    .execute(&mut *conn)
    .await?;
    sqlx::query(
        "UPDATE teams SET updated_at = now(), \
           moderation = CASE WHEN moderation = 'approved' AND (SELECT kind FROM providers WHERE id = $1) <> 'internal' \
                             THEN 'pending'::moderation_state ELSE moderation END \
         WHERE provider_id = $1 AND provider_id = ANY (app_provider_ids()) AND id IN ( \
           SELECT team_id FROM team_members WHERE agent_profile_id = $2 AND upper_inf(active_during))",
    )
    .bind(provider_id)
    .bind(agent)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// Publishes / unpublishes on `provider_site` (the provider's own feed): a first publication
/// outside an internal provider waits for Ever Ops moderation (`pending`); internal
/// providers are auto-approved with a post-hoc review list. A staff decision is never undone by
/// publishing: `hidden` stays hidden, `changes_requested` goes back to `pending` (staff look again). `channel=ever_now` is "List on Ever Now"
/// and `ever_works` (the Ever Works bridge, not built yet) — refused here.
pub async fn set_publication(
    conn: &mut PgConnection,
    table: &'static str,
    provider_id: Uuid,
    slug: &str,
    publish: bool,
) -> Result<(String, String), CatalogError> {
    let sql = format!(
        "UPDATE {table} SET \
           publication = CASE WHEN $3 THEN 'published'::publication_state ELSE 'draft'::publication_state END, \
           published_rev = CASE WHEN $3 THEN coalesce(published_rev, 0) + 1 ELSE published_rev END, \
           unpublished_at = CASE WHEN $3 THEN NULL ELSE now() END, \
           moderation = CASE WHEN NOT $3 THEN moderation \
                             WHEN moderation IN ('approved', 'hidden') THEN moderation \
                             WHEN moderation = 'pending' AND (SELECT kind FROM providers WHERE id = $1) = 'internal' \
                               THEN 'approved'::moderation_state \
                             ELSE 'pending'::moderation_state END \
         WHERE slug = $2 AND provider_id = $1 AND provider_id = ANY (app_provider_ids()) AND archived_at IS NULL \
         RETURNING publication::text, moderation::text"
    );
    let row: Option<(String, String)> = sqlx::query_as(sqlx::AssertSqlSafe(sql))
        .bind(provider_id)
        .bind(slug)
        .bind(publish)
        .fetch_optional(conn)
        .await?;
    row.ok_or(CatalogError::NotFound)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn field_rules() {
        let ok = check_fields(
            Some("Virtual Senior Engineer"),
            Some("senior"),
            Some(&["codex".to_owned()]),
            Some("codex"),
            None,
            None,
            None,
        );
        assert!(ok.is_ok());
        assert!(check_fields(Some("Senior Engineer"), None, None, None, None, None, None).is_err());
        assert!(check_fields(None, Some("junior"), None, None, None, None, None).is_err());
        assert!(
            check_fields(
                None,
                None,
                Some(&["gpt".to_owned()]),
                None,
                None,
                None,
                None
            )
            .is_err()
        );
        assert!(
            check_fields(
                None,
                None,
                Some(&["codex".to_owned()]),
                Some("openclaw"),
                None,
                None,
                None
            )
            .is_err()
        );
        assert!(check_fields(None, None, None, None, None, Some(&["a".to_owned()]), None).is_err());
    }
}
