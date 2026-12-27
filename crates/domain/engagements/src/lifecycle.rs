// SPDX-License-Identifier: Apache-2.0
//! An engagement's lifecycle after its start (api-spec §6.3 suspend / resume / end, §5A.4 end-request,
//! §5.2 instance pause / resume / rename): staff suspend the running instances of an engagement (the
//! per-customer kill switch) and resume exactly those, end it (every instance with a machine to
//! `archiving`, the retention clock starts, the offboarding job — export → verify → destroy — is queued for
//! the retention job); the provider asks staff to end; the customer pauses, resumes and renames an instance.
//!
//! Every change records the instance state transition (instance-agent spec §8: a reason only for moves into
//! `paused` / `suspended`), queues the runtime's `instance.command` on `instance:<id>:link` and — for the
//! kill switch — the Ever One stop / start job (`instance.stop`, `instance.start`; their handlers are
//! the worker's), so a suspended machine is powered off, not only asked to pause. Instances not running yet
//! (`requested`, `provisioning`, `enrolling`) are not suspended: their provisioning job waits while the
//! engagement is paused.

use ever_one_instance_proto::link::InstanceCommand;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{PgConnection, Row};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::{EngagementError, invalid};

/// `{reason}` of a staff suspend / resume / end.
#[derive(Debug, Clone, Deserialize, Serialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct StaffReason {
    /// Why (audited, shown to both parties).
    pub reason: String,
}

/// `{reason?}` of a customer pause / resume.
#[derive(Debug, Clone, Default, Deserialize, Serialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ClientReason {
    /// Why (optional).
    #[serde(default)]
    pub reason: Option<String>,
}

/// What a lifecycle command did.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct LifecycleAnswer {
    /// The engagement.
    pub engagement_id: Uuid,
    /// Its state after the command.
    pub state: String,
    /// The instances whose state changed.
    pub instances: Vec<InstanceState>,
}

/// An instance and its state after a command.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct InstanceState {
    /// The instance.
    pub instance_id: Uuid,
    /// Its state.
    pub state: String,
}

/// Instance states the kill switch holds: running ones. A paused instance stays paused (the customer's or
/// the operator's pause); one not running yet is held by its provisioning job.
const RUNNING: &str = "('ready','working','waiting')";

/// Queues the runtime's `instance.command`.
pub async fn command(
    conn: &mut PgConnection,
    instance: Uuid,
    name: &str,
    issued_by: &str,
    args: Value,
) -> Result<(), sqlx::Error> {
    let cmd = InstanceCommand {
        command: name.to_owned(),
        args,
        issued_by: issued_by.to_owned(),
        nonce: Uuid::now_v7().to_string(),
    };
    ever_ops_db::events::emit(
        conn,
        &format!("instance:{instance}:link"),
        "instance.command",
        &json!({ "frame": cmd }),
    )
    .await?;
    Ok(())
}

/// Queues an Ever One lifecycle job for an instance (`instance.stop`, `instance.start`); one live job per
/// instance and kind.
async fn platform_job(
    conn: &mut PgConnection,
    kind: &str,
    instance: Uuid,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "/* tenancy: worker queue, no tenant rows */ INSERT INTO ops_job (kind, payload, dedupe_key) \
         VALUES ($1, $2, $3) ON CONFLICT DO NOTHING",
    )
    .bind(kind)
    .bind(json!({ "instance_id": instance }))
    .bind(format!("{kind}:{instance}"))
    .execute(conn)
    .await?;
    Ok(())
}

async fn transition(
    conn: &mut PgConnection,
    instance: Uuid,
    from: &str,
    to: &str,
    reason: Option<&str>,
    actor: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE agent_instances SET state = $2::instance_state, state_reason = $3::meter_reason WHERE id = $1 \
           /* tenancy: the instance's engagement was locked by the caller (staff: system pool) */",
    )
    .bind(instance)
    .bind(to)
    .bind(reason)
    .execute(&mut *conn)
    .await?;
    sqlx::query(
        "/* tenancy: org and provider are copied from the instance by trigger; the instance was locked in the \
           caller's scope */ \
         INSERT INTO instance_state_transitions (instance_id, from_state, to_state, reason, actor) \
         VALUES ($1, $2::instance_state, $3::instance_state, $4::meter_reason, $5)",
    )
    .bind(instance)
    .bind(from)
    .bind(to)
    .bind(reason)
    .bind(actor)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

