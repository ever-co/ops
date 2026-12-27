// SPDX-License-Identifier: Apache-2.0
//! Engagements: one customer org with one provider (D5); gate mode, deploy permissions,
//! retention (api-spec §5.2, §5.2B, §5.6, §5A.4, §6.3).
//!
//! Reads run in the caller's tenant transaction (RLS decides; every query also names its tenant
//! key). The names of the other party — a provider cannot read its customer's org row, a customer
//! cannot read an unpublished team — come from `engagement_parties()`, which answers only a party of
//! the engagement. Writes: the customer's **direct door** (`draft`, no money in Ever Ops) and staff
//! create / edit on the system pool. An engagement never changes its customer, provider, kind or
//! channel (database trigger).

#![allow(clippy::struct_excessive_bools)]

pub mod gate;
pub mod lifecycle;
pub mod offboarding;
pub mod purchases;
pub mod staff;

use ever_ops_domain_catalog::EverNowLink;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::postgres::PgRow;
use sqlx::{PgConnection, Row};
use time::OffsetDateTime;
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

pub use ever_ops_domain_instances::{Instance, Side};

/// Failures of an engagement operation.
#[derive(Debug, thiserror::Error)]
pub enum EngagementError {
    /// Not in the caller's scope.
    #[error("not found")]
    NotFound,
    /// `If-Match` is not the current revision.
    #[error("stale revision; current is {0}")]
    Stale(String),
    /// A field is invalid (`field`, `code`, message).
    #[error("invalid {0}: {2}")]
    Invalid(&'static str, &'static str, String),
    /// A referenced profile belongs to another provider.
    #[error("{0}")]
    ProviderMismatch(String),
    /// The profile is sold on Ever Now: the customer buys there (`buy_more_url`).
    #[error("buy on Ever Now")]
    BuyOnEverNow(Option<String>),
    /// The team runs as many engagements as its concurrency allows.
    #[error("the team is at capacity")]
    TeamAtCapacity,
    /// A state refusal.
    #[error("{0}")]
    InvalidState(String),
    /// A gate mode other than `buyer_approves` needs the current waiver text version (`Some` = it).
    #[error("waiver required")]
    WaiverRequired(Option<String>),
    /// A standing deploy consent needs the current consent text version (`Some` = it).
    #[error("consent required")]
    ConsentRequired(Option<String>),
    /// The environment is not enabled for deploys (`deploy_envs`).
    #[error("deploys to this environment are not enabled")]
    DeployNotEnabled,
    /// This change needs a recent sign-in (customer step-up, api-spec §1.3).
    #[error("sign in again")]
    ReauthRequired,
    /// The provider's trusted list is not the one the owner was shown (the current list).
    #[error("the trusted list changed")]
    TrustedListChanged(Vec<String>),
    /// Too many requests of this kind (a provider's trusted-kinds proposals).
    #[error("rate limited")]
    RateLimited,
    /// Another live instance of the org has this name.
    #[error("name taken")]
    NameTaken,
    /// Database failure.
    #[error(transparent)]
    Db(sqlx::Error),
}

impl From<sqlx::Error> for EngagementError {
    fn from(err: sqlx::Error) -> Self {
        if let sqlx::Error::Database(db) = &err {
            let msg = db.message().to_owned();
            if msg.contains("belongs to provider") {
                return Self::ProviderMismatch(msg);
            }
            if db.code().as_deref() == Some("23505")
                && db.constraint().is_some_and(|c| c.contains("code"))
            {
                return Self::Invalid(
                    "code",
                    "taken",
                    "this engagement code is taken in the org".to_owned(),
                );
            }
            if matches!(db.code().as_deref(), Some("23514" | "P0001")) {
                return Self::InvalidState(msg);
            }
        }
        Self::Db(err)
    }
}

pub(crate) fn invalid(field: &'static str, code: &'static str, msg: &str) -> EngagementError {
    EngagementError::Invalid(field, code, msg.to_owned())
}

/// The revision of a row: its `updated_at` in microseconds (opaque to clients).
#[must_use]
pub fn rev_of(updated_at: OffsetDateTime) -> String {
    (updated_at.unix_timestamp_nanos() / 1_000).to_string()
}

/// A party of the engagement (slug + name).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct Party {
    /// Slug.
    pub slug: String,
    /// Display name.
    pub name: String,
}

