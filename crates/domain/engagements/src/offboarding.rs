// SPDX-License-Identifier: Apache-2.0
//! Offboarding an ended engagement (runbooks/engagement-lifecycle.md §5; provider-front-handoff-spec §3.3;
//! `docs/specs/offboarding-spec.md`): the worker job `engagement.offboard`, queued when staff end an engagement.
//!
//! The job writes the engagement's **offboarding record** — one row per step of the runbook — and moves every
//! step the system can vouch for. The provider's operator marks the steps only a person can do; Ever Ops staff
//! confirm the retention wipe as the second person. The record is what the client and the operator read.
//!
//! | Step | Moved by | Done when |
//! |---|---|---|
//! | `notice` | operator | the stop date is confirmed in writing |
//! | `handover` | operator | open work is finished or handed over |
//! | `final_hours` | system | the hours are final (the pools' totals are recorded on the step) |
//! | `export` | operator | the client's export is delivered, or `skipped` when none was asked |
//! | `access_revoked` | system | the engagement's routes into the client's tools are switched off |
//! | `machine_archived` | system | every instance is `destroyed` (Ever One reports it, after a verified export); `skipped` when no machine was ever provisioned |
//! | `retention_wipe` | staff | the retention period is over and a staff member confirmed the wipe; `skipped` when nothing was kept |
//! | `closed` | system | every other step is done or skipped: the confirmation e-mail to the client's owners is queued (job `engagement.offboard_mail`, one per owner) and the engagement is archived |
//!
//! Rules: **nothing here deletes anything** (the machine and its export are Ever One's, destroyed only after a
//! verified export and wiped only at the end of retention); **no step is marked by a guess** — a system step is
//! done only on a fact in the database; **every pass is idempotent** — a step that is done stays done (the
//! database refuses a second mark), the e-mails are queued once, in the transaction that closes the record, and
//! the job, the periodic pass and an operator's mark can run in any order. **No pass waits on the network**: the
//! e-mail is its own job, sent outside any transaction.

use ever_ops_domain_instances::Side;
use ever_ops_notifier_api::{Mail, MailSender};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::{PgConnection, PgPool, Row};
use time::OffsetDateTime;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::EngagementError;

/// The worker job that starts (and first advances) an engagement's offboarding.
pub const JOB_OFFBOARD: &str = "engagement.offboard";

/// The worker job that sends one owner the closing e-mail (payload `{engagement_id, user_id}`).
pub const JOB_CLOSING_MAIL: &str = "engagement.offboard_mail";

/// The steps in order, each with who moves it.
pub const STEPS: [(&str, &str); 8] = [
    ("notice", "operator"),
    ("handover", "operator"),
    ("final_hours", "system"),
    ("export", "operator"),
    ("access_revoked", "system"),
    ("machine_archived", "system"),
    ("retention_wipe", "staff"),
    ("closed", "system"),
];

const SYSTEM: &str = "job:engagement.offboard";

/// One step of an engagement's offboarding.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct OffboardingStep {
    /// `notice` | `handover` | `final_hours` | `export` | `access_revoked` | `machine_archived` |
    /// `retention_wipe` | `closed`.
    pub step: String,
    /// `pending` | `done` | `skipped`.
    pub state: String,
    /// Who moves it: `system` | `operator` | `staff`.
    pub marked_by: String,
    /// What was done (or why it was skipped).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// When.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(with = "time::serde::rfc3339::option")]
    #[schema(value_type = Option<String>, format = DateTime)]
    pub done_at: Option<OffsetDateTime>,
}

/// An engagement's offboarding record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct Offboarding {
    /// The engagement.
    pub engagement_id: Uuid,
    /// `not_started` (the engagement has not ended, or its record is not written yet) | `in_progress` | `closed`.
    pub state: String,
    /// Until when the workspace export is kept (the engagement's retention).
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(with = "time::serde::rfc3339::option")]
    #[schema(value_type = Option<String>, format = DateTime)]
    pub retention_until: Option<OffsetDateTime>,
    /// The steps, in order.
    pub steps: Vec<OffboardingStep>,
}

/// `{state, detail?}` — an operator's or a staff member's mark on a step.
#[derive(Debug, Clone, Deserialize, Serialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct StepMark {
    /// `done`, or `skipped` (the client's export only: none was asked for).
    pub state: String,
    /// What was done, for the client and the audit (≤ 600 characters).
    #[serde(default)]
    pub detail: Option<String>,
}