fn check_reason(reason: &str) -> Result<(), EngagementError> {
    let r = reason.trim();
    if r.is_empty() || r.chars().count() > 1000 {
        return Err(invalid(
            "reason",
            "out_of_range",
            "a reason of 1–1 000 characters",
        ));
    }
    Ok(())
}

/// The engagement a staff command works on, locked: `(org, provider, state, plan)`.
async fn lock_engagement(
    sys: &mut PgConnection,
    id: Uuid,
) -> Result<(Uuid, Uuid, String, Value), EngagementError> {
    let row = sqlx::query(
        "/* tenancy: staff on the system pool */ SELECT org_id, provider_id, state::text AS state, plan \
         FROM engagements WHERE id = $1 FOR UPDATE",
    )
    .bind(id)
    .fetch_optional(&mut *sys)
    .await?
    .ok_or(EngagementError::NotFound)?;
    Ok((
        row.try_get("org_id")?,
        row.try_get("provider_id")?,
        row.try_get("state")?,
        row.try_get("plan")?,
    ))
}

/// Staff suspend an engagement (`platform.engagements.suspend` or `platform.kill_switch`; the per-customer
/// kill switch): every running instance → `suspended` (`staff_suspend`) with a `pause` command and an
/// `instance.stop` job; the engagement → `paused`, remembering the state it left. Runs on the system pool.
pub async fn suspend(
    sys: &mut PgConnection,
    id: Uuid,
    actor: &str,
    reason: &str,
) -> Result<(LifecycleAnswer, Uuid, Uuid), EngagementError> {
    check_reason(reason)?;
    let (org, provider, state, _) = lock_engagement(sys, id).await?;
    if !matches!(state.as_str(), "trial" | "active") {
        return Err(EngagementError::InvalidState(format!(
            "only a running engagement is suspended (it is {state})"
        )));
    }
    sqlx::query(
        "/* tenancy: staff on the system pool */ UPDATE engagements SET state = 'paused', \
           plan = plan || jsonb_build_object('suspended_from', $2::text, 'suspended_by', 'staff', 'suspend_reason', $3::text) \
         WHERE id = $1",
    )
    .bind(id)
    .bind(&state)
    .bind(reason)
    .execute(&mut *sys)
    .await?;
    let live: Vec<(Uuid, String)> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "/* tenancy: staff on the system pool */ SELECT id, state::text FROM agent_instances \
         WHERE engagement_id = $1 AND state IN {RUNNING} ORDER BY id FOR UPDATE"
    )))
    .bind(id)
    .fetch_all(&mut *sys)
    .await?;
    let mut changed = Vec::with_capacity(live.len());
    for (i, from) in live {
        transition(sys, i, &from, "suspended", Some("staff_suspend"), actor).await?;
        command(sys, i, "pause", actor, json!({ "reason": "staff_suspend" })).await?;
        platform_job(sys, "instance.stop", i).await?;
        changed.push(InstanceState {
            instance_id: i,
            state: "suspended".to_owned(),
        });
    }
    Ok((
        LifecycleAnswer {
            engagement_id: id,
            state: "paused".to_owned(),
            instances: changed,
        },
        org,
        provider,
    ))
}