/// The team of a team engagement.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct TeamBrief {
    /// Slug.
    pub slug: String,
    /// Name.
    pub name: String,
    /// `per_member` | `team_rate`, frozen when the engagement started (mirrored from Ever Now).
    pub billing_mode: String,
    /// "Billed per member" | "Billed as a team".
    pub billing_mode_label: String,
}

/// What the customer asked for through the direct door (from the engagement's plan).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct RequestedSubject {
    /// The agent's slug.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    /// The team's slug.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub team: Option<String>,
    /// The person's slug (a human engagement).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub person: Option<String>,
    /// Hours the customer mentioned (a hint: hours are bought on Ever Now or billed by the provider).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hours: Option<i32>,
}

/// An engagement (customer, provider and staff DTO — no money: Ever Ops holds no price).
#[derive(Debug, Clone, PartialEq, Serialize, ToSchema)]
pub struct Engagement {
    /// Id.
    pub id: Uuid,
    /// `ACME-01` (unique per org).
    pub code: String,
    /// `agent` | `team` | `human` (human hours only, no machines).
    pub kind: String,
    /// `draft` | `trial` | `active` | `paused` | `ended`.
    pub state: String,
    /// `ever_now` | `ever_works` | `direct` (billing spec §1).
    pub channel: String,
    /// `provider_site` | `upwork` | `offline` (direct engagements).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub direct_source: Option<String>,
    /// The customer org.
    pub customer: Party,
    /// The provider ("operated by …").
    pub provider: Party,
    /// The team (team engagements).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub team: Option<TeamBrief>,
    /// What the customer asked for (direct door).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub requested: Option<RequestedSubject>,
    /// `buyer_approves` | `provider_decides` | `no_gate` (the customer's choice).
    pub gate_mode: String,
    /// Days the workspace export is kept after offboarding (7–180).
    pub retention_days: i32,
    /// Booked start.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(with = "time::serde::rfc3339::option")]
    #[schema(value_type = Option<String>, format = DateTime)]
    pub starts_at: Option<OffsetDateTime>,
    /// Started.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(with = "time::serde::rfc3339::option")]
    #[schema(value_type = Option<String>, format = DateTime)]
    pub started_at: Option<OffsetDateTime>,
    /// Ended.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(with = "time::serde::rfc3339::option")]
    #[schema(value_type = Option<String>, format = DateTime)]
    pub ended_at: Option<OffsetDateTime>,
    /// The Ever Now profile bought (Ever Now engagements).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ever_now: Option<EverNowLink>,
    /// Created.
    #[serde(with = "time::serde::rfc3339")]
    #[schema(value_type = String, format = DateTime)]
    pub created_at: OffsetDateTime,
    /// The engagement's instances (detail reads only).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub instances: Option<Vec<Instance>>,
    /// The revision to send back as `If-Match` (staff edits).
    pub rev: String,
}

pub(crate) const COLUMNS: &str = "e.id, e.code, e.kind::text AS kind, e.state::text AS state, e.channel::text AS channel, \
    e.direct_source, e.team_billing_mode::text AS team_billing_mode, e.plan, e.gate_mode::text AS gate_mode, \
    e.retention_days, e.starts_at, e.started_at, e.ended_at, e.created_at, e.updated_at, \
    pt.org_slug, pt.org_name, pt.provider_slug, pt.provider_name, pt.team_slug, pt.team_name, \
    l.handle::text AS link_handle, l.profile_url AS link_url, l.kind AS link_kind, l.badges AS link_badges, \
    l.sync_state AS link_sync_state";

const FROM: &str = "engagements e LEFT JOIN LATERAL engagement_parties(e.id) pt ON true \
    LEFT JOIN ever_now_profile_links l ON l.id = e.ever_now_profile_link_id AND l.archived_at IS NULL";

/// "Billed per member" | "Billed as a team".
#[must_use]
pub fn billing_mode_label(mode: &str) -> &'static str {
    if mode == "per_member" {
        "Billed per member"
    } else {
        "Billed as a team"
    }
}

