// SPDX-License-Identifier: Apache-2.0
//! Ever Ops's view of agent instances (the machines themselves are Ever One's).
//!
//! An instance is requested by Ever Ops staff for an engagement (`requested`), provisioned by the
//! worker job `instance.provision` through Ever One's Provisioner API (the vendored contract behind
//! [`ever_ops_platform_api::Provisioner`]) — `provisioning` with a `machines` mirror row — and enrols
//! itself later (`/v1/instance/enroll`). Customers and providers read their instances under RLS;
//! the agent's name comes from `instance_agent()`, which answers only a party of the instance.

pub mod platform_events;
pub mod provision;
pub mod staff;

use serde::Serialize;
use sqlx::postgres::PgRow;
use sqlx::{PgConnection, Row};
use time::OffsetDateTime;
use utoipa::ToSchema;
use uuid::Uuid;

/// Where a read comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    /// The customer surface: one org of the caller.
    Customer(Uuid),
    /// The provider surface: the caller's provider.
    Provider(Uuid),
}

impl Side {
    /// The tenant filter on alias `alias` with the key bound as `$1`.
    #[must_use]
    pub fn filter(self, alias: &str) -> (String, Uuid) {
        match self {
            Self::Customer(org) => (
                format!("{alias}.org_id = $1 AND {alias}.org_id = ANY (app_org_ids())"),
                org,
            ),
            Self::Provider(p) => (
                format!(
                    "{alias}.provider_id = $1 AND {alias}.provider_id = ANY (app_provider_ids())"
                ),
                p,
            ),
        }
    }
}

/// The agent an instance runs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct AgentBrief {
    /// Slug.
    pub slug: String,
    /// Name ("Jolt").
    pub name: String,
    /// `operated` | `automated` (frozen on the instance).
    pub badge: String,
}

/// An instance as its customer and provider see it (no machine, runtime or model data).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct Instance {
    /// Id.
    pub id: Uuid,
    /// The engagement.
    pub engagement_id: Uuid,
    /// The agent.
    pub agent: AgentBrief,
    /// "Jolt #2" (ordinal per org and agent).
    pub ordinal: i32,
    /// The customer's name for it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    /// `requested` | `provisioning` | `enrolling` | `ready` | `working` | `waiting` | `paused` |
    /// `suspended` | `archiving` | `destroyed` | `failed` (closed).
    pub state: String,
    /// Operated (true) or automated (false), frozen at creation.
    pub managed: bool,
    /// A trial instance.
    pub is_trial: bool,
    /// The team seat it fills (team engagements).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub team_seat: Option<Uuid>,
    /// Since when it is in this state.
    #[serde(with = "time::serde::rfc3339")]
    #[schema(value_type = String, format = DateTime)]
    pub state_changed_at: OffsetDateTime,
    /// Created.
    #[serde(with = "time::serde::rfc3339")]
    #[schema(value_type = String, format = DateTime)]
    pub created_at: OffsetDateTime,
}

const COLUMNS: &str = "i.id, i.engagement_id, i.ordinal, i.display_name, i.state::text AS state, i.managed, \
    i.is_trial, i.team_member_ref, i.state_changed_at, i.created_at, ia.agent_slug, ia.agent_name";

const FROM: &str = "agent_instances i LEFT JOIN LATERAL instance_agent(i.id) ia ON true";

pub(crate) fn instance_from(r: &PgRow) -> Result<Instance, sqlx::Error> {
    let managed: bool = r.try_get("managed")?;
    Ok(Instance {
        id: r.try_get("id")?,
        engagement_id: r.try_get("engagement_id")?,
        agent: AgentBrief {
            slug: r
                .try_get::<Option<String>, _>("agent_slug")?
                .unwrap_or_default(),
            name: r
                .try_get::<Option<String>, _>("agent_name")?
                .unwrap_or_default(),
            badge: if managed { "operated" } else { "automated" }.to_owned(),
        },
        ordinal: r.try_get("ordinal")?,
        display_name: r.try_get("display_name")?,
        state: r.try_get("state")?,
        managed,
        is_trial: r.try_get("is_trial")?,
        team_seat: r.try_get("team_member_ref")?,
        state_changed_at: r.try_get("state_changed_at")?,
        created_at: r.try_get("created_at")?,
    })
}

/// The instances of one engagement, as one side sees them.
pub async fn of_engagement(
    conn: &mut PgConnection,
    side: Side,
    engagement: Uuid,
) -> Result<Vec<Instance>, sqlx::Error> {
    let (scope, key) = side.filter("i");
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {COLUMNS} FROM {FROM} WHERE {scope} AND i.engagement_id = $2 ORDER BY i.created_at, i.id"
    )))
    .bind(key)
    .bind(engagement)
    .fetch_all(conn)
    .await?;
    rows.iter().map(instance_from).collect()
}

/// The instances of one engagement for staff (system pool, no tenant scope).
pub async fn of_engagement_staff(
    sys: &mut PgConnection,
    engagement: Uuid,
) -> Result<Vec<Instance>, sqlx::Error> {
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "/* tenancy: staff on the system pool — the engagement's instances */ SELECT {COLUMNS} \
         FROM agent_instances i JOIN LATERAL (SELECT a.slug::text AS agent_slug, a.name AS agent_name \
           FROM agent_profiles a WHERE a.id = i.agent_profile_id) ia ON true \
         WHERE i.engagement_id = $1 ORDER BY i.created_at, i.id"
    )))
    .bind(engagement)
    .fetch_all(sys)
    .await?;
    rows.iter().map(instance_from).collect()
}

/// The instances of one side, optionally of one engagement.
pub async fn list(
    conn: &mut PgConnection,
    side: Side,
    engagement: Option<Uuid>,
) -> Result<Vec<Instance>, sqlx::Error> {
    let (scope, key) = side.filter("i");
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {COLUMNS} FROM {FROM} WHERE {scope} AND ($2::uuid IS NULL OR i.engagement_id = $2) \
         ORDER BY i.created_at, i.id"
    )))
    .bind(key)
    .bind(engagement)
    .fetch_all(conn)
    .await?;
    rows.iter().map(instance_from).collect()
}

/// One instance of any of the caller's orgs (customer routes name the instance, not the org).
pub async fn get_for_customer(
    conn: &mut PgConnection,
    id: Uuid,
) -> Result<Option<Instance>, sqlx::Error> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {COLUMNS} FROM {FROM} WHERE i.id = $1 AND i.org_id = ANY (app_org_ids())"
    )))
    .bind(id)
    .fetch_optional(conn)
    .await?;
    row.as_ref().map(instance_from).transpose()
}