/// Who marks a step by hand.
#[derive(Debug, Clone, Copy)]
pub enum Marker {
    /// A member of the engagement's provider.
    Operator {
        /// The provider.
        provider: Uuid,
        /// The person.
        user: Uuid,
    },
    /// Ever Ops staff.
    Staff {
        /// The person.
        user: Uuid,
    },
}

fn steps_from(rows: &[sqlx::postgres::PgRow]) -> Result<Vec<OffboardingStep>, sqlx::Error> {
    rows.iter()
        .map(|r| {
            Ok(OffboardingStep {
                step: r.try_get("step")?,
                state: r.try_get("state")?,
                marked_by: r.try_get("marked_by")?,
                detail: r.try_get("detail")?,
                done_at: r.try_get("done_at")?,
            })
        })
        .collect()
}

fn overall(steps: &[OffboardingStep]) -> &'static str {
    if steps.is_empty() {
        "not_started"
    } else if steps
        .iter()
        .any(|s| s.step == "closed" && s.state != "pending")
    {
        "closed"
    } else {
        "in_progress"
    }
}

/// The offboarding record one side of the engagement reads (the caller's tenant transaction; row-level security
/// decides too). An engagement that has not ended answers `not_started` with no steps.
///
/// # Errors
/// [`EngagementError::NotFound`] for an engagement outside the caller's scope.
pub async fn read(
    conn: &mut PgConnection,
    side: Side,
    id: Uuid,
) -> Result<Offboarding, EngagementError> {
    let (scope, key) = side.filter("e");
    let retention: Option<Option<OffsetDateTime>> =
        sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
            "/* tenancy: {{scope}} is the side's tenant filter */ \
             SELECT e.retention_until FROM engagements e WHERE {scope} AND e.id = $2"
        )))
        .bind(key)
        .bind(id)
        .fetch_optional(&mut *conn)
        .await?;
    let Some(retention_until) = retention else {
        return Err(EngagementError::NotFound);
    };
    let (scope, key) = side.filter("s");
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "/* tenancy: {{scope}} is the side's tenant filter */ \
         SELECT s.step, s.state, s.marked_by, s.detail, s.done_at FROM engagement_offboarding_steps s \
         WHERE {scope} AND s.engagement_id = $2 ORDER BY s.position_order"
    )))
    .bind(key)
    .bind(id)
    .fetch_all(&mut *conn)
    .await?;
    let steps = steps_from(&rows)?;
    Ok(Offboarding {
        engagement_id: id,
        state: overall(&steps).to_owned(),
        retention_until,
        steps,
    })
}

async fn read_sys(conn: &mut PgConnection, id: Uuid) -> Result<Offboarding, sqlx::Error> {
    let retention_until: Option<OffsetDateTime> = sqlx::query_scalar(
        "/* tenancy: one engagement by id (worker / staff, system pool) */ \
         SELECT retention_until FROM engagements WHERE id = $1",
    )
    .bind(id)
    .fetch_optional(&mut *conn)
    .await?
    .flatten();
    let rows = sqlx::query(
        "/* tenancy: one engagement's steps by id (worker / staff, system pool) */ \
         SELECT step, state, marked_by, detail, done_at FROM engagement_offboarding_steps \
         WHERE engagement_id = $1 ORDER BY position_order",
    )
    .bind(id)
    .fetch_all(&mut *conn)
    .await?;
    let steps = steps_from(&rows)?;
    Ok(Offboarding {
        engagement_id: id,
        state: overall(&steps).to_owned(),
        retention_until,
        steps,
    })
}

/// The engagement as the pass needs it, locked.
struct Ended {
    org: Uuid,
    provider: Uuid,
    code: String,
    channel: String,
    retention_until: Option<OffsetDateTime>,
    retention_days: i32,
    /// A legal hold stops the retention wipe until it is released.
    legal_hold: bool,
}

async fn lock_ended(conn: &mut PgConnection, id: Uuid) -> Result<Option<Ended>, sqlx::Error> {
    let row = sqlx::query(
        "/* tenancy: one engagement by id (worker / staff, system pool) */ \
         SELECT e.org_id, e.provider_id, e.code, e.channel::text AS channel, e.state::text AS state, e.ended_at, \
                e.retention_until, e.retention_days, e.legal_hold \
         FROM engagements e WHERE e.id = $1 FOR UPDATE",
    )
    .bind(id)
    .fetch_optional(conn)
    .await?;
    let Some(r) = row else {
        return Ok(None);
    };
    let ended_at: Option<OffsetDateTime> = r.try_get("ended_at")?;
    if r.try_get::<String, _>("state")? != "ended" || ended_at.is_none() {
        return Ok(None);
    }
    Ok(Some(Ended {
        org: r.try_get("org_id")?,
        provider: r.try_get("provider_id")?,
        code: r.try_get("code")?,
        channel: r.try_get("channel")?,
        retention_until: r.try_get("retention_until")?,
        retention_days: r.try_get("retention_days")?,
        legal_hold: r.try_get("legal_hold")?,
    }))
}