pub(crate) fn from_row(r: &PgRow) -> Result<Engagement, sqlx::Error> {
    let plan: Value = r.try_get("plan")?;
    let team = match (
        r.try_get::<Option<String>, _>("team_slug")?,
        r.try_get::<Option<String>, _>("team_billing_mode")?,
    ) {
        (Some(slug), Some(mode)) => Some(TeamBrief {
            slug,
            name: r
                .try_get::<Option<String>, _>("team_name")?
                .unwrap_or_default(),
            billing_mode_label: billing_mode_label(&mode).to_owned(),
            billing_mode: mode,
        }),
        _ => None,
    };
    let ever_now = match r.try_get::<Option<String>, _>("link_handle")? {
        Some(handle) => Some(EverNowLink {
            handle,
            profile_url: r.try_get("link_url")?,
            kind: r.try_get("link_kind")?,
            badges: r.try_get("link_badges")?,
            sync_state: r.try_get("link_sync_state")?,
        }),
        None => None,
    };
    Ok(Engagement {
        id: r.try_get("id")?,
        code: r.try_get("code")?,
        kind: r.try_get("kind")?,
        state: r.try_get("state")?,
        channel: r.try_get("channel")?,
        direct_source: r.try_get("direct_source")?,
        customer: Party {
            slug: r
                .try_get::<Option<String>, _>("org_slug")?
                .unwrap_or_default(),
            name: r
                .try_get::<Option<String>, _>("org_name")?
                .unwrap_or_default(),
        },
        provider: Party {
            slug: r
                .try_get::<Option<String>, _>("provider_slug")?
                .unwrap_or_default(),
            name: r
                .try_get::<Option<String>, _>("provider_name")?
                .unwrap_or_default(),
        },
        team,
        requested: plan
            .get("requested")
            .and_then(|v| serde_json::from_value(v.clone()).ok()),
        gate_mode: r.try_get("gate_mode")?,
        retention_days: r.try_get("retention_days")?,
        starts_at: r.try_get("starts_at")?,
        started_at: r.try_get("started_at")?,
        ended_at: r.try_get("ended_at")?,
        ever_now,
        created_at: r.try_get("created_at")?,
        instances: None,
        rev: rev_of(r.try_get("updated_at")?),
    })
}

/// `?state&provider` (customer) / `?state` (provider) / `?state&provider&org` (staff).
#[derive(Debug, Default, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct EngagementFilter {
    /// `draft` | `trial` | `active` | `paused` | `ended`.
    pub state: Option<String>,
    /// A provider's slug.
    pub provider: Option<String>,
    /// A customer org's id (staff only).
    pub org: Option<Uuid>,
}

const STATES: [&str; 5] = ["draft", "trial", "active", "paused", "ended"];

pub(crate) fn check_filter(f: &EngagementFilter) -> Result<(), EngagementError> {
    if f.state.as_deref().is_some_and(|s| !STATES.contains(&s)) {
        return Err(invalid(
            "state",
            "enum_invalid",
            "state is draft, trial, active, paused or ended",
        ));
    }
    Ok(())
}

/// The engagements one side sees.
pub async fn list(
    conn: &mut PgConnection,
    side: Side,
    f: &EngagementFilter,
) -> Result<Vec<Engagement>, EngagementError> {
    check_filter(f)?;
    let (scope, key) = side.filter("e");
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {COLUMNS} FROM {FROM} WHERE {scope} AND ($2::text IS NULL OR e.state::text = $2) \
           AND ($3::text IS NULL OR pt.provider_slug = $3) ORDER BY e.created_at DESC, e.id"
    )))
    .bind(key)
    .bind(&f.state)
    .bind(&f.provider)
    .fetch_all(&mut *conn)
    .await?;
    rows.iter()
        .map(from_row)
        .collect::<Result<_, _>>()
        .map_err(Into::into)
}

/// One engagement of one side, with its instances.
pub async fn get(
    conn: &mut PgConnection,
    side: Side,
    id: Uuid,
) -> Result<Engagement, EngagementError> {
    let (scope, key) = side.filter("e");
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {COLUMNS} FROM {FROM} WHERE {scope} AND e.id = $2"
    )))
    .bind(key)
    .bind(id)
    .fetch_optional(&mut *conn)
    .await?;
    let mut e = from_row(&row.ok_or(EngagementError::NotFound)?)?;
    e.instances = Some(ever_ops_domain_instances::of_engagement(conn, side, e.id).await?);
    Ok(e)
}

/// The customer's id of an engagement it can see (customer routes are not org-scoped in the path).
pub async fn org_of(conn: &mut PgConnection, id: Uuid) -> Result<Uuid, EngagementError> {
    sqlx::query_scalar(
        "SELECT org_id FROM engagements WHERE id = $1 AND org_id = ANY (app_org_ids())",
    )
    .bind(id)
    .fetch_optional(conn)
    .await?
    .ok_or(EngagementError::NotFound)
}

