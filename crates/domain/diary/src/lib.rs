// SPDX-License-Identifier: Apache-2.0
//! The work an engagement's agents did — tasks with their events, the work diary (one bucket per instance
//! per hour) and the daily reports (api-spec §5.2 tasks / diary / daily reports, §5A.4 provider reads,
//! §5A.5 console reads and the daily-report drafts).
//!
//! Rows are written by the instance link (`task.state`, `diary.upsert` frames) and the gateway; this module
//! reads them for the two parties under RLS, and lets the provider's operators edit and send the daily
//! report. Customers see the **client-safe** part only: no operator notes, no internal task events, no
//! drafts — operators see everything of their provider's engagements.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::postgres::PgRow;
use sqlx::{PgConnection, Row};
use time::{Date, OffsetDateTime};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

pub use ever_ops_domain_instances::Side;

/// Failures of a work read or a report edit.
#[derive(Debug, thiserror::Error)]
pub enum WorkError {
    /// Not in the caller's scope.
    #[error("not found")]
    NotFound,
    /// A field is invalid (`field`, `code`, message).
    #[error("invalid {0}: {2}")]
    Invalid(&'static str, &'static str, String),
    /// `If-Match` is not the current revision.
    #[error("stale; current is {0}")]
    Stale(String),
    /// A state refusal.
    #[error("{0}")]
    InvalidState(String),
    /// Database failure.
    #[error(transparent)]
    Db(#[from] sqlx::Error),
}

fn invalid(field: &'static str, code: &'static str, msg: &str) -> WorkError {
    WorkError::Invalid(field, code, msg.to_owned())
}

/// Event kinds a customer sees on a task (the rest — operator notes, budget thresholds, approval
/// plumbing — are the provider's).
pub const CLIENT_EVENT_KINDS: [&str; 12] = [
    "message.received",
    "mention.received",
    "ticket.assigned",
    "ticket.updated",
    "ticket.commented",
    "pr.opened",
    "pr.commented",
    "pr.reviewed",
    "pr.merged",
    "ci.status",
    "task.created",
    "task.state_changed",
];

/// A task (customer and provider DTO).
#[derive(Debug, Clone, PartialEq, Serialize, ToSchema)]
pub struct Task {
    /// Id.
    pub id: Uuid,
    /// The instance working it.
    pub instance_id: Uuid,
    /// The engagement.
    pub engagement_id: Uuid,
    /// `tracker` | `chat` | `github` | `email` | `operator` | `portal`.
    pub source: String,
    /// The tracker's reference (`LIN-42`, an issue URL).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub external_ref: Option<String>,
    /// Title.
    pub title: String,
    /// `queued` | `assigned` | `in_progress` | `waiting_client` | `waiting_operator` | `in_review` | `done` |
    /// `cancelled` | `failed`.
    pub state: String,
    /// Priority (higher first).
    pub priority: i32,
    /// Created.
    #[serde(with = "time::serde::rfc3339")]
    #[schema(value_type = String, format = DateTime)]
    pub created_at: OffsetDateTime,
    /// Started.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(with = "time::serde::rfc3339::option")]
    #[schema(value_type = Option<String>, format = DateTime)]
    pub started_at: Option<OffsetDateTime>,
    /// Finished.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(with = "time::serde::rfc3339::option")]
    #[schema(value_type = Option<String>, format = DateTime)]
    pub finished_at: Option<OffsetDateTime>,
    /// Its events (detail reads; client-safe ones for customers).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub events: Option<Vec<TaskEvent>>,
}

/// A task event.
#[derive(Debug, Clone, PartialEq, Serialize, ToSchema)]
pub struct TaskEvent {
    /// `task.created`, `pr.opened`, `action.executed` …
    pub kind: String,
    /// The action kind (`action.*` events).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub action: Option<String>,
    /// Who (`connector`, `agent`, `operator:<id>` …).
    pub actor: String,
    /// What (redacted by the gateway).
    pub payload: Value,
    /// When.
    #[serde(with = "time::serde::rfc3339")]
    #[schema(value_type = String, format = DateTime)]
    pub occurred_at: OffsetDateTime,
}

/// `?instance&state&engagement&from&to`.
#[derive(Debug, Default, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct TaskFilter {
    /// One instance.
    pub instance: Option<Uuid>,
    /// One engagement.
    pub engagement: Option<Uuid>,
    /// A task state.
    pub state: Option<String>,
    /// Created at or after (RFC 3339).
    pub from: Option<String>,
    /// Created before (RFC 3339).
    pub to: Option<String>,
}