/// Marks a pending step and tells both sides. A step that is not pending is left alone (`false`).
async fn settle(
    conn: &mut PgConnection,
    e: &Ended,
    id: Uuid,
    step: &str,
    state: &str,
    actor: &str,
    detail: &str,
) -> Result<bool, sqlx::Error> {
    let done_at: Option<OffsetDateTime> = sqlx::query_scalar(
        "UPDATE engagement_offboarding_steps SET state = $3, actor = $4, detail = left($5, 600), done_at = now() \
         WHERE engagement_id = $1 AND step = $2 AND org_id = $6 AND state = 'pending' RETURNING done_at",
    )
    .bind(id)
    .bind(step)
    .bind(state)
    .bind(actor)
    .bind(detail)
    .bind(e.org)
    .fetch_optional(&mut *conn)
    .await?;
    let Some(done_at) = done_at else {
        return Ok(false);
    };
    let data = json!({ "engagement_id": id, "step": step, "state": state,
        "done_at": done_at.format(&time::format_description::well_known::Rfc3339).unwrap_or_default() });
    for topic in [format!("org:{}", e.org), format!("provider:{}", e.provider)] {
        ever_ops_db::events::emit(conn, &topic, "engagement.offboarding_step", &data).await?;
    }
    Ok(true)
}

fn hours(minutes: i64) -> String {
    format!("{} h {:02} min", minutes / 60, minutes % 60)
}

/// The provider's queue item for an engagement's offboarding: raised while something waits for a person,
/// cleared when nothing does.
async fn queue_item(
    conn: &mut PgConnection,
    e: &Ended,
    id: Uuid,
    kind: &str,
    waiting: Option<(&str, String)>,
) -> Result<(), sqlx::Error> {
    let dedupe = format!("{kind}:{id}");
    match waiting {
        Some((title, detail)) => {
            sqlx::query(
                "INSERT INTO needs_a_look_items (provider_id, kind, dedupe_key, engagement_id, org_id, priority, \
                   severity, title, detail, payload) \
                 VALUES ($1, $2, $3, $4, $5, 'P2', 'warn', left($6, 120), left($7, 600), '{}'::jsonb) \
                 ON CONFLICT (provider_id, dedupe_key) \
                   WHERE state IN ('open','in_progress','pending_cosign','waiting_client','snoozed') \
                 DO UPDATE SET last_seen_at = now(), detail = EXCLUDED.detail",
            )
            .bind(e.provider)
            .bind(kind)
            .bind(&dedupe)
            .bind(id)
            .bind(e.org)
            .bind(format!("{}: {title}", e.code))
            .bind(detail)
            .execute(conn)
            .await?;
        }
        None => {
            sqlx::query(
                "UPDATE needs_a_look_items SET state = 'resolved', resolution = 'auto_cleared', resolved_at = now() \
                 WHERE provider_id = $1 AND dedupe_key = $2 \
                   AND state IN ('open','in_progress','pending_cosign','waiting_client','snoozed')",
            )
            .bind(e.provider)
            .bind(&dedupe)
            .execute(conn)
            .await?;
        }
    }
    Ok(())
}

