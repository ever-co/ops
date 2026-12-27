// SPDX-License-Identifier: Apache-2.0
//! The staff side (api-spec §6.4, `platform.provisioning.run`), on the system pool: request an
//! instance for an engagement — `requested` plus the job `instance.provision` in the same
//! transaction — and read instances with their machine mirror and provisioning job.

use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::postgres::PgRow;
use sqlx::{PgConnection, Row};
use time::OffsetDateTime;
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use crate::AgentBrief;

/// Failures of a staff instance operation.
#[derive(Debug, thiserror::Error)]
pub enum InstanceError {
    /// No such engagement / instance.
    #[error("not found")]
    NotFound,
    /// A field is invalid (`field`, `code`, message).
    #[error("invalid {0}: {2}")]
    Invalid(&'static str, &'static str, String),
    /// The agent is another provider's.
    #[error("{0}")]
    ProviderMismatch(String),
    /// A state refusal (human engagement, paused / ended engagement, no available release).
    #[error("{0}")]
    InvalidState(String),
    /// Database failure.
    #[error(transparent)]
    Db(sqlx::Error),
}

impl From<sqlx::Error> for InstanceError {
    fn from(err: sqlx::Error) -> Self {
        if let sqlx::Error::Database(db) = &err
            && matches!(db.code().as_deref(), Some("P0001" | "23514"))
        {
            return Self::InvalidState(db.message().to_owned());
        }
        Self::Db(err)
    }
}

fn invalid(field: &'static str, code: &'static str, msg: &str) -> InstanceError {
    InstanceError::Invalid(field, code, msg.to_owned())
}

/// `POST /v1/staff/instances` 🔁.
#[derive(Debug, Clone, Deserialize, Serialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct InstanceRequest {
    /// The engagement (agent or team; never a human engagement).
    pub engagement_id: Uuid,
    /// The agent (of the engagement's provider).
    pub agent_slug: String,
    /// Team engagements: the seat to fill (default: the agent's first live seat in the team).
    #[serde(default)]
    pub team_member: Option<Uuid>,
    /// A release version (default: the agent's current release; must be `available`).
    #[serde(default)]
    pub release: Option<String>,
    /// `sandbox` | `vm` (default: the tenant's Ever One target policy).
    #[serde(default)]
    pub isolation: Option<String>,
    /// `small` | `standard` | `heavy` (default: the tier's class, PS §9.1).
    #[serde(default)]
    pub size: Option<String>,
    /// A trial instance (Ever One `mode: trial`).
    #[serde(default)]
    pub trial: Option<bool>,
}

/// `202` of an instance request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct InstanceRequested {
    /// The new instance.
    pub instance_id: Uuid,
    /// `requested`.
    pub state: String,
    /// The `instance.provision` job that asks Ever One for the machine.
    pub job_id: i64,
}

/// What a request resolved to (for the audit row).
#[derive(Debug, Clone)]
pub struct Resolved {
    /// The answer.
    pub requested: InstanceRequested,
    /// The engagement's org.
    pub org_id: Uuid,
    /// The engagement's provider.
    pub provider_id: Uuid,
}

