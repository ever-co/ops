// SPDX-License-Identifier: Apache-2.0
//! The staff side (api-spec §6.3, `platform.engagements.write`), on the system pool: every
//! provider's engagements, create one on a provider's behalf (stage-1 manual operations, an Ever
//! Now order entered by hand, a direct contract), edit the booking and start it. Every query names
//! its filters explicitly — the system pool has no tenant scope.

use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::PgConnection;
use time::OffsetDateTime;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::{
    COLUMNS, Engagement, EngagementError, EngagementFilter, RequestedSubject, check_filter,
    code_for, from_row, invalid,
};

const STAFF_FROM: &str = "engagements e CROSS JOIN LATERAL ( \
      SELECT o.slug::text AS org_slug, o.name AS org_name, p.slug::text AS provider_slug, \
             p.display_name AS provider_name, t.slug::text AS team_slug, t.name AS team_name \
      FROM organizations o JOIN providers p ON p.id = e.provider_id LEFT JOIN teams t ON t.id = e.team_id \
      WHERE o.id = e.org_id) pt \
    LEFT JOIN ever_now_profile_links l ON l.id = e.ever_now_profile_link_id AND l.archived_at IS NULL";

/// Every provider's engagements (filters optional).
pub async fn list(
    sys: &mut PgConnection,
    f: &EngagementFilter,
) -> Result<Vec<Engagement>, EngagementError> {
    check_filter(f)?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "/* tenancy: staff on the system pool — every provider */ SELECT {COLUMNS} FROM {STAFF_FROM} \
         WHERE ($1::text IS NULL OR e.state::text = $1) AND ($2::text IS NULL OR pt.provider_slug = $2) \
           AND ($3::uuid IS NULL OR e.org_id = $3) ORDER BY e.created_at DESC, e.id LIMIT 500"
    )))
    .bind(&f.state)
    .bind(&f.provider)
    .bind(f.org)
    .fetch_all(sys)
    .await?;
    rows.iter()
        .map(from_row)
        .collect::<Result<_, _>>()
        .map_err(Into::into)
}

/// One engagement with its instances.
pub async fn get(sys: &mut PgConnection, id: Uuid) -> Result<Engagement, EngagementError> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "/* tenancy: staff on the system pool — any provider */ SELECT {COLUMNS} FROM {STAFF_FROM} WHERE e.id = $1"
    )))
    .bind(id)
    .fetch_optional(&mut *sys)
    .await?;
    let mut e = from_row(&row.ok_or(EngagementError::NotFound)?)?;
    e.instances = Some(ever_ops_domain_instances::of_engagement_staff(sys, id).await?);
    Ok(e)
}

/// `POST /v1/staff/engagements` 🔁 (no money: prices and purchases are Ever Now's).
#[derive(Debug, Clone, Deserialize, Serialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct StaffDraft {
    /// The customer org.
    pub org_id: Uuid,
    /// The provider's slug.
    pub provider: String,
    /// `agent` | `team` | `human`.
    pub kind: String,
    /// The team's slug (team engagements).
    #[serde(default)]
    pub team: Option<String>,
    /// The agent asked for (agent engagements; recorded on the plan, instances are requested later).
    #[serde(default)]
    pub agent: Option<String>,
    /// The person (human engagements).
    #[serde(default)]
    pub person: Option<String>,
    /// `ever_now` | `ever_works` | `direct`.
    pub channel: String,
    /// `provider_site` | `upwork` | `offline` (direct only).
    #[serde(default)]
    pub direct_source: Option<String>,
    /// `ACME-01` (default: generated from the org's slug).
    #[serde(default)]
    pub code: Option<String>,
    /// Booked start.
    #[serde(default, with = "time::serde::rfc3339::option")]
    #[schema(value_type = Option<String>, format = DateTime)]
    pub starts_at: Option<OffsetDateTime>,
    /// The outside contract (an Upwork contract id, …).
    #[serde(default)]
    pub external_contract_ref: Option<String>,
}

fn valid_code(code: &str) -> bool {
    let b = code.as_bytes();
    (2..=32).contains(&b.len())
        && (b[0].is_ascii_uppercase() || b[0].is_ascii_digit())
        && b.iter()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || *c == b'-')
}

/// A profile of `provider` by slug in `table` (staff: any publication state).
async fn of_provider(
    sys: &mut PgConnection,
    table: &'static str,
    provider: Uuid,
    slug: &str,
    field: &'static str,
) -> Result<Uuid, EngagementError> {
    let found: Option<(Uuid, Uuid)> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT id, provider_id FROM {table} WHERE slug = $1 AND archived_at IS NULL"
    )))
    .bind(slug)
    .fetch_optional(&mut *sys)
    .await?;
    match found {
        Some((id, p)) if p == provider => Ok(id),
        Some(_) => Err(EngagementError::ProviderMismatch(format!(
            "{field} `{slug}` belongs to another provider"
        ))),
        None => Err(invalid(field, "not_found", "no such profile")),
    }
}