/// The closing e-mail to the client's owners (runbook §5, the confirmation template): what ended, the hours,
/// what happened to the machines and the data — each line from the record, never a price.
#[must_use]
#[allow(
    clippy::too_many_arguments,
    reason = "the facts of one e-mail, each named"
)]
pub fn closing_mail(
    to: &str,
    brand: &str,
    provider: &str,
    subject: &str,
    code: &str,
    ended_at: OffsetDateTime,
    retention_days: i32,
    steps: &[OffboardingStep],
) -> Mail {
    let day = |at: OffsetDateTime| {
        let d = at.to_offset(time::UtcOffset::UTC);
        format!("{:04}-{:02}-{:02}", d.year(), u8::from(d.month()), d.day())
    };
    let line = |step: &str, label: &str| {
        steps.iter().find(|s| s.step == step).map(|s| {
            let what = s.detail.clone().unwrap_or_else(|| s.state.clone());
            match s.done_at {
                Some(at) => format!("- {label}: {what} ({})\n", day(at)),
                None => format!("- {label}: {what}\n"),
            }
        })
    };
    let mut summary = String::new();
    for (step, label) in [
        ("final_hours", "Hours"),
        ("export", "Your export"),
        ("access_revoked", "Access"),
        ("machine_archived", "Agent machines"),
        ("retention_wipe", "Kept data"),
    ] {
        if let Some(l) = line(step, label) {
            summary.push_str(&l);
        }
    }
    let text = format!(
        "This confirms the end of {subject} ({code}) with {provider} on {}.\n\n{summary}\n\
         You chose to keep the workspace export for {retention_days} days after the end. Your other engagements, \
         if any, are not affected.\n\nThank you,\n{provider}\n\nSent by {brand}.\n",
        day(ended_at)
    );
    Mail {
        to: to.to_owned(),
        subject: format!("Your {provider} engagement is closed: {subject}"),
        text,
        html: None,
    }
}