// ── gate settings ────────────────────────────────────────────────────────────────────────────────

/// The current waiver behind `provider_decides` / `no_gate`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct Waiver {
    /// Id (`waiver_ref`).
    pub id: Uuid,
    /// The mode it allows.
    pub gate_mode: String,
    /// The waiver text version accepted (`legal_versions`).
    pub legal_version_id: Uuid,
    /// That text's version (`2026.11`).
    pub version: String,
    /// The trusted kinds the customer saw (provider_decides).
    pub trusted_action_kinds: Vec<String>,
    /// Accepted by (a user of the customer org).
    pub accepted_by: Uuid,
    /// When.
    #[serde(with = "time::serde::rfc3339")]
    #[schema(value_type = String, format = DateTime)]
    pub accepted_at: OffsetDateTime,
}

/// A standing production-deploy consent (no_gate, automated agents only).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct DeployConsent {
    /// The consent (`consent_ref` in the runtime's config).
    pub id: Uuid,
    /// The environment.
    pub env: String,
    /// The consent text version accepted.
    pub version: String,
    /// Accepted by.
    pub accepted_by: Uuid,
    /// When.
    #[serde(with = "time::serde::rfc3339")]
    #[schema(value_type = String, format = DateTime)]
    pub accepted_at: OffsetDateTime,
}

/// `GateSettings` (api-spec §5.2B) — the same names the runtime receives (§7). Read-only here.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct GateSettings {
    /// `buyer_approves` | `provider_decides` | `no_gate`.
    pub gate_mode: String,
    /// The current waiver's id (non-default modes).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub waiver_ref: Option<Uuid>,
    /// The current waiver.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub waiver: Option<Waiver>,
    /// Kinds the provider decides (provider_decides; never deploy or merge).
    pub trusted_action_kinds: Vec<String>,
    /// Environments the agent may deploy to (default none).
    pub deploy_envs: Vec<String>,
    /// "Agent may merge" (each merge is still approved).
    pub merge_enabled: bool,
    /// Members may approve (not only owners).
    pub members_can_approve: bool,
    /// True only while a standing consent covers production under no_gate.
    pub production_deploy_approved: bool,
    /// Standing deploy consents.
    pub deploy_consents: Vec<DeployConsent>,
    /// Workspace export retention (7–180 days).
    pub retention_days: i32,
    /// Legal hold (stops the retention wipe).
    pub legal_hold: bool,
    /// What a `provider_decides` waiver would trust now: the provider's newest proposal, else the
    /// list accepted last (the owner reads it before accepting).
    pub provider_trusted_action_kinds: Vec<String>,
    /// The provider's pending trusted-kinds proposal, if any.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub trusted_actions_proposal: Option<gate::TrustedProposal>,
    /// Whether the engagement has an automated agent (only then is a standing deploy consent
    /// possible, under `no_gate`).
    pub has_automated_agent: bool,
    /// The current waiver texts to accept (`waiver_version` of `PUT …/gate`).
    pub waiver_texts: gate::WaiverTexts,
    /// The current deploy-consent text (`consent_version` of `POST …/deploy-consents`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub deploy_consent_text: Option<gate::LegalText>,
    /// The revision to send back as `If-Match` with `PUT …/gate`.
    pub rev: String,
}