/// Staff resume an engagement staff suspended: back to the state it left; exactly the instances the kill
/// switch held (`suspended` / `staff_suspend`) → `ready` with a `resume` command and an `instance.start`
/// job. Paused instances stay paused. A team's concurrency is re-checked at commit (database guard).
pub async fn resume(
    sys: &mut PgConnection,
    id: Uuid,
    actor: &str,
    reason: &str,
) -> Result<(LifecycleAnswer, Uuid, Uuid), EngagementError> {
    check_reason(reason)?;
    let (org, provider, state, plan) = lock_engagement(sys, id).await?;
    if state != "paused" || plan["suspended_by"] != "staff" {
        return Err(EngagementError::InvalidState(
            "only an engagement suspended by staff is resumed here".to_owned(),
        ));
    }
    let back = plan["suspended_from"]
        .as_str()
        .filter(|s| *s == "trial" || *s == "active")
        .unwrap_or("active")
        .to_owned();
    sqlx::query(
        "/* tenancy: staff on the system pool */ UPDATE engagements SET state = $2::engagement_state, \
           plan = plan - 'suspended_from' - 'suspended_by' - 'suspend_reason' WHERE id = $1",
    )
    .bind(id)
    .bind(&back)
    .execute(&mut *sys)
    .await?;
    let held: Vec<Uuid> = sqlx::query_scalar(
        "/* tenancy: staff on the system pool */ SELECT id FROM agent_instances \
         WHERE engagement_id = $1 AND state = 'suspended' AND state_reason = 'staff_suspend' ORDER BY id FOR UPDATE",
    )
    .bind(id)
    .fetch_all(&mut *sys)
    .await?;
    let mut changed = Vec::with_capacity(held.len());
    for i in held {
        transition(sys, i, "suspended", "ready", None, actor).await?;
        command(sys, i, "resume", actor, json!({ "reason": "staff_resume" })).await?;
        platform_job(sys, "instance.start", i).await?;
        changed.push(InstanceState {
            instance_id: i,
            state: "ready".to_owned(),
        });
    }
    Ok((
        LifecycleAnswer {
            engagement_id: id,
            state: back,
            instances: changed,
        },
        org,
        provider,
    ))
}

/// Staff end an engagement (a factor presented in the last 5 minutes): the engagement → `ended`
/// (`retention_until` = now + its retention days, database trigger), every instance not yet archived or
/// destroyed → `archiving` (a `failed` one too: it may still hold a workspace) with a `drain` command, and
/// the job `engagement.offboard` (export → verify → destroy) queued once. Nothing is deleted.
pub async fn end(
    sys: &mut PgConnection,
    id: Uuid,
    actor: &str,
    reason: &str,
) -> Result<(LifecycleAnswer, Uuid, Uuid), EngagementError> {
    check_reason(reason)?;
    let (org, provider, state, _) = lock_engagement(sys, id).await?;
    if state == "ended" {
        return Err(EngagementError::InvalidState(
            "the engagement has ended".to_owned(),
        ));
    }
    // ended_at is never before started_at (the database checks ended_at ≥ started_at).
    sqlx::query(
        "/* tenancy: staff on the system pool */ UPDATE engagements SET state = 'ended', \
           ended_at = greatest(now(), coalesce(started_at, now())), \
           plan = plan || jsonb_build_object('end_reason', $2::text) WHERE id = $1",
    )
    .bind(id)
    .bind(reason)
    .execute(&mut *sys)
    .await?;
    let live: Vec<(Uuid, String)> = sqlx::query_as(
        "/* tenancy: staff on the system pool */ SELECT id, state::text FROM agent_instances \
         WHERE engagement_id = $1 AND state NOT IN ('archiving','destroyed') ORDER BY id FOR UPDATE",
    )
    .bind(id)
    .fetch_all(&mut *sys)
    .await?;
    let mut changed = Vec::with_capacity(live.len());
    for (i, from) in live {
        transition(sys, i, &from, "archiving", None, actor).await?;
        command(
            sys,
            i,
            "drain",
            actor,
            json!({ "reason": "engagement_ended" }),
        )
        .await?;
        changed.push(InstanceState {
            instance_id: i,
            state: "archiving".to_owned(),
        });
    }
    sqlx::query(
        "/* tenancy: staff on the system pool */ INSERT INTO ops_job (kind, payload, dedupe_key) \
         VALUES ('engagement.offboard', $1, $2) ON CONFLICT DO NOTHING",
    )
    .bind(json!({ "engagement_id": id }))
    .bind(format!("engagement.offboard:{id}"))
    .execute(&mut *sys)
    .await?;
    Ok((
        LifecycleAnswer {
            engagement_id: id,
            state: "ended".to_owned(),
            instances: changed,
        },
        org,
        provider,
    ))
}