/// One pass over an ended engagement's offboarding: writes the record if it is missing, moves every step the
/// system can vouch for, keeps the provider's queue item current, and closes (the owners' e-mails queued, the
/// archive) once every other step is done or skipped. Idempotent; one transaction; nothing here waits on the
/// network.
///
/// Returns `not_ended` (nothing to do), `waiting` or `closed`.
///
/// # Errors
/// Database failures.
#[allow(
    clippy::too_many_lines,
    reason = "the eight steps of the runbook, in order, in one transaction"
)]
pub async fn advance(sys: &PgPool, brand: &str, id: Uuid) -> Result<&'static str, sqlx::Error> {
    let mut tx = sys.begin().await?;
    let Some(e) = lock_ended(&mut tx, id).await? else {
        return Ok("not_ended");
    };
    for (i, (step, by)) in STEPS.iter().enumerate() {
        sqlx::query(
            "INSERT INTO engagement_offboarding_steps (engagement_id, org_id, provider_id, step, position_order, marked_by) \
             VALUES ($1, $2, $3, $4, $5, $6) ON CONFLICT (engagement_id, step) DO NOTHING",
        )
        .bind(id)
        .bind(e.org)
        .bind(e.provider)
        .bind(step)
        .bind(i32::try_from(i + 1).unwrap_or(8))
        .bind(by)
        .execute(&mut *tx)
        .await?;
    }
    let pending: Vec<String> = sqlx::query_scalar(
        "SELECT step FROM engagement_offboarding_steps WHERE engagement_id = $1 AND org_id = $2 AND state = 'pending' \
         ORDER BY position_order FOR UPDATE",
    )
    .bind(id)
    .bind(e.org)
    .fetch_all(&mut *tx)
    .await?;
    let waits = |s: &str| pending.iter().any(|p| p == s);
    if !waits("closed") {
        return Ok("closed");
    }

    // final hours: this engagement's prepaid pools as they stand at the end; where nothing was prepaid (or the
    // engagement is direct) what was used is what the meter counted — the same rule as the hours balance
    if waits("final_hours") {
        let (bought, left): (i64, i64) = sqlx::query_as(
            "SELECT coalesce(sum(minutes_total), 0)::bigint, \
                    coalesce(sum(minutes_remaining + minutes_refunded + minutes_expired + minutes_revoked), 0)::bigint \
             FROM entitlement_pools \
             WHERE org_id = $2 AND minutes_total IS NOT NULL AND minutes_remaining IS NOT NULL \
               AND (engagement_id = $1 \
                    OR instance_id IN (SELECT id FROM agent_instances WHERE engagement_id = $1 AND org_id = $2))",
        )
        .bind(id)
        .bind(e.org)
        .fetch_one(&mut *tx)
        .await?;
        let metered: i64 = sqlx::query_scalar(
            "/* tenancy: the engagement is locked by id (system pool) */ \
             SELECT coalesce(sum(minutes), 0)::bigint FROM engagement_day_minutes WHERE engagement_id = $1",
        )
        .bind(id)
        .fetch_one(&mut *tx)
        .await?;
        let used = if bought == 0 || e.channel == "direct" {
            metered
        } else {
            bought - left
        };
        let detail = match (bought, used) {
            (0, 0) => "no hours were counted for this engagement".to_owned(),
            (0, used) => format!("{} worked", hours(used)),
            (bought, used) if e.channel == "ever_now" => format!(
                "{} used of {} bought on Ever Now (Ever Now settles each purchase on its own books)",
                hours(used),
                hours(bought)
            ),
            (bought, used) => format!("{} used of {}", hours(used), hours(bought)),
        };
        settle(&mut tx, &e, id, "final_hours", "done", SYSTEM, &detail).await?;
    }

    // access: this engagement's routes into the client's tools are switched off (the connections stay the
    // client's; a machine's tokens and its mesh node go with the machine)
    if waits("access_revoked") {
        let off = sqlx::query(
            "UPDATE routes SET active = false WHERE engagement_id = $1 AND org_id = $2 AND active",
        )
        .bind(id)
        .bind(e.org)
        .execute(&mut *tx)
        .await?
        .rows_affected();
        settle(
            &mut tx,
            &e,
            id,
            "access_revoked",
            "done",
            SYSTEM,
            &format!(
                "{off} route(s) into your tools switched off; the machines' tokens and network access end with the machines"
            ),
        )
        .await?;
    }

    // the machines: destroyed by Ever One, only after a verified export — a fact Ever One reports. An instance
    // that never got a machine (ended while `requested`, or failed before provisioning) has nothing to archive:
    // it would wait in `archiving` for ever and must not hold the record open.
    let (machines, destroyed): (i64, i64) = sqlx::query_as(
        "SELECT count(*) FILTER (WHERE machine_id IS NOT NULL OR state = 'destroyed'), \
                count(*) FILTER (WHERE state = 'destroyed') \
         FROM agent_instances WHERE engagement_id = $1 AND org_id = $2",
    )
    .bind(id)
    .bind(e.org)
    .fetch_one(&mut *tx)
    .await?;
    let mut machines_settled = !waits("machine_archived");
    if waits("machine_archived") {
        if machines == 0 {
            machines_settled = settle(
                &mut tx,
                &e,
                id,
                "machine_archived",
                "skipped",
                SYSTEM,
                "no machine was provisioned for this engagement",
            )
            .await?;
        } else if destroyed == machines {
            machines_settled = settle(
                &mut tx,
                &e,
                id,
                "machine_archived",
                "done",
                SYSTEM,
                &format!("{machines} machine(s) destroyed, each after a verified workspace export"),
            )
            .await?;
        }
    }

    // the retention wipe: nothing was kept when no machine existed; otherwise a staff member confirms it once the
    // retention period is over (the provider is told when that day has come)
    let mut wipe_waits = waits("retention_wipe");
    if wipe_waits && machines == 0 {
        settle(
            &mut tx,
            &e,
            id,
            "retention_wipe",
            "skipped",
            SYSTEM,
            "nothing was kept: no machine, no workspace export",
        )
        .await?;
        wipe_waits = false;
    }
    let retention_over = e
        .retention_until
        .is_some_and(|until| until <= OffsetDateTime::now_utc());
    queue_item(
        &mut tx,
        &e,
        id,
        "engagement-retention-ended",
        (wipe_waits && machines_settled && retention_over && !e.legal_hold).then(|| {
            (
                "the retention period is over",
                format!(
                    "The {}-day retention of {} ended. Request the wipe of the workspace export; {brand} staff confirm it as the second person.",
                    e.retention_days, e.code
                ),
            )
        }),
    )
    .await?;

    // what waits for the provider's operator
    let operator_waits: Vec<&str> = ["notice", "handover", "export"]
        .into_iter()
        .filter(|s| waits(s))
        .collect();
    queue_item(
        &mut tx,
        &e,
        id,
        "engagement-offboarding",
        (!operator_waits.is_empty()).then(|| {
            (
                "offboarding waits for you",
                format!(
                    "Steps to mark: {}. Notice = the stop date confirmed in writing; handover = open work finished or handed over; export = the client's export delivered, or skipped when none was asked.",
                    operator_waits.join(", ")
                ),
            )
        }),
    )
    .await?;

    // closed: every other step is done or skipped
    let open: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM engagement_offboarding_steps WHERE engagement_id = $1 AND org_id = $2 \
           AND state = 'pending' AND step <> 'closed'",
    )
    .bind(id)
    .bind(e.org)
    .fetch_one(&mut *tx)
    .await?;
    if open > 0 {
        tx.commit().await?;
        return Ok("waiting");
    }
    // the confirmation: one job per owner, queued with the step, so the record closes exactly when its
    // e-mails are owed — and a slow or failing mail server holds no lock and repeats nobody else's mail
    let owners: Vec<Uuid> = sqlx::query_scalar(
        "SELECT m.user_id FROM memberships m JOIN users u ON u.id = m.user_id \
         WHERE m.org_id = $1 AND m.role = 'owner' AND m.archived_at IS NULL AND u.archived_at IS NULL \
         ORDER BY m.user_id",
    )
    .bind(e.org)
    .fetch_all(&mut *tx)
    .await?;
    for owner in &owners {
        sqlx::query("INSERT INTO ops_job (kind, payload) VALUES ($1, $2)")
            .bind(JOB_CLOSING_MAIL)
            .bind(json!({ "engagement_id": id, "user_id": owner }))
            .execute(&mut *tx)
            .await?;
    }
    let detail = if owners.is_empty() {
        "no owner to notify: the organization was never claimed".to_owned()
    } else {
        format!("confirmation e-mail to {} owner(s)", owners.len())
    };
    settle(&mut tx, &e, id, "closed", "done", SYSTEM, &detail).await?;
    sqlx::query(
        "UPDATE engagements SET archived_at = now() WHERE id = $1 AND org_id = $2 AND archived_at IS NULL",
    )
    .bind(id)
    .bind(e.org)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok("closed")
}