/// Requests an instance: validates, inserts it (`requested`, ordinal per org and agent, `managed`
/// frozen by the database from the seat or profile) with its first state transition, and enqueues
/// `instance.provision` — all in the caller's transaction.
#[allow(
    clippy::too_many_lines,
    reason = "one request, validated top to bottom"
)]
pub async fn request(
    sys: &mut PgConnection,
    actor: Uuid,
    r: &InstanceRequest,
) -> Result<Resolved, InstanceError> {
    if r.isolation
        .as_deref()
        .is_some_and(|i| !["sandbox", "vm"].contains(&i))
    {
        return Err(invalid(
            "isolation",
            "enum_invalid",
            "isolation is sandbox or vm",
        ));
    }
    if r.size
        .as_deref()
        .is_some_and(|s| !["small", "standard", "heavy"].contains(&s))
    {
        return Err(invalid(
            "size",
            "enum_invalid",
            "size is small, standard or heavy",
        ));
    }
    let e = sqlx::query(
        "/* tenancy: staff on the system pool — any provider's engagement */ \
         SELECT org_id, provider_id, kind::text AS kind, state::text AS state, team_id FROM engagements WHERE id = $1",
    )
    .bind(r.engagement_id)
    .fetch_optional(&mut *sys)
    .await?
    .ok_or(InstanceError::NotFound)?;
    let (org_id, provider_id): (Uuid, Uuid) = (e.try_get("org_id")?, e.try_get("provider_id")?);
    let kind: String = e.try_get("kind")?;
    let state: String = e.try_get("state")?;
    let team_id: Option<Uuid> = e.try_get("team_id")?;
    if kind == "human" {
        return Err(InstanceError::InvalidState(
            "a human engagement has no instances".to_owned(),
        ));
    }
    if !["draft", "trial", "active"].contains(&state.as_str()) {
        return Err(InstanceError::InvalidState(format!(
            "the engagement is {state}: no new instance"
        )));
    }
    let agent = sqlx::query(
        "/* tenancy: staff — the agent is checked against the engagement's provider below */ \
         SELECT id, provider_id, current_release_id, runtime_default, max_instances FROM agent_profiles \
         WHERE slug = $1 AND archived_at IS NULL",
    )
    .bind(&r.agent_slug)
    .fetch_optional(&mut *sys)
    .await?
    .ok_or_else(|| invalid("agent_slug", "not_found", "no such agent"))?;
    let agent_id: Uuid = agent.try_get("id")?;
    if agent.try_get::<Uuid, _>("provider_id")? != provider_id {
        return Err(InstanceError::ProviderMismatch(format!(
            "agent `{}` is not an agent of the engagement's provider",
            r.agent_slug
        )));
    }
    let release: Option<Uuid> = match &r.release {
        Some(version) => {
            sqlx::query_scalar(
                "SELECT r.id FROM agent_releases r JOIN agent_profiles a ON a.id = r.agent_profile_id \
                 WHERE r.agent_profile_id = $1 AND a.provider_id = $2 AND r.version = $3 AND r.status = 'available'",
            )
            .bind(agent_id)
            .bind(provider_id)
            .bind(version)
            .fetch_optional(&mut *sys)
            .await?
        }
        None => {
            sqlx::query_scalar(
                "SELECT r.id FROM agent_releases r JOIN agent_profiles a ON a.current_release_id = r.id \
                 WHERE a.id = $1 AND a.provider_id = $2 AND r.status = 'available'",
            )
            .bind(agent_id)
            .bind(provider_id)
            .fetch_optional(&mut *sys)
            .await?
        }
    };
    let Some(release) = release else {
        return Err(InstanceError::InvalidState(
            "the agent has no available release (no instance starts on an unbuilt or blocked agent)"
                .to_owned(),
        ));
    };
    if team_id.is_none() && r.team_member.is_some() {
        return Err(invalid(
            "team_member",
            "enum_invalid",
            "only a team engagement's instance fills a team seat",
        ));
    }
    // One lock per agent: the ordinal ("Jolt #2", per org and agent), the agent's instance cap and
    // the seats' capacity are read and taken under it, so two requests never take the same.
    sqlx::query(
        "SELECT pg_advisory_xact_lock(hashtextextended('agent-instances:' || $1::text, 0))",
    )
    .bind(agent_id)
    .execute(&mut *sys)
    .await?;
    let cap: Option<i32> = agent.try_get("max_instances")?;
    if let Some(cap) = cap {
        let live: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM agent_instances WHERE agent_profile_id = $1 AND provider_id = $2 \
               AND state NOT IN ('destroyed', 'failed')",
        )
        .bind(agent_id)
        .bind(provider_id)
        .fetch_one(&mut *sys)
        .await?;
        if live >= i64::from(cap) {
            return Err(InstanceError::InvalidState(format!(
                "agent `{}` runs its maximum of {cap} instances",
                r.agent_slug
            )));
        }
    }
    let seat = match team_id {
        None => None,
        Some(team) => {
            // A seat of this agent with room: `team_members.instances` instances per seat, counting the
            // engagement's live instances on it.
            let seats: Vec<(Uuid, bool)> = sqlx::query_as(
                "SELECT tm.id, (SELECT count(*) FROM agent_instances x WHERE x.team_member_ref = tm.id \
                     AND x.engagement_id = $5 AND x.state NOT IN ('destroyed', 'failed')) < tm.instances AS free \
                 FROM team_members tm WHERE tm.team_id = $1 AND tm.agent_profile_id = $2 AND tm.provider_id = $3 \
                   AND upper_inf(tm.active_during) AND ($4::uuid IS NULL OR tm.id = $4) \
                 ORDER BY tm.position_order, tm.id",
            )
            .bind(team)
            .bind(agent_id)
            .bind(provider_id)
            .bind(r.team_member)
            .bind(r.engagement_id)
            .fetch_all(&mut *sys)
            .await?;
            if seats.is_empty() {
                return Err(invalid(
                    "team_member",
                    "not_found",
                    "the agent holds no live seat of this team",
                ));
            }
            let Some((seat, _)) = seats.into_iter().find(|(_, free)| *free) else {
                return Err(InstanceError::InvalidState(
                    "every seat of this agent in the team is filled".to_owned(),
                ));
            };
            Some(seat)
        }
    };
    let ordinal: i32 = sqlx::query_scalar(
        "SELECT coalesce(max(ordinal), 0) + 1 FROM agent_instances WHERE org_id = $1 AND agent_profile_id = $2",
    )
    .bind(org_id)
    .bind(agent_id)
    .fetch_one(&mut *sys)
    .await?;
    let runtime: String = agent.try_get("runtime_default")?;
    let id: Uuid = sqlx::query_scalar(
        "INSERT INTO agent_instances (org_id, provider_id, engagement_id, agent_profile_id, team_member_ref, release_id, \
           ordinal, runtime, is_trial) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9) RETURNING id",
    )
    .bind(org_id)
    .bind(provider_id)
    .bind(r.engagement_id)
    .bind(agent_id)
    .bind(seat)
    .bind(release)
    .bind(ordinal)
    .bind(&runtime)
    .bind(r.trial.unwrap_or(false))
    .fetch_one(&mut *sys)
    .await?;
    sqlx::query(
        "INSERT INTO instance_state_transitions (instance_id, org_id, provider_id, from_state, to_state, actor) \
         VALUES ($1, $2, $3, NULL, 'requested', $4)",
    )
    .bind(id)
    .bind(org_id)
    .bind(provider_id)
    .bind(format!("user:{actor}"))
    .execute(&mut *sys)
    .await?;
    let job_id: i64 = sqlx::query_scalar(
        "INSERT INTO ops_job (kind, payload, dedupe_key) VALUES ('instance.provision', $1, $2) RETURNING id",
    )
    .bind(json!({ "instance_id": id, "isolation": r.isolation, "size": r.size }))
    .bind(format!("instance.provision:{id}"))
    .fetch_one(&mut *sys)
    .await?;
    Ok(Resolved {
        requested: InstanceRequested {
            instance_id: id,
            state: "requested".to_owned(),
            job_id,
        },
        org_id,
        provider_id,
    })
}