/// Creates an engagement on a provider's behalf.
#[allow(clippy::too_many_lines, reason = "one draft, validated top to bottom")]
pub async fn create(sys: &mut PgConnection, d: &StaffDraft) -> Result<Engagement, EngagementError> {
    if !["agent", "team", "human"].contains(&d.kind.as_str()) {
        return Err(invalid(
            "kind",
            "enum_invalid",
            "kind is agent, team or human",
        ));
    }
    if !["ever_now", "ever_works", "direct"].contains(&d.channel.as_str()) {
        return Err(invalid(
            "channel",
            "enum_invalid",
            "channel is ever_now, ever_works or direct",
        ));
    }
    match (d.channel.as_str(), d.direct_source.as_deref()) {
        ("direct", Some("provider_site" | "upwork" | "offline"))
        | ("ever_now" | "ever_works", None) => {}
        ("direct", _) => {
            return Err(invalid(
                "direct_source",
                "required",
                "a direct engagement names its source: provider_site, upwork or offline",
            ));
        }
        _ => {
            return Err(invalid(
                "direct_source",
                "enum_invalid",
                "only a direct engagement has a direct_source",
            ));
        }
    }
    if d.code.as_deref().is_some_and(|c| !valid_code(c)) {
        return Err(invalid(
            "code",
            "enum_invalid",
            "code matches ^[A-Z0-9][A-Z0-9-]{1,31}$",
        ));
    }
    let org_slug: Option<String> = sqlx::query_scalar(
        "/* tenancy: staff on the system pool — the org the engagement is created for */ \
         SELECT slug::text FROM organizations WHERE id = $1 AND archived_at IS NULL",
    )
    .bind(d.org_id)
    .fetch_optional(&mut *sys)
    .await?;
    let Some(org_slug) = org_slug else {
        return Err(invalid("org_id", "not_found", "no such organization"));
    };
    let provider: Option<Uuid> = sqlx::query_scalar(
        "/* tenancy: staff — the provider the engagement is created for */ \
         SELECT id FROM providers WHERE slug = $1 AND archived_at IS NULL AND status IN ('onboarding', 'active')",
    )
    .bind(&d.provider)
    .fetch_optional(&mut *sys)
    .await?;
    let Some(provider_id) = provider else {
        return Err(invalid(
            "provider",
            "not_found",
            "no such onboarding or active provider",
        ));
    };
    let (team_id, team_mode) = match (d.kind.as_str(), &d.team) {
        ("team", Some(slug)) => {
            let id = of_provider(sys, "teams", provider_id, slug, "team").await?;
            let mode: String = sqlx::query_scalar(
                "SELECT billing_mode::text FROM teams WHERE id = $1 AND provider_id = $2",
            )
            .bind(id)
            .bind(provider_id)
            .fetch_one(&mut *sys)
            .await?;
            (Some(id), Some(mode))
        }
        ("team", None) => {
            return Err(invalid(
                "team",
                "required",
                "a team engagement names its team",
            ));
        }
        (_, Some(_)) => {
            return Err(invalid(
                "team",
                "enum_invalid",
                "only a team engagement names a team",
            ));
        }
        _ => (None, None),
    };
    if let Some(agent) = &d.agent {
        if d.kind == "human" {
            return Err(invalid(
                "agent",
                "enum_invalid",
                "a human engagement has no agent",
            ));
        }
        of_provider(sys, "agent_profiles", provider_id, agent, "agent").await?;
    }
    match (d.kind.as_str(), &d.person) {
        ("human", Some(slug)) => {
            of_provider(sys, "people", provider_id, slug, "person").await?;
        }
        ("human", None) => {
            return Err(invalid(
                "person",
                "required",
                "a human engagement names its person",
            ));
        }
        (_, Some(_)) => {
            return Err(invalid(
                "person",
                "enum_invalid",
                "only a human engagement names a person",
            ));
        }
        _ => {}
    }
    let code = match &d.code {
        Some(c) => c.clone(),
        None => code_for(sys, d.org_id, &org_slug).await?,
    };
    let requested = RequestedSubject {
        agent: d.agent.clone(),
        team: d.team.clone(),
        person: d.person.clone(),
        hours: None,
    };
    let id: Uuid = sqlx::query_scalar(
        "INSERT INTO engagements (org_id, provider_id, team_id, kind, team_billing_mode, code, channel, direct_source, \
           plan, starts_at, external_contract_ref) \
         VALUES ($1, $2, $3, $4::engagement_kind, $5::team_billing_mode, $6, $7::channel_kind, $8, $9, $10, $11) RETURNING id",
    )
    .bind(d.org_id)
    .bind(provider_id)
    .bind(team_id)
    .bind(&d.kind)
    .bind(team_mode)
    .bind(&code)
    .bind(&d.channel)
    .bind(&d.direct_source)
    .bind(json!({ "requested": requested, "via": "staff" }))
    .bind(d.starts_at)
    .bind(&d.external_contract_ref)
    .fetch_one(&mut *sys)
    .await?;
    get(sys, id).await
}