/// The gate settings of an engagement as one side sees them (`None` = staff on the system pool;
/// read-only everywhere here: the customer owns them).
pub async fn gate(
    conn: &mut PgConnection,
    side: Option<Side>,
    id: Uuid,
) -> Result<GateSettings, EngagementError> {
    let (scope, key) = match side {
        Some(side) => side.filter("e"),
        None => (
            "/* tenancy: staff on the system pool */ e.id = $1".to_owned(),
            id,
        ),
    };
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "/* tenancy: {{scope}} is the side's tenant filter (staff: the engagement's id) */ \
         SELECT g.gate_mode::text AS gate_mode, g.trusted_action_kinds::text[] AS trusted, g.deploy_envs, \
           g.merge_enabled, g.members_can_approve, g.retention_days, g.legal_hold, g.waiver_ref, \
           g.production_deploy_approved, e.updated_at, engagement_has_automated_agent(e.id) AS automated \
         FROM engagement_gate_config g JOIN engagements e ON e.id = g.engagement_id \
         WHERE {scope} AND e.id = $2"
    )))
    .bind(key)
    .bind(id)
    .fetch_optional(&mut *conn)
    .await?
    .ok_or(EngagementError::NotFound)?;
    let waiver_ref: Option<Uuid> = row.try_get("waiver_ref")?;
    let waiver = match waiver_ref {
        Some(w) => sqlx::query(
            "SELECT w.id, w.gate_mode::text AS gate_mode, w.legal_version_id, v.version, \
               w.trusted_action_kinds::text[] AS trusted, w.accepted_by, w.accepted_at \
             FROM waiver_acceptances w JOIN legal_versions v ON v.id = w.legal_version_id \
             WHERE w.id = $1 AND w.engagement_id = $2 /* tenancy: the engagement just read in scope (RLS on the app pool) */",
        )
        .bind(w)
        .bind(id)
        .fetch_optional(&mut *conn)
        .await?
        .map(|r| -> Result<Waiver, sqlx::Error> {
            Ok(Waiver {
                id: r.try_get("id")?,
                gate_mode: r.try_get("gate_mode")?,
                legal_version_id: r.try_get("legal_version_id")?,
                version: r.try_get("version")?,
                trusted_action_kinds: r.try_get("trusted")?,
                accepted_by: r.try_get("accepted_by")?,
                accepted_at: r.try_get("accepted_at")?,
            })
        })
        .transpose()?,
        None => None,
    };
    let consents = sqlx::query(
        "SELECT d.id, d.env, v.version, d.accepted_by, d.accepted_at FROM deploy_consents d \
           JOIN engagements e ON e.id = d.engagement_id JOIN legal_versions v ON v.id = d.legal_version_id \
         WHERE d.engagement_id = $1 AND d.withdrawn_at IS NULL AND e.gate_mode = 'no_gate' AND d.env = ANY (e.deploy_envs) \
           /* tenancy: the engagement just read in scope (RLS on the app pool) */ ORDER BY d.env",
    )
    .bind(id)
    .fetch_all(&mut *conn)
    .await?
    .iter()
    .map(|r| -> Result<DeployConsent, sqlx::Error> {
        Ok(DeployConsent {
            id: r.try_get("id")?,
            env: r.try_get("env")?,
            version: r.try_get("version")?,
            accepted_by: r.try_get("accepted_by")?,
            accepted_at: r.try_get("accepted_at")?,
        })
    })
    .collect::<Result<Vec<_>, _>>()?;
    let (proposal, provider_list) = gate::provider_list(conn, id).await?;
    let (waiver_texts, deploy_consent_text) = gate::texts(conn).await?;
    Ok(GateSettings {
        gate_mode: row.try_get("gate_mode")?,
        waiver_ref,
        waiver,
        trusted_action_kinds: row.try_get("trusted")?,
        deploy_envs: row.try_get("deploy_envs")?,
        merge_enabled: row.try_get("merge_enabled")?,
        members_can_approve: row.try_get("members_can_approve")?,
        production_deploy_approved: row.try_get("production_deploy_approved")?,
        deploy_consents: consents,
        retention_days: row.try_get("retention_days")?,
        legal_hold: row.try_get("legal_hold")?,
        provider_trusted_action_kinds: provider_list,
        trusted_actions_proposal: proposal,
        has_automated_agent: row.try_get("automated")?,
        waiver_texts,
        deploy_consent_text,
        rev: rev_of(row.try_get("updated_at")?),
    })
}

// ── the direct door (customer) ───────────────────────────────────────────────────────────────────

/// `POST /v1/client/orgs/{org}/engagements` — the direct door (no money in Ever Ops).
#[derive(Debug, Clone, Deserialize, Serialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct DirectRequest {
    /// The provider's slug.
    pub provider: String,
    /// An agent's slug (exactly one of agent / team / person).
    #[serde(default)]
    pub agent: Option<String>,
    /// A team's slug.
    #[serde(default)]
    pub team: Option<String>,
    /// A person's slug (a human engagement, §5.2A).
    #[serde(default)]
    pub person: Option<String>,
    /// `hire` (trials apply through `/v1/client/trials`).
    pub intent: String,
    /// Hours the customer has in mind (a hint for the provider; 1–2 000).
    #[serde(default)]
    pub hours: Option<i32>,
}