/// `POST /v1/staff/instances/{id}/retry-step` 🔁: resumes the provisioning of an instance that is
/// still `requested` — a parked job (Ever One refused the caller, now fixed) is due again, a missing
/// or finished one is enqueued anew; a queued or running job is left as it is.
pub async fn retry_step(sys: &mut PgConnection, id: Uuid) -> Result<Resolved, InstanceError> {
    let row: Option<(String, Uuid, Uuid)> = sqlx::query_as(
        "/* tenancy: staff on the system pool — the instance by id */ \
         SELECT state::text, org_id, provider_id FROM agent_instances WHERE id = $1 FOR UPDATE",
    )
    .bind(id)
    .fetch_optional(&mut *sys)
    .await?;
    let Some((state, org_id, provider_id)) = row else {
        return Err(InstanceError::NotFound);
    };
    if state != "requested" {
        return Err(InstanceError::InvalidState(format!(
            "the instance is {state}: provisioning has nothing to retry"
        )));
    }
    let job: Option<(i64, bool, bool)> = sqlx::query_as(
        "SELECT id, parked_at IS NOT NULL, completed_at IS NOT NULL FROM ops_job \
         WHERE kind = 'instance.provision' AND payload->>'instance_id' = $1::text ORDER BY id DESC LIMIT 1 FOR UPDATE",
    )
    .bind(id)
    .fetch_optional(&mut *sys)
    .await?;
    let job_id = match job {
        Some((job, true, _)) => {
            sqlx::query(
                "UPDATE ops_job SET parked_at = NULL, claimed_at = NULL, run_at = now(), \
                   last_error = 'resumed by staff after: ' || coalesce(last_error, '') WHERE id = $1",
            )
            .bind(job)
            .execute(&mut *sys)
            .await?;
            job
        }
        Some((job, false, false)) => job,
        _ => {
            sqlx::query_scalar(
                "INSERT INTO ops_job (kind, payload, dedupe_key) VALUES ('instance.provision', $1, $2) RETURNING id",
            )
            .bind(json!({ "instance_id": id }))
            .bind(format!("instance.provision:{id}"))
            .fetch_one(&mut *sys)
            .await?
        }
    };
    Ok(Resolved {
        requested: InstanceRequested {
            instance_id: id,
            state: "requested".to_owned(),
            job_id,
        },
        org_id,
        provider_id,
    })
}