/// `PATCH /v1/staff/engagements/{id}` (+ `If-Match`): the booking, the lead operator, the outside
/// contract and the start (`draft → trial | active`, `trial → active`). Suspend, resume and end
/// are their own audited commands (`platform.engagements.suspend`); gate mode, deploy permissions
/// and retention are the customer's.
#[derive(Debug, Clone, Default, Deserialize, Serialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct StaffPatch {
    /// Booked start.
    #[serde(default, with = "time::serde::rfc3339::option")]
    #[schema(value_type = Option<String>, format = DateTime)]
    pub starts_at: Option<OffsetDateTime>,
    /// `trial` | `active` (starts the engagement).
    #[serde(default)]
    pub state: Option<String>,
    /// The lead operator (a person of the provider).
    #[serde(default)]
    pub lead_operator: Option<String>,
    /// The outside contract.
    #[serde(default)]
    pub external_contract_ref: Option<String>,
}

/// Applies `p` when `if_match` is current.
pub async fn patch(
    sys: &mut PgConnection,
    id: Uuid,
    if_match: &str,
    p: &StaffPatch,
) -> Result<(Engagement, Engagement), EngagementError> {
    let locked: Option<(OffsetDateTime, String, Uuid, Option<Uuid>)> = sqlx::query_as(
        "/* tenancy: staff on the system pool — the engagement by id */ \
         SELECT updated_at, state::text, provider_id, team_id FROM engagements WHERE id = $1 FOR UPDATE",
    )
    .bind(id)
    .fetch_optional(&mut *sys)
    .await?;
    let Some((updated_at, state, provider_id, team_id)) = locked else {
        return Err(EngagementError::NotFound);
    };
    let rev = crate::rev_of(updated_at);
    if rev != if_match {
        return Err(EngagementError::Stale(rev));
    }
    if let Some(to) = &p.state {
        let ok = matches!(
            (state.as_str(), to.as_str()),
            ("draft", "trial" | "active") | ("trial", "active")
        );
        if !ok {
            return Err(EngagementError::InvalidState(format!(
                "an engagement in {state} cannot move to {to} here (suspend / resume / end are their own commands)"
            )));
        }
        if let Some(team) = team_id
            && state == "draft"
        {
            // The team row lock serialises concurrent starts of the same team (no write skew).
            sqlx::query("SELECT id FROM teams WHERE id = $1 AND provider_id = $2 FOR UPDATE")
                .bind(team)
                .bind(provider_id)
                .execute(&mut *sys)
                .await?;
            let (running, cap) = sqlx::query_as::<_, (i64, i32)>(
                "SELECT (SELECT count(*) FROM engagements WHERE team_id = $1 AND state IN ('trial','active') \
                           AND archived_at IS NULL AND provider_id = $2), \
                        (SELECT concurrency FROM teams WHERE id = $1 AND provider_id = $2)",
            )
            .bind(team)
            .bind(provider_id)
            .fetch_one(&mut *sys)
            .await?;
            if running >= i64::from(cap) {
                return Err(EngagementError::TeamAtCapacity);
            }
        }
    }
    let lead = match &p.lead_operator {
        Some(slug) => Some(of_provider(sys, "people", provider_id, slug, "lead_operator").await?),
        None => None,
    };
    let before = get(sys, id).await?;
    sqlx::query(
        "UPDATE engagements SET starts_at = coalesce($3, starts_at), \
           state = coalesce($4::engagement_state, state), \
           started_at = CASE WHEN $4::text IS NOT NULL THEN coalesce(started_at, now()) ELSE started_at END, \
           lead_operator_person_id = coalesce($5, lead_operator_person_id), \
           external_contract_ref = coalesce($6, external_contract_ref) \
         WHERE id = $1 AND provider_id = $2",
    )
    .bind(id)
    .bind(provider_id)
    .bind(p.starts_at)
    .bind(&p.state)
    .bind(lead)
    .bind(&p.external_contract_ref)
    .execute(&mut *sys)
    .await?;
    let after = get(sys, id).await?;
    Ok((before, after))
}