/// `202` of the direct door.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct DoorAnswer {
    /// The draft engagement.
    pub engagement_id: Uuid,
    /// `agent` | `team` | `human`.
    pub kind: String,
    /// `draft`.
    pub state: String,
    /// The code (`ACME-01`).
    pub code: String,
    /// What happens next: `provider_review` (the provider confirms the draft and books the start).
    pub next: String,
}

/// What a request names, resolved against the public catalogue.
struct Subject {
    kind: &'static str,
    link_kind: &'static str,
    id: Uuid,
    provider_id: Uuid,
}

async fn subject(conn: &mut PgConnection, r: &DirectRequest) -> Result<Subject, EngagementError> {
    let named = [r.agent.is_some(), r.team.is_some(), r.person.is_some()]
        .iter()
        .filter(|b| **b)
        .count();
    if named != 1 {
        return Err(invalid(
            "agent",
            "required",
            "name exactly one of agent, team or person",
        ));
    }
    let (kind, link_kind, table, slug) = match (&r.agent, &r.team, &r.person) {
        (Some(s), _, _) => ("agent", "agent", "agent_profiles", s),
        (_, Some(s), _) => ("team", "team", "teams", s),
        (_, _, Some(s)) => ("human", "person", "people", s),
        _ => unreachable!("exactly one is named"),
    };
    // What the public catalogue sells: listed agents and teams; people with a sellable role.
    let (extra, sellable) = if table == "people" {
        (", sold_alone_in_ops", "human_role IS NOT NULL")
    } else {
        (", true AS sold_alone_in_ops", "listed")
    };
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "/* tenancy: public catalogue read — published + approved rows of any provider */ \
         SELECT id, provider_id{extra} FROM {table} \
         WHERE slug = $1 AND publication = 'published' AND moderation = 'approved' AND archived_at IS NULL \
           AND {sellable}"
    )))
    .bind(slug)
    .fetch_optional(&mut *conn)
    .await?;
    let Some(row) = row else {
        return Err(invalid(
            kind_field(kind),
            "not_found",
            "no such published profile",
        ));
    };
    if kind == "human" && !row.try_get::<bool, _>("sold_alone_in_ops")? {
        return Err(EngagementError::InvalidState(
            "this person is only sold within a team".to_owned(),
        ));
    }
    Ok(Subject {
        kind,
        link_kind,
        id: row.try_get("id")?,
        provider_id: row.try_get("provider_id")?,
    })
}

const fn kind_field(kind: &str) -> &'static str {
    match kind.as_bytes() {
        b"agent" => "agent",
        b"team" => "team",
        _ => "person",
    }
}

/// A code for a new engagement of `org`: the org slug's first letters + a sequence (`ACME-01`).
async fn next_code(conn: &mut PgConnection, org: Uuid) -> Result<String, EngagementError> {
    let slug: String = sqlx::query_scalar(
        "SELECT slug::text FROM organizations WHERE id = $1 AND id = ANY (app_org_ids())",
    )
    .bind(org)
    .fetch_optional(&mut *conn)
    .await?
    .unwrap_or_default();
    code_for(conn, org, &slug).await
}

pub(crate) async fn code_for(
    conn: &mut PgConnection,
    org: Uuid,
    slug: &str,
) -> Result<String, EngagementError> {
    // Codes are counted per org: one request at a time picks the next free one.
    sqlx::query(
        "SELECT pg_advisory_xact_lock(hashtextextended('engagement-code:' || $1::text, 0))",
    )
    .bind(org)
    .execute(&mut *conn)
    .await?;
    let mut prefix: String = slug
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .take(8)
        .collect::<String>()
        .to_ascii_uppercase();
    if prefix.is_empty() {
        prefix.push_str("ENG");
    }
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM engagements WHERE org_id = $1")
        .bind(org)
        .fetch_one(&mut *conn)
        .await?;
    for k in (n + 1)..(n + 50) {
        let code = format!("{prefix}-{k:02}");
        let taken: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM engagements WHERE org_id = $1 AND code = $2)",
        )
        .bind(org)
        .bind(&code)
        .fetch_one(&mut *conn)
        .await?;
        if !taken {
            return Ok(code);
        }
    }
    Err(EngagementError::InvalidState(
        "no free engagement code".to_owned(),
    ))
}