/// Ever One's machine as Ever Ops mirrors it (staff only: never on customer or provider DTOs).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct MachineMirror {
    /// Ever One's machine id (the only key Ever Ops uses in calls).
    pub platform_machine_id: String,
    /// `hetzner` | `proxmox` | `kubernetes` | `other_cloud` | `ever_node`.
    pub backend: String,
    /// The backend's reference (staff display only).
    pub backend_ref: String,
    /// Region / location.
    pub region: String,
    /// Size name.
    pub server_type: String,
    /// Image.
    pub image: String,
    /// `sandbox` | `vm`.
    pub isolation: String,
    /// Ever One's machine state.
    pub state: String,
    /// The last event or read that changed the mirror.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(with = "time::serde::rfc3339::option")]
    #[schema(value_type = Option<String>, format = DateTime)]
    pub last_event_at: Option<OffsetDateTime>,
}

/// The newest `instance.provision` job of an instance.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct ProvisioningJob {
    /// The job.
    pub id: i64,
    /// `queued` | `running` | `done` | `parked`.
    pub state: String,
    /// Attempts so far.
    pub attempts: i32,
    /// The last error (a retry or the reason it was parked).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
}

/// The staff DTO of an instance.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct StaffInstance {
    /// Id.
    pub id: Uuid,
    /// The engagement.
    pub engagement_id: Uuid,
    /// Its code.
    pub engagement_code: String,
    /// The customer org.
    pub org_id: Uuid,
    /// The provider's slug.
    pub provider: String,
    /// The agent.
    pub agent: AgentBrief,
    /// The release it runs.
    pub release_version: String,
    /// The runtime (`claude-code`, `codex`, …).
    pub runtime: String,
    /// Ordinal per org and agent.
    pub ordinal: i32,
    /// State (closed enum, see the customer DTO).
    pub state: String,
    /// Operated / automated (frozen).
    pub managed: bool,
    /// A trial instance.
    pub is_trial: bool,
    /// The team seat it fills.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub team_seat: Option<Uuid>,
    /// The instance certificate's serial (after enrolment).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cert_serial: Option<String>,
    /// The machine mirror (after `instance.provision`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub machine: Option<MachineMirror>,
    /// The provisioning job.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provisioning: Option<ProvisioningJob>,
    /// Since when it is in this state.
    #[serde(with = "time::serde::rfc3339")]
    #[schema(value_type = String, format = DateTime)]
    pub state_changed_at: OffsetDateTime,
    /// Created.
    #[serde(with = "time::serde::rfc3339")]
    #[schema(value_type = String, format = DateTime)]
    pub created_at: OffsetDateTime,
}

/// `?engagement&provider&state`.
#[derive(Debug, Default, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct StaffFilter {
    /// One engagement.
    pub engagement: Option<Uuid>,
    /// A provider's slug.
    pub provider: Option<String>,
    /// One state.
    pub state: Option<String>,
}

const STAFF_COLUMNS: &str = "/* tenancy: staff on the system pool — every provider's instances */ \
    i.id, i.engagement_id, e.code AS engagement_code, i.org_id, p.slug::text AS provider, a.slug::text AS agent_slug, \
    a.name AS agent_name, r.version::text AS release_version, i.runtime, i.ordinal, i.state::text AS state, i.managed, \
    i.is_trial, i.team_member_ref, i.cert_serial, i.state_changed_at, i.created_at, \
    m.platform_machine_id, m.backend::text AS m_backend, m.backend_ref AS m_backend_ref, m.region AS m_region, \
    m.server_type AS m_server_type, m.image AS m_image, m.isolation AS m_isolation, m.state AS m_state, \
    m.last_event_at AS m_last_event_at, \
    j.id AS job_id, j.attempts AS job_attempts, j.last_error AS job_error, \
    CASE WHEN j.completed_at IS NOT NULL THEN 'done' WHEN j.parked_at IS NOT NULL THEN 'parked' \
         WHEN j.claimed_at IS NOT NULL THEN 'running' WHEN j.id IS NOT NULL THEN 'queued' END AS job_state";