const TASK_STATES: [&str; 9] = [
    "queued",
    "assigned",
    "in_progress",
    "waiting_client",
    "waiting_operator",
    "in_review",
    "done",
    "cancelled",
    "failed",
];

fn parse_time(
    field: &'static str,
    v: Option<&String>,
) -> Result<Option<OffsetDateTime>, WorkError> {
    v.map(|s| {
        OffsetDateTime::parse(s, &time::format_description::well_known::Rfc3339)
            .map_err(|_| invalid(field, "invalid", "an RFC 3339 timestamp"))
    })
    .transpose()
}

const TASK_COLUMNS: &str = "t.id, t.instance_id, i.engagement_id, t.source::text AS source, t.external_ref, t.title, \
    t.state::text AS state, t.priority, t.created_at, t.started_at, t.finished_at";

fn task_row(r: &PgRow) -> Result<Task, sqlx::Error> {
    Ok(Task {
        id: r.try_get("id")?,
        instance_id: r.try_get("instance_id")?,
        engagement_id: r.try_get("engagement_id")?,
        source: r.try_get("source")?,
        external_ref: r.try_get("external_ref")?,
        title: r.try_get("title")?,
        state: r.try_get("state")?,
        priority: r.try_get("priority")?,
        created_at: r.try_get("created_at")?,
        started_at: r.try_get("started_at")?,
        finished_at: r.try_get("finished_at")?,
        events: None,
    })
}

/// The tasks one side sees (newest first, at most 200).
pub async fn tasks(
    conn: &mut PgConnection,
    side: Side,
    f: &TaskFilter,
) -> Result<Vec<Task>, WorkError> {
    if f.state
        .as_deref()
        .is_some_and(|s| !TASK_STATES.contains(&s))
    {
        return Err(invalid("state", "enum_invalid", "a task state"));
    }
    let from = parse_time("from", f.from.as_ref())?;
    let to = parse_time("to", f.to.as_ref())?;
    let (scope, key) = side.filter("t");
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "/* tenancy: {{scope}} is the side's tenant filter */ \
         SELECT {TASK_COLUMNS} FROM tasks t JOIN agent_instances i ON i.id = t.instance_id \
         WHERE {scope} AND ($2::uuid IS NULL OR t.instance_id = $2) AND ($3::uuid IS NULL OR i.engagement_id = $3) \
           AND ($4::text IS NULL OR t.state::text = $4) AND ($5::timestamptz IS NULL OR t.created_at >= $5) \
           AND ($6::timestamptz IS NULL OR t.created_at < $6) \
         ORDER BY t.created_at DESC, t.id LIMIT 200"
    )))
    .bind(key)
    .bind(f.instance)
    .bind(f.engagement)
    .bind(&f.state)
    .bind(from)
    .bind(to)
    .fetch_all(&mut *conn)
    .await?;
    rows.iter()
        .map(task_row)
        .collect::<Result<_, _>>()
        .map_err(Into::into)
}

/// The payload keys a customer sees per event kind (everything else is the provider's).
fn client_keys(kind: &str) -> &'static [&'static str] {
    match kind {
        "task.created" => &["title", "source"],
        "task.state_changed" => &["from", "to"],
        "pr.opened" | "pr.commented" | "pr.reviewed" | "pr.merged" => {
            &["pr", "number", "url", "title", "repo", "state"]
        }
        "ci.status" => &["status", "name", "url"],
        "ticket.assigned" | "ticket.updated" | "ticket.commented" => {
            &["ticket", "title", "url", "state"]
        }
        "message.received" | "mention.received" => &["text", "channel"],
        _ => &[],
    }
}

/// Who acted, without ids, for a customer (`agent`, `connector`, `operator`, `system`).
fn client_actor(actor: &str) -> String {
    let kind = actor.split(':').next().unwrap_or_default();
    match kind {
        "agent" | "instance" => "agent",
        "connector" => "connector",
        "operator" => "operator",
        _ => "system",
    }
    .to_owned()
}

fn client_payload(kind: &str, payload: &Value) -> Value {
    let keys = client_keys(kind);
    let projected: serde_json::Map<String, Value> = payload
        .as_object()
        .map(|o| {
            o.iter()
                .filter(|(k, _)| keys.contains(&k.as_str()))
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect()
        })
        .unwrap_or_default();
    Value::Object(projected)
}