/// How many trial / active engagements a team runs across all customers, and its concurrency.
///Read on the system pool: a count, no customer data.
pub async fn team_load(sys: &sqlx::PgPool, team: Uuid) -> Result<(i64, i32), sqlx::Error> {
    sqlx::query_as(
        "/* tenancy: a count across customers for the capacity rule, no row leaves */ \
         SELECT (SELECT count(*) FROM engagements WHERE team_id = $1 AND state IN ('trial','active') \
                   AND archived_at IS NULL), \
                (SELECT concurrency FROM teams WHERE id = $1)",
    )
    .bind(team)
    .fetch_one(sys)
    .await
}

/// The direct door: a `draft` engagement on the provider's desk (no money in Ever Ops). Returns the
/// answer and the provider (for its desk's event and the audit row).
pub async fn request_direct(
    conn: &mut PgConnection,
    sys: &sqlx::PgPool,
    org: Uuid,
    r: &DirectRequest,
) -> Result<(DoorAnswer, Uuid), EngagementError> {
    if r.intent != "hire" {
        return Err(invalid(
            "intent",
            "enum_invalid",
            "intent is hire (trials apply through /v1/client/trials)",
        ));
    }
    if r.hours.is_some_and(|h| !(1..=2000).contains(&h)) {
        return Err(invalid("hours", "out_of_range", "hours are 1–2 000"));
    }
    let provider: Option<(Uuid, String)> = sqlx::query_as(
        "/* tenancy: public read — active providers are readable by all (providers RLS) */ \
         SELECT id, integrates_via FROM providers WHERE slug = $1 AND status = 'active' AND archived_at IS NULL",
    )
    .bind(&r.provider)
    .fetch_optional(&mut *conn)
    .await?;
    let Some((provider_id, integrates_via)) = provider else {
        return Err(invalid("provider", "not_found", "no such active provider"));
    };
    let s = subject(conn, r).await?;
    if s.provider_id != provider_id {
        return Err(EngagementError::ProviderMismatch(format!(
            "the {} is not offered by provider `{}`",
            s.kind, r.provider
        )));
    }
    let listed: Option<Option<String>> = sqlx::query_scalar(
        "SELECT profile_url FROM ever_now_profile_links WHERE subject_kind = $1 AND subject_id = $2 \
           AND provider_id = $3 AND sync_state = 'active' AND archived_at IS NULL",
    )
    .bind(s.link_kind)
    .bind(s.id)
    .bind(provider_id)
    .fetch_optional(&mut *conn)
    .await?;
    if let Some(url) = listed {
        return Err(EngagementError::BuyOnEverNow(url));
    }
    if integrates_via == "ever_now_only" {
        return Err(EngagementError::BuyOnEverNow(None));
    }
    let mut team_mode: Option<String> = None;
    if s.kind == "team" {
        let (running, cap) = team_load(sys, s.id).await?;
        if running >= i64::from(cap) {
            return Err(EngagementError::TeamAtCapacity);
        }
        team_mode = sqlx::query_scalar(
            "/* tenancy: public catalogue read — the team was resolved as published + approved */ \
             SELECT billing_mode::text FROM teams WHERE id = $1",
        )
        .bind(s.id)
        .fetch_optional(&mut *conn)
        .await?;
    }
    let code = next_code(conn, org).await?;
    let requested = RequestedSubject {
        agent: r.agent.clone(),
        team: r.team.clone(),
        person: r.person.clone(),
        hours: r.hours,
    };
    let plan = json!({ "requested": requested, "intent": "hire", "via": "direct_door" });
    let id: Uuid = sqlx::query_scalar(
        "INSERT INTO engagements (org_id, provider_id, team_id, kind, team_billing_mode, code, channel, direct_source, plan) \
         VALUES ($1, $2, $3, $4::engagement_kind, $5::team_billing_mode, $6, 'direct', 'provider_site', $7) RETURNING id",
    )
    .bind(org)
    .bind(provider_id)
    .bind((s.kind == "team").then_some(s.id))
    .bind(s.kind)
    .bind(team_mode)
    .bind(&code)
    .bind(plan)
    .fetch_one(&mut *conn)
    .await?;
    Ok((
        DoorAnswer {
            engagement_id: id,
            kind: s.kind.to_owned(),
            state: "draft".to_owned(),
            code,
            next: "provider_review".to_owned(),
        },
        provider_id,
    ))
}