/// The periodic pass: every engagement whose offboarding is open (its machines may have been destroyed since,
/// its retention may have ended). Returns `(engagements looked at, closed now)`; one engagement's failure never
/// stops the others.
pub async fn advance_open(sys: &PgPool, brand: &str) -> (usize, usize) {
    // Page by page over ALL open records: most of them wait weeks for their retention to end, so a pass that
    // stopped at the oldest N would never reach a newer record whose machine was just destroyed.
    let (mut seen, mut closed) = (0, 0);
    let mut after = Uuid::nil();
    loop {
        let page: Vec<Uuid> = match sqlx::query_scalar(
            "/* tenancy: the worker's pass over every tenant's open offboarding (system pool) */ \
             SELECT engagement_id FROM engagement_offboarding_steps \
             WHERE step = 'closed' AND state = 'pending' AND engagement_id > $1 \
             ORDER BY engagement_id LIMIT 200",
        )
        .bind(after)
        .fetch_all(sys)
        .await
        {
            Ok(ids) => ids,
            Err(err) => {
                tracing::warn!(error = %err, "offboarding: reading the open records failed");
                break;
            }
        };
        let Some(last) = page.last().copied() else {
            break;
        };
        for id in &page {
            match advance(sys, brand, *id).await {
                Ok("closed") => closed += 1,
                Ok(_) => {}
                Err(err) => {
                    tracing::warn!(engagement = %id, error = %err, "offboarding pass failed");
                }
            }
        }
        seen += page.len();
        after = last;
    }
    (seen, closed)
}