/// One task with its events: every event for the provider's console (`full`), otherwise the
/// client-safe kinds with their allow-listed payload keys and the actor's kind only. The newest 500
/// events, oldest first.
pub async fn task(
    conn: &mut PgConnection,
    side: Side,
    id: Uuid,
    full: bool,
) -> Result<Task, WorkError> {
    let (scope, key) = side.filter("t");
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "/* tenancy: {{scope}} is the side's tenant filter */ \
         SELECT {TASK_COLUMNS} FROM tasks t JOIN agent_instances i ON i.id = t.instance_id WHERE {scope} AND t.id = $2"
    )))
    .bind(key)
    .bind(id)
    .fetch_optional(&mut *conn)
    .await?
    .ok_or(WorkError::NotFound)?;
    let mut t = task_row(&row)?;
    let mut events = sqlx::query(
        "SELECT kind::text AS kind, action::text AS action, actor, payload, occurred_at FROM task_events \
         WHERE task_id = $1 AND ($2 OR kind::text = ANY ($3)) \
           /* tenancy: the task was just read in the caller's scope (RLS on the app pool) */ \
         ORDER BY occurred_at DESC, id DESC LIMIT 500",
    )
    .bind(id)
    .bind(full)
    .bind(&CLIENT_EVENT_KINDS[..])
    .fetch_all(&mut *conn)
    .await?
    .iter()
    .map(|r| -> Result<TaskEvent, sqlx::Error> {
        let kind: String = r.try_get("kind")?;
        let actor: String = r.try_get("actor")?;
        let payload: Value = r.try_get("payload")?;
        Ok(TaskEvent {
            action: r.try_get("action")?,
            actor: if full { actor } else { client_actor(&actor) },
            payload: if full {
                payload
            } else {
                client_payload(&kind, &payload)
            },
            kind,
            occurred_at: r.try_get("occurred_at")?,
        })
    })
    .collect::<Result<Vec<_>, _>>()?;
    events.reverse();
    t.events = Some(events);
    Ok(t)
}

/// The customer org of a task in the caller's customer scope.
pub async fn task_org(conn: &mut PgConnection, id: Uuid) -> Result<Uuid, WorkError> {
    sqlx::query_scalar("SELECT org_id FROM tasks WHERE id = $1 AND org_id = ANY (app_org_ids())")
        .bind(id)
        .fetch_optional(conn)
        .await?
        .ok_or(WorkError::NotFound)
}

// ── the diary ────────────────────────────────────────────────────────────────────────────────────

/// One hour of an instance's work.
#[derive(Debug, Clone, PartialEq, Serialize, ToSchema)]
pub struct DiaryHour {
    /// The hour (UTC, start).
    #[serde(with = "time::serde::rfc3339")]
    #[schema(value_type = String, format = DateTime)]
    pub hour_start: OffsetDateTime,
    /// The tasks worked.
    pub task_ids: Vec<Uuid>,
    /// Commits (`{repo, branch, sha, subject, files_changed, insertions, deletions}`).
    pub commits: Value,
    /// Pull requests.
    pub pull_requests: Value,
    /// Messages sent.
    pub messages_sent: i32,
    /// Files touched.
    pub files_touched: i32,
    /// Screenshots (references).
    pub screenshots: Value,
    /// The hour's summary.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    /// Operator notes (the provider's console only).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub operator_notes: Option<Value>,
    /// Billable minutes of the hour for an instance billed on its own (6-minute increments, current
    /// version; absent before the fold). A team billed as a team bills the union of its members' time per
    /// hour (`team_hour_buckets`), never an instance's minutes: those hours carry `worked_minutes` only.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub billable_minutes: Option<i32>,
    /// Minutes the instance worked in the hour (current version), whatever the billing.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub worked_minutes: Option<i32>,
}

/// `?from&to&task&billable_only`.
#[derive(Debug, Default, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct DiaryFilter {
    /// From (RFC 3339; default 7 days ago).
    pub from: Option<String>,
    /// To (RFC 3339; default now).
    pub to: Option<String>,
    /// Hours that worked this task.
    pub task: Option<Uuid>,
    /// Hours with billable minutes only.
    pub billable_only: Option<bool>,
}