/// `{message}` of the provider's end request.
#[derive(Debug, Clone, Deserialize, Serialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct EndRequest {
    /// Why the provider asks to end (staff and the customer read it).
    pub message: String,
}

/// The provider asks Ever Ops staff to end an engagement (archiving starts only on staff `end`): the request
/// is recorded on the engagement (`plan.end_request`, the staff desk lists it). Returns the org.
pub async fn request_end(
    conn: &mut PgConnection,
    provider: Uuid,
    id: Uuid,
    user: Uuid,
    req: &EndRequest,
) -> Result<Uuid, EngagementError> {
    let msg = req.message.trim();
    if msg.is_empty() || msg.chars().count() > 2000 {
        return Err(invalid(
            "message",
            "out_of_range",
            "a message of 1–2 000 characters",
        ));
    }
    let row: Option<(Uuid, String)> = sqlx::query_as(
        "SELECT org_id, state::text FROM engagements \
         WHERE id = $2 AND provider_id = $1 AND provider_id = ANY (app_provider_ids()) FOR UPDATE",
    )
    .bind(provider)
    .bind(id)
    .fetch_optional(&mut *conn)
    .await?;
    let (org, state) = row.ok_or(EngagementError::NotFound)?;
    if state == "ended" {
        return Err(EngagementError::InvalidState(
            "the engagement has ended".to_owned(),
        ));
    }
    sqlx::query(
        "UPDATE engagements SET plan = plan || jsonb_build_object('end_request', \
           jsonb_build_object('by', $3::text, 'at', now(), 'message', $4::text)) \
         WHERE id = $2 AND provider_id = $1",
    )
    .bind(provider)
    .bind(id)
    .bind(user.to_string())
    .bind(msg)
    .execute(&mut *conn)
    .await?;
    Ok(org)
}

/// The customer's instance with its engagement and provider, both locked: `(engagement state, instance
/// state, reason, provider status)`.
async fn lock_instance(
    conn: &mut PgConnection,
    org: Uuid,
    instance: Uuid,
) -> Result<(String, String, Option<String>, String), EngagementError> {
    let row = sqlx::query(
        "SELECT e.state::text AS e_state, i.state::text AS i_state, i.state_reason::text AS reason, \
           (SELECT p.status::text FROM providers p WHERE p.id = i.provider_id) AS provider_status \
         FROM agent_instances i JOIN engagements e ON e.id = i.engagement_id \
         WHERE i.id = $2 AND i.org_id = $1 AND i.org_id = ANY (app_org_ids()) FOR UPDATE OF i, e",
    )
    .bind(org)
    .bind(instance)
    .fetch_optional(&mut *conn)
    .await?
    .ok_or(EngagementError::NotFound)?;
    Ok((
        row.try_get("e_state")?,
        row.try_get("i_state")?,
        row.try_get("reason")?,
        row.try_get::<Option<String>, _>("provider_status")?
            .unwrap_or_default(),
    ))
}

/// Why a customer resume is refused (`409 <code>`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResumeRefusal {
    /// Staff hold the engagement or its provider is suspended (`paused_by_staff`).
    PausedByStaff,
    /// Its pool is disputed (`payment_overdue`).
    PaymentOverdue,
    /// No minutes left (`no_hours`).
    NoHours,
    /// A cap was reached (`cap_reached`).
    CapReached,
}

/// The customer pauses an instance (owner, member / `instances:control`): `paused` (`client_pause`) with a
/// `pause` command. Only a running instance pauses (`409 invalid_state`).
pub async fn pause_instance(
    conn: &mut PgConnection,
    org: Uuid,
    instance: Uuid,
    actor: &str,
) -> Result<InstanceState, EngagementError> {
    let (_, state, _, _) = lock_instance(conn, org, instance).await?;
    if !matches!(state.as_str(), "ready" | "working" | "waiting") {
        return Err(EngagementError::InvalidState(format!(
            "only a running instance pauses (it is {state})"
        )));
    }
    transition(
        conn,
        instance,
        &state,
        "paused",
        Some("client_pause"),
        actor,
    )
    .await?;
    command(
        conn,
        instance,
        "pause",
        actor,
        json!({ "reason": "client_pause" }),
    )
    .await?;
    Ok(InstanceState {
        instance_id: instance,
        state: "paused".to_owned(),
    })
}