/// An operator's or a staff member's mark on a step, then one more pass (a mark may be what `closed` waited for).
///
/// - A provider member marks `notice`, `handover` and `export` (`done`; `export` also `skipped`).
/// - Staff mark `retention_wipe` `done`, once the machines are gone and the retention period is over.
/// - Marking a step that is already in that state answers the record again; any other change is refused.
/// - Under a legal hold the wipe cannot be confirmed.
///
/// # Errors
/// [`EngagementError::NotFound`] (no such engagement for this marker, or no record yet),
/// [`EngagementError::Invalid`] (an unknown step or state), [`EngagementError::InvalidState`] (not this
/// marker's step, already settled otherwise, retention still running, a legal hold).
#[allow(
    clippy::too_many_lines,
    reason = "one transaction, read top to bottom: who may, what state, the mark, the audit"
)]
pub async fn mark(
    sys: &PgPool,
    brand: &str,
    id: Uuid,
    step: &str,
    by: Marker,
    m: &StepMark,
    request_id: Option<&str>,
) -> Result<Offboarding, EngagementError> {
    let Some((_, owner)) = STEPS.iter().find(|(s, _)| *s == step) else {
        return Err(crate::invalid(
            "step",
            "enum_invalid",
            "step is notice, handover, export or retention_wipe",
        ));
    };
    if !(m.state == "done" || (m.state == "skipped" && step == "export")) {
        return Err(crate::invalid(
            "state",
            "enum_invalid",
            "state is done (the client's export may also be skipped)",
        ));
    }
    if m.detail.as_deref().is_some_and(|d| d.chars().count() > 600) {
        return Err(crate::invalid(
            "detail",
            "too_long",
            "detail is at most 600 characters",
        ));
    }
    let mut tx = sys.begin().await?;
    let Some(e) = lock_ended(&mut tx, id).await? else {
        return Err(EngagementError::NotFound);
    };
    let (actor, wanted, scope) = match by {
        Marker::Operator { provider, user } => {
            if provider != e.provider {
                return Err(EngagementError::NotFound);
            }
            (
                format!("user:{user}"),
                "operator",
                "provider.console.operate",
            )
        }
        Marker::Staff { user } => (
            format!("user:{user}"),
            "staff",
            "platform.engagements.write",
        ),
    };
    let current: Option<String> = sqlx::query_scalar(
        "SELECT state FROM engagement_offboarding_steps WHERE engagement_id = $1 AND org_id = $2 AND step = $3 \
         FOR UPDATE",
    )
    .bind(id)
    .bind(e.org)
    .bind(step)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(current) = current else {
        return Err(EngagementError::NotFound);
    };
    if *owner != wanted {
        return Err(EngagementError::InvalidState(format!(
            "`{step}` is moved by the {owner}, not by you"
        )));
    }
    if current != "pending" {
        if current == m.state {
            // the same mark again: nothing to write, but the pass runs (an earlier one may have failed after
            // the mark was committed, and the caller is retrying)
            drop(tx);
            advance(sys, brand, id).await?;
            let mut conn = sys.acquire().await?;
            return Ok(read_sys(&mut conn, id).await?);
        }
        return Err(EngagementError::InvalidState(format!(
            "`{step}` is {current} already"
        )));
    }
    if step == "retention_wipe" {
        let machines: String = sqlx::query_scalar(
            "SELECT state FROM engagement_offboarding_steps WHERE engagement_id = $1 AND org_id = $2 \
               AND step = 'machine_archived'",
        )
        .bind(id)
        .bind(e.org)
        .fetch_one(&mut *tx)
        .await?;
        if machines == "pending" {
            return Err(EngagementError::InvalidState(
                "the machines are not archived yet: nothing can be wiped".to_owned(),
            ));
        }
        if e.legal_hold {
            return Err(EngagementError::InvalidState(
                "the engagement is under a legal hold: nothing is wiped until it is released"
                    .to_owned(),
            ));
        }
        if e.retention_until
            .is_none_or(|until| until > OffsetDateTime::now_utc())
        {
            return Err(EngagementError::InvalidState(
                "the retention period is still running: the wipe is confirmed only at its end"
                    .to_owned(),
            ));
        }
    }
    let detail = m
        .detail
        .clone()
        .filter(|d| !d.trim().is_empty())
        .unwrap_or_else(|| match (step, m.state.as_str()) {
            ("export", "skipped") => "no export was asked for".to_owned(),
            ("retention_wipe", _) => "the wipe of the workspace export was confirmed".to_owned(),
            _ => "confirmed".to_owned(),
        });
    settle(&mut tx, &e, id, step, &m.state, &actor, &detail).await?;
    ever_ops_db::events::audit(
        &mut tx,
        &ever_ops_db::events::Audit {
            org_id: Some(e.org),
            provider_id: Some(e.provider),
            actor_kind: if wanted == "staff" {
                ever_ops_db::events::ActorKind::Staff
            } else {
                ever_ops_db::events::ActorKind::ProviderMember
            },
            actor_id: actor,
            scope: Some(scope),
            action: "engagement.offboarding_step",
            target_kind: "engagement",
            target_id: id.to_string(),
            before: Some(json!({ "step": step, "state": "pending" })),
            after: Some(json!({ "step": step, "state": m.state, "detail": detail })),
            request_id,
        },
    )
    .await?;
    tx.commit().await?;
    advance(sys, brand, id).await?;
    let mut conn = sys.acquire().await?;
    Ok(read_sys(&mut conn, id).await?)
}

/// What became of one owner's closing e-mail.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClosingMail {
    /// It left.
    Sent,
    /// Nobody to write to any more: the person is no longer an owner of the organization, or the engagement is
    /// not an ended one.
    NoRecipient,
    /// This deployment sends no mail (`EVER_OPS_MAIL_PROVIDER=none`).
    MailOff,
    /// The mail server refused or did not answer; the job tries again.
    Failed(String),
}