/// An instance's diary for one side (newest hour first, at most 31 days; `from` rounds down to its
/// hour); the operator notes only for the provider's console (`full`).
pub async fn diary(
    conn: &mut PgConnection,
    side: Side,
    instance: Uuid,
    f: &DiaryFilter,
    full: bool,
) -> Result<Vec<DiaryHour>, WorkError> {
    let now = OffsetDateTime::now_utc();
    let to = parse_time("to", f.to.as_ref())?.unwrap_or(now);
    let from = parse_time("from", f.from.as_ref())?.unwrap_or(to - time::Duration::days(7));
    let from = from
        .replace_minute(0)
        .and_then(|t| t.replace_second(0))
        .and_then(|t| t.replace_nanosecond(0))
        .unwrap_or(from);
    if from >= to || to - from > time::Duration::days(31) {
        return Err(invalid(
            "from",
            "out_of_range",
            "a window of at most 31 days, from before to",
        ));
    }
    let (scope, key) = side.filter("i");
    let exists: bool = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "/* tenancy: {{scope}} is the side's tenant filter */ \
         SELECT EXISTS (SELECT 1 FROM agent_instances i WHERE {scope} AND i.id = $2)"
    )))
    .bind(key)
    .bind(instance)
    .fetch_one(&mut *conn)
    .await?;
    if !exists {
        return Err(WorkError::NotFound);
    }
    let rows = sqlx::query(
        "SELECT w.hour_bucket, w.task_ids, w.commits, w.pull_requests, w.messages_sent, w.files_touched, \
           w.screenshots, w.summary, w.operator_notes, \
           (SELECT sum(b.billable_minutes)::int FROM billable_minutes b WHERE b.instance_id = w.instance_id \
              AND b.hour_bucket = w.hour_bucket AND b.is_current AND b.billed_via <> 'team') AS billable, \
           (SELECT (sum(b.working_seconds) / 60)::int FROM billable_minutes b WHERE b.instance_id = w.instance_id \
              AND b.hour_bucket = w.hour_bucket AND b.is_current) AS worked \
         FROM work_diary_entries w \
         WHERE w.instance_id = $1 AND w.hour_bucket >= $2 AND w.hour_bucket < $3 \
           AND ($4::uuid IS NULL OR $4 = ANY (w.task_ids)) \
           /* tenancy: the instance was just checked in the caller's scope (RLS on the app pool) */ \
         ORDER BY w.hour_bucket DESC LIMIT 744",
    )
    .bind(instance)
    .bind(from)
    .bind(to)
    .bind(f.task)
    .fetch_all(&mut *conn)
    .await?;
    let mut out = Vec::with_capacity(rows.len());
    for r in &rows {
        let billable: Option<i32> = r.try_get("billable")?;
        if f.billable_only == Some(true) && billable.unwrap_or(0) == 0 {
            continue;
        }
        out.push(DiaryHour {
            hour_start: r.try_get("hour_bucket")?,
            task_ids: r.try_get("task_ids")?,
            commits: r.try_get("commits")?,
            pull_requests: r.try_get("pull_requests")?,
            messages_sent: r.try_get("messages_sent")?,
            files_touched: r.try_get("files_touched")?,
            screenshots: r.try_get("screenshots")?,
            summary: r.try_get("summary")?,
            operator_notes: if full {
                Some(r.try_get("operator_notes")?)
            } else {
                None
            },
            billable_minutes: billable,
            worked_minutes: r.try_get("worked")?,
        });
    }
    Ok(out)
}

// ── daily reports ────────────────────────────────────────────────────────────────────────────────

/// A daily report (one per engagement per day; a team report has a section per member).
#[derive(Debug, Clone, PartialEq, Serialize, ToSchema)]
pub struct DailyReport {
    /// Id.
    pub id: Uuid,
    /// The engagement.
    pub engagement_id: Uuid,
    /// The day (`2026-11-02`).
    #[schema(format = Date)]
    pub report_date: String,
    /// The text sent (customer reads) — or the draft (provider reads before sending).
    pub body_md: String,
    /// `draft` | `sent`.
    pub state: String,
    /// Sent.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(with = "time::serde::rfc3339::option")]
    #[schema(value_type = Option<String>, format = DateTime)]
    pub sent_at: Option<OffsetDateTime>,
    /// The revision (`If-Match` of a draft edit).
    pub rev: String,
}