/// The customer resumes an instance it paused: `ready` with a `resume` command. Refused while staff hold the
/// engagement or its provider is suspended (`paused_by_staff`), while the instance is held for a disputed
/// pool (`payment_overdue`), an exhausted balance (`no_hours`) or a cap (`cap_reached`) — the meter and the
/// worker set those reasons —, and for any other instance (`invalid_state`).
pub async fn resume_instance(
    conn: &mut PgConnection,
    org: Uuid,
    instance: Uuid,
    actor: &str,
) -> Result<Result<InstanceState, ResumeRefusal>, EngagementError> {
    let (e_state, state, reason, provider_status) = lock_instance(conn, org, instance).await?;
    let held = match reason.as_deref() {
        Some("payment_overdue") => Some(ResumeRefusal::PaymentOverdue),
        Some("balance_exhausted") => Some(ResumeRefusal::NoHours),
        Some("cap_daily" | "cap_weekly") => Some(ResumeRefusal::CapReached),
        _ => None,
    };
    if matches!(state.as_str(), "paused" | "suspended")
        && let Some(r) = held
    {
        return Ok(Err(r));
    }
    // A provider row the customer cannot read is not active (suspended, offboarded): staff hold it.
    if state == "suspended" || e_state == "paused" || provider_status != "active" {
        return Ok(Err(ResumeRefusal::PausedByStaff));
    }
    if state != "paused" || reason.as_deref() != Some("client_pause") {
        return Err(EngagementError::InvalidState(format!(
            "only an instance the customer paused resumes here (it is {state})"
        )));
    }
    transition(conn, instance, "paused", "ready", None, actor).await?;
    command(
        conn,
        instance,
        "resume",
        actor,
        json!({ "reason": "client_resume" }),
    )
    .await?;
    Ok(Ok(InstanceState {
        instance_id: instance,
        state: "ready".to_owned(),
    }))
}

/// `PATCH /instances/{id}` — `{display_name}`: a name, or `null` to clear it (the field is required).
#[derive(Debug, Clone, Deserialize, Serialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct Rename {
    /// The customer's name for the instance (1–60 characters), or `null` to clear it.
    #[schema(value_type = Option<String>)]
    pub display_name: Value,
}

/// The customer renames an instance (unique per org among live instances — a database index too:
/// `409 name_taken`).
pub async fn rename_instance(
    conn: &mut PgConnection,
    org: Uuid,
    instance: Uuid,
    r: &Rename,
) -> Result<Option<String>, EngagementError> {
    let name = match &r.display_name {
        Value::Null => None,
        Value::String(s) => Some(s.trim()),
        _ => {
            return Err(invalid(
                "display_name",
                "invalid",
                "a name, or null to clear it",
            ));
        }
    };
    if name.is_some_and(|n| n.is_empty() || n.chars().count() > 60) {
        return Err(invalid(
            "display_name",
            "out_of_range",
            "a name of 1–60 characters",
        ));
    }
    lock_instance(conn, org, instance).await?;
    if let Some(n) = name {
        let taken: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM agent_instances WHERE org_id = $1 AND id <> $2 \
               AND lower(display_name) = lower($3) AND state NOT IN ('destroyed','failed'))",
        )
        .bind(org)
        .bind(instance)
        .bind(n)
        .fetch_one(&mut *conn)
        .await?;
        if taken {
            return Err(EngagementError::NameTaken);
        }
    }
    sqlx::query("UPDATE agent_instances SET display_name = $3 WHERE id = $2 AND org_id = $1")
        .bind(org)
        .bind(instance)
        .bind(name)
        .execute(&mut *conn)
        .await
        .map_err(|e| match &e {
            sqlx::Error::Database(db)
                if db.constraint() == Some("agent_instances_display_name_key") =>
            {
                EngagementError::NameTaken
            }
            _ => EngagementError::from(e),
        })?;
    Ok(name.map(ToOwned::to_owned))
}