/// Sends one owner the closing e-mail of an ended engagement (the job `engagement.offboard_mail`). It reads
/// what it needs, releases its connection, and only then talks to the mail server: no transaction and no lock
/// waits on the network. Sending twice is possible only when the worker dies between the send and the job's
/// completion.
///
/// # Errors
/// Database failures.
pub async fn send_closing_mail(
    sys: &PgPool,
    mail: &dyn MailSender,
    brand: &str,
    engagement: Uuid,
    user: Uuid,
) -> Result<ClosingMail, sqlx::Error> {
    if !mail.delivers() {
        tracing::warn!(%engagement, "no mail provider: the closing e-mail of the offboarding is not sent");
        return Ok(ClosingMail::MailOff);
    }
    let message = {
        let mut conn = sys.acquire().await?;
        let row = sqlx::query(
            "/* tenancy: one engagement by id and one owner of its organization (worker, system pool) */ \
             SELECT e.code, e.ended_at, e.retention_days, p.display_name AS provider_name, \
                    coalesce(t.name, l.handle::text, e.code) AS subject, u.email::text AS email \
             FROM engagements e JOIN providers p ON p.id = e.provider_id \
             LEFT JOIN teams t ON t.id = e.team_id \
             LEFT JOIN ever_now_profile_links l ON l.id = e.ever_now_profile_link_id \
             JOIN memberships m ON m.org_id = e.org_id AND m.user_id = $2 AND m.role = 'owner' \
                               AND m.archived_at IS NULL \
             JOIN users u ON u.id = m.user_id AND u.archived_at IS NULL \
             WHERE e.id = $1 AND e.state = 'ended' AND e.ended_at IS NOT NULL",
        )
        .bind(engagement)
        .bind(user)
        .fetch_optional(&mut *conn)
        .await?;
        let Some(r) = row else {
            return Ok(ClosingMail::NoRecipient);
        };
        let record = read_sys(&mut conn, engagement).await?;
        closing_mail(
            &r.try_get::<String, _>("email")?,
            brand,
            &r.try_get::<String, _>("provider_name")?,
            &r.try_get::<String, _>("subject")?,
            &r.try_get::<String, _>("code")?,
            r.try_get("ended_at")?,
            r.try_get("retention_days")?,
            &record.steps,
        )
    };
    Ok(match mail.send(&message).await {
        Ok(()) => ClosingMail::Sent,
        Err(err) => ClosingMail::Failed(err.to_string()),
    })
}

#[cfg(test)]
mod tests {
    use super::{OffboardingStep, STEPS, closing_mail, hours, overall};

    fn step(name: &str, state: &str, detail: Option<&str>) -> OffboardingStep {
        OffboardingStep {
            step: name.to_owned(),
            state: state.to_owned(),
            marked_by: "system".to_owned(),
            detail: detail.map(ToOwned::to_owned),
            done_at: (state != "pending").then_some(time::macros::datetime!(2026-12-20 10:00 UTC)),
        }
    }

    #[test]
    fn the_record_is_the_runbooks_eight_steps_in_order() {
        let names: Vec<&str> = STEPS.iter().map(|(s, _)| *s).collect();
        assert_eq!(
            names,
            [
                "notice",
                "handover",
                "final_hours",
                "export",
                "access_revoked",
                "machine_archived",
                "retention_wipe",
                "closed"
            ]
        );
        assert_eq!(overall(&[]), "not_started");
        assert_eq!(overall(&[step("closed", "pending", None)]), "in_progress");
        assert_eq!(overall(&[step("closed", "done", None)]), "closed");
        assert_eq!(hours(125), "2 h 05 min");
    }

    #[test]
    fn the_closing_mail_says_what_the_record_says_and_no_price() {
        let steps = [
            step("final_hours", "done", Some("2 h 00 min used of 5 h 00 min")),
            step("export", "skipped", Some("no export was asked for")),
            step("machine_archived", "done", Some("1 machine(s) destroyed")),
            step("retention_wipe", "pending", None),
        ];
        let mail = closing_mail(
            "owner@acme.example.test",
            "Ever Ops",
            "Sample Agency",
            "Jigsaw Squad",
            "ACME-01",
            time::macros::datetime!(2026-11-20 09:00 UTC),
            30,
            &steps,
        );
        assert_eq!(
            mail.subject,
            "Your Sample Agency engagement is closed: Jigsaw Squad"
        );
        assert!(mail.text.contains("ACME-01") && mail.text.contains("2026-11-20"));
        assert!(
            mail.text
                .contains("- Hours: 2 h 00 min used of 5 h 00 min (2026-12-20)")
        );
        assert!(mail.text.contains("- Your export: no export was asked for"));
        assert!(mail.text.contains("- Kept data: pending\n"));
        assert!(mail.text.contains("30 days"));
        for word in ["$", "USD", "price", "fee"] {
            assert!(!mail.text.contains(word), "{word}");
        }
    }
}