const STAFF_FROM: &str = "agent_instances i JOIN engagements e ON e.id = i.engagement_id \
    JOIN providers p ON p.id = i.provider_id JOIN agent_profiles a ON a.id = i.agent_profile_id \
    JOIN agent_releases r ON r.id = i.release_id LEFT JOIN machines m ON m.id = i.machine_id \
    LEFT JOIN LATERAL (SELECT * FROM ops_job WHERE kind = 'instance.provision' AND payload->>'instance_id' = i.id::text \
                       ORDER BY id DESC LIMIT 1) j ON true";

fn staff_from(r: &PgRow) -> Result<StaffInstance, sqlx::Error> {
    let managed: bool = r.try_get("managed")?;
    let machine = match r.try_get::<Option<String>, _>("platform_machine_id")? {
        Some(platform_machine_id) => Some(MachineMirror {
            platform_machine_id,
            backend: r.try_get("m_backend")?,
            backend_ref: r.try_get("m_backend_ref")?,
            region: r.try_get("m_region")?,
            server_type: r.try_get("m_server_type")?,
            image: r.try_get("m_image")?,
            isolation: r.try_get("m_isolation")?,
            state: r.try_get("m_state")?,
            last_event_at: r.try_get("m_last_event_at")?,
        }),
        None => None,
    };
    let provisioning = match r.try_get::<Option<i64>, _>("job_id")? {
        Some(id) => Some(ProvisioningJob {
            id,
            state: r
                .try_get::<Option<String>, _>("job_state")?
                .unwrap_or_default(),
            attempts: r.try_get("job_attempts")?,
            last_error: r.try_get("job_error")?,
        }),
        None => None,
    };
    Ok(StaffInstance {
        id: r.try_get("id")?,
        engagement_id: r.try_get("engagement_id")?,
        engagement_code: r.try_get("engagement_code")?,
        org_id: r.try_get("org_id")?,
        provider: r.try_get("provider")?,
        agent: AgentBrief {
            slug: r.try_get("agent_slug")?,
            name: r.try_get("agent_name")?,
            badge: if managed { "operated" } else { "automated" }.to_owned(),
        },
        release_version: r.try_get("release_version")?,
        runtime: r.try_get("runtime")?,
        ordinal: r.try_get("ordinal")?,
        state: r.try_get("state")?,
        managed,
        is_trial: r.try_get("is_trial")?,
        team_seat: r.try_get("team_member_ref")?,
        cert_serial: r.try_get("cert_serial")?,
        machine,
        provisioning,
        state_changed_at: r.try_get("state_changed_at")?,
        created_at: r.try_get("created_at")?,
    })
}

/// Every provider's instances (filters optional).
pub async fn list(
    sys: &mut PgConnection,
    f: &StaffFilter,
) -> Result<Vec<StaffInstance>, sqlx::Error> {
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {STAFF_COLUMNS} FROM {STAFF_FROM} \
         WHERE ($1::uuid IS NULL OR i.engagement_id = $1) AND ($2::text IS NULL OR p.slug = $2) \
           AND ($3::text IS NULL OR i.state::text = $3) ORDER BY i.created_at DESC, i.id LIMIT 500"
    )))
    .bind(f.engagement)
    .bind(&f.provider)
    .bind(&f.state)
    .fetch_all(sys)
    .await?;
    rows.iter().map(staff_from).collect()
}

/// One instance (staff DTO).
pub async fn get(sys: &mut PgConnection, id: Uuid) -> Result<Option<StaffInstance>, sqlx::Error> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {STAFF_COLUMNS} FROM {STAFF_FROM} WHERE i.id = $1"
    )))
    .bind(id)
    .fetch_optional(sys)
    .await?;
    row.as_ref().map(staff_from).transpose()
}