/// `?from&to&engagement&provider&state`.
#[derive(Debug, Default, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct ReportFilter {
    /// From (a date, `2026-11-02`).
    pub from: Option<String>,
    /// To, inclusive (a date).
    pub to: Option<String>,
    /// One engagement.
    pub engagement: Option<Uuid>,
    /// A provider's slug (customers with several providers).
    pub provider: Option<String>,
    /// `draft` | `sent` (provider reads; customers see sent reports only).
    pub state: Option<String>,
}

fn parse_date(field: &'static str, v: Option<&String>) -> Result<Option<Date>, WorkError> {
    let fmt = time::macros::format_description!("[year]-[month]-[day]");
    v.map(|s| Date::parse(s, &fmt).map_err(|_| invalid(field, "invalid", "a date (YYYY-MM-DD)")))
        .transpose()
}

fn report_row(r: &PgRow, provider_view: bool) -> Result<DailyReport, sqlx::Error> {
    let sent_at: Option<OffsetDateTime> = r.try_get("sent_at")?;
    let draft: String = r.try_get("draft_md")?;
    let final_md: Option<String> = r.try_get("final_md")?;
    let body = if provider_view && sent_at.is_none() {
        draft.clone()
    } else {
        final_md.unwrap_or_default()
    };
    Ok(DailyReport {
        id: r.try_get("id")?,
        engagement_id: r.try_get("engagement_id")?,
        report_date: r.try_get::<Date, _>("report_date")?.to_string(),
        body_md: body,
        state: if sent_at.is_some() { "sent" } else { "draft" }.to_owned(),
        sent_at,
        rev: r.try_get("rev")?,
    })
}

/// The daily reports one side sees: a customer the sent ones, the provider drafts too (newest first, at
/// most 200).
pub async fn reports(
    conn: &mut PgConnection,
    side: Side,
    f: &ReportFilter,
) -> Result<Vec<DailyReport>, WorkError> {
    let from = parse_date("from", f.from.as_ref())?;
    let to = parse_date("to", f.to.as_ref())?;
    let provider_view = matches!(side, Side::Provider(_));
    let sent_only = match (provider_view, f.state.as_deref()) {
        (false, None | Some("sent")) | (true, Some("sent")) => Some(true),
        (false, Some(_)) => {
            return Err(invalid(
                "state",
                "enum_invalid",
                "customers read sent reports",
            ));
        }
        (true, None) => None,
        (true, Some("draft")) => Some(false),
        (true, Some(_)) => return Err(invalid("state", "enum_invalid", "state is draft or sent")),
    };
    let (scope, key) = side.filter("d");
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "/* tenancy: {{scope}} is the side's tenant filter */ \
         SELECT d.id, d.engagement_id, d.report_date, d.draft_md, d.final_md, d.sent_at, \
           md5(CASE WHEN d.sent_at IS NULL THEN d.draft_md ELSE d.final_md END) AS rev \
         FROM daily_reports d LEFT JOIN LATERAL engagement_parties(d.engagement_id) pt ON true \
         WHERE {scope} AND ($2::date IS NULL OR d.report_date >= $2) AND ($3::date IS NULL OR d.report_date <= $3) \
           AND ($4::uuid IS NULL OR d.engagement_id = $4) AND ($5::text IS NULL OR pt.provider_slug = $5) \
           AND ($6::bool IS NULL OR (d.sent_at IS NOT NULL) = $6) \
         ORDER BY d.report_date DESC, d.id LIMIT 200"
    )))
    .bind(key)
    .bind(from)
    .bind(to)
    .bind(f.engagement)
    .bind(&f.provider)
    .bind(sent_only)
    .fetch_all(&mut *conn)
    .await?;
    rows.iter()
        .map(|r| report_row(r, provider_view))
        .collect::<Result<_, _>>()
        .map_err(Into::into)
}

/// One report of the provider (drafts included).
pub async fn provider_report(
    conn: &mut PgConnection,
    provider: Uuid,
    id: Uuid,
) -> Result<DailyReport, WorkError> {
    let row = sqlx::query(
        "SELECT d.id, d.engagement_id, d.report_date, d.draft_md, d.final_md, d.sent_at, \
           md5(CASE WHEN d.sent_at IS NULL THEN d.draft_md ELSE d.final_md END) AS rev \
         FROM daily_reports d WHERE d.provider_id = $1 AND d.provider_id = ANY (app_provider_ids()) AND d.id = $2",
    )
    .bind(provider)
    .bind(id)
    .fetch_optional(&mut *conn)
    .await?
    .ok_or(WorkError::NotFound)?;
    Ok(report_row(&row, true)?)
}

/// `PATCH …/daily-reports/{id}` — `{body_md}`.
#[derive(Debug, Clone, Deserialize, Serialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ReportEdit {
    /// The draft in Markdown (≤ 20 000 characters).
    pub body_md: String,
}

/// An operator edits a draft (`If-Match` = its `rev`); a sent report never changes.
pub async fn edit_report(
    conn: &mut PgConnection,
    provider: Uuid,
    id: Uuid,
    rev: &str,
    e: &ReportEdit,
) -> Result<DailyReport, WorkError> {
    if e.body_md.trim().is_empty() || e.body_md.chars().count() > 20_000 {
        return Err(invalid(
            "body_md",
            "out_of_range",
            "a report of 1–20 000 characters",
        ));
    }
    let row: Option<(String, Option<OffsetDateTime>)> = sqlx::query_as(
        "SELECT md5(draft_md), sent_at FROM daily_reports \
         WHERE id = $2 AND provider_id = $1 AND provider_id = ANY (app_provider_ids()) FOR UPDATE",
    )
    .bind(provider)
    .bind(id)
    .fetch_optional(&mut *conn)
    .await?;
    let (current, sent) = row.ok_or(WorkError::NotFound)?;
    if sent.is_some() {
        return Err(WorkError::InvalidState(
            "the report was sent: it never changes".to_owned(),
        ));
    }
    if current != rev {
        return Err(WorkError::Stale(current));
    }
    sqlx::query("UPDATE daily_reports SET draft_md = $3 WHERE id = $2 AND provider_id = $1")
        .bind(provider)
        .bind(id)
        .bind(&e.body_md)
        .execute(&mut *conn)
        .await?;
    provider_report(conn, provider, id).await
}

/// An operator sends a draft as it stands (`If-Match` = the `rev` the operator previewed, so a draft
/// changed meanwhile is `409 stale`): `final_md` = the draft, sent by the operator's person. The delivery
/// to the customer's channels and the e-mail digest are the worker's (`daily_report.sent`).
pub async fn send_report(
    conn: &mut PgConnection,
    provider: Uuid,
    id: Uuid,
    rev: &str,
    person: Uuid,
) -> Result<(DailyReport, Uuid), WorkError> {
    let row: Option<(Option<OffsetDateTime>, Uuid, String)> = sqlx::query_as(
        "SELECT sent_at, org_id, md5(draft_md) FROM daily_reports \
         WHERE id = $2 AND provider_id = $1 AND provider_id = ANY (app_provider_ids()) FOR UPDATE",
    )
    .bind(provider)
    .bind(id)
    .fetch_optional(&mut *conn)
    .await?;
    let (sent, org, current) = row.ok_or(WorkError::NotFound)?;
    if sent.is_some() {
        return Err(WorkError::InvalidState(
            "the report was already sent".to_owned(),
        ));
    }
    if current != rev {
        return Err(WorkError::Stale(current));
    }
    sqlx::query(
        "UPDATE daily_reports SET final_md = draft_md, sent_at = now(), sent_by_person_id = $3 \
         WHERE id = $2 AND provider_id = $1",
    )
    .bind(provider)
    .bind(id)
    .bind(person)
    .execute(&mut *conn)
    .await?;
    Ok((provider_report(conn, provider, id).await?, org))
}

/// What the caller is to a report's engagement: `(team engagement, lead operator, assigned operator)`.
pub async fn report_role(
    conn: &mut PgConnection,
    provider: Uuid,
    id: Uuid,
    person: Uuid,
) -> Result<(bool, bool, bool), WorkError> {
    let row: Option<(bool, bool, bool)> = sqlx::query_as(
        "SELECT e.team_id IS NOT NULL, e.lead_operator_person_id IS NOT DISTINCT FROM $3, \
           EXISTS (SELECT 1 FROM assignments s JOIN agent_instances i ON i.id = s.instance_id \
                    WHERE i.engagement_id = e.id AND s.operator_person_id = $3 AND upper_inf(s.active_during)) \
         FROM daily_reports d JOIN engagements e ON e.id = d.engagement_id \
         WHERE d.id = $2 AND d.provider_id = $1 AND d.provider_id = ANY (app_provider_ids())",
    )
    .bind(provider)
    .bind(id)
    .bind(person)
    .fetch_optional(conn)
    .await?;
    row.ok_or(WorkError::NotFound)
}
