// SPDX-License-Identifier: Apache-2.0
//! Human time logs (api-spec §5.2A, §5A.4): the hours a provider's people log on an engagement — a human
//! engagement, a team's human members, or extra human hours — and the buyer's weekly approval or dispute.
//! Operations only: approved minutes go into the engagement's usage report (Ever Now channel) or stay
//! a record (Upwork, direct); Ever Ops issues no invoice.
//!
//! The database guards the rest (`human_time_entries`): one person never logs overlapping time (exclusion
//! constraint), the person is the engagement's provider's, a reported entry never changes.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::postgres::PgRow;
use sqlx::{PgConnection, Row};
use time::OffsetDateTime;
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

pub use ever_ops_domain_instances::Side;

/// How long after a log ends the buyer may dispute it.
pub const DISPUTE_WINDOW_DAYS: i64 = 14;
/// When an unanswered log counts as approved (the worker's auto-approval job).
pub const AUTO_APPROVE_HOURS: i64 = 72;
/// A log written more than this many days after it ended needs the buyer's explicit approval (no auto-approval;
/// metering-billing-spec §4B).
pub const BACKDATED_DAYS: i64 = 7;

/// Failures of a time-log operation.
#[derive(Debug, thiserror::Error)]
pub enum TimeLogError {
    /// Not in the caller's scope.
    #[error("not found")]
    NotFound,
    /// A field is invalid (`field`, `code`, message).
    #[error("invalid {0}: {2}")]
    Invalid(&'static str, &'static str, String),
    /// Already decided (`status`).
    #[error("already decided ({0})")]
    AlreadyDecided(String),
    /// The dispute window passed.
    #[error("expired")]
    Expired,
    /// The caller may not do this (`detail`).
    #[error("{0}")]
    Forbidden(String),
    /// A state refusal.
    #[error("{0}")]
    InvalidState(String),
    /// The person is not on this engagement (no seat, assignment, lead role or membership).
    #[error("this person is not on this engagement")]
    NotAssigned,
    /// Database failure.
    #[error(transparent)]
    Db(sqlx::Error),
}

impl From<sqlx::Error> for TimeLogError {
    fn from(err: sqlx::Error) -> Self {
        if let sqlx::Error::Database(db) = &err {
            if db.code().as_deref() == Some("23P01") {
                return Self::Invalid(
                    "started_at",
                    "overlap",
                    "this person already logged time in this window".to_owned(),
                );
            }
            if db.message().contains("belongs to provider") {
                return Self::Invalid(
                    "person",
                    "provider_mismatch",
                    "the person is not of this engagement's provider".to_owned(),
                );
            }
            if matches!(db.code().as_deref(), Some("23514" | "P0001")) {
                tracing::warn!(error = %db.message(), "a time-log write was refused by the database");
                return Self::InvalidState(
                    "the database refused this change to the time log".to_owned(),
                );
            }
        }
        Self::Db(err)
    }
}

fn invalid(field: &'static str, code: &'static str, msg: &str) -> TimeLogError {
    TimeLogError::Invalid(field, code, msg.to_owned())
}

/// The person who logged the time.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct LogPerson {
    /// Slug (absent where the caller cannot see the person's profile).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub slug: Option<String>,
    /// Display name (as it was when the time was logged).
    pub name: String,
}

/// A dispute of a time log.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct LogDispute {
    /// Why (≥ 20 characters).
    pub reason: String,
    /// The minutes disputed.
    pub minutes: i32,
    /// When.
    #[serde(with = "time::serde::rfc3339")]
    #[schema(value_type = String, format = DateTime)]
    pub at: OffsetDateTime,
}

/// A time log (customer and provider DTO).
#[derive(Debug, Clone, PartialEq, Serialize, ToSchema)]
pub struct TimeLog {
    /// Id.
    pub id: Uuid,
    /// The engagement.
    pub engagement_id: Uuid,
    /// Who.
    pub person: LogPerson,
    /// From.
    #[serde(with = "time::serde::rfc3339")]
    #[schema(value_type = String, format = DateTime)]
    pub started_at: OffsetDateTime,
    /// To.
    #[serde(with = "time::serde::rfc3339")]
    #[schema(value_type = String, format = DateTime)]
    pub ended_at: OffsetDateTime,
    /// Minutes (whole).
    pub minutes: i32,
    /// What was done.
    pub description: String,
    /// A task or ticket reference.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub task_ref: Option<String>,
    /// Evidence (links).
    pub evidence: Value,
    /// `pending` | `approved` | `rejected` | `reported` | `disputed`.
    pub status: String,
    /// `portal_timer` | `manual` | `gauzy` | `ever`.
    pub logged_via: String,
    /// Approved (by the buyer, or by the 72 h auto-approval).
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(with = "time::serde::rfc3339::option")]
    #[schema(value_type = Option<String>, format = DateTime)]
    pub approved_at: Option<OffsetDateTime>,
    /// A pending log counts as approved then (the worker's auto-approval).
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(with = "time::serde::rfc3339::option")]
    #[schema(value_type = Option<String>, format = DateTime)]
    pub auto_approves_at: Option<OffsetDateTime>,
    /// The buyer's dispute.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dispute: Option<LogDispute>,
}

const COLUMNS: &str = "h.id, h.engagement_id, p.slug::text AS person_slug, \
    coalesce(h.person_name, p.display_name) AS person_name, \
    h.started_at, h.ended_at, (extract(epoch FROM h.ended_at - h.started_at) / 60)::int AS minutes, h.description, \
    h.task_ref, h.evidence, h.status, h.source, h.approved_at, h.created_at, h.corrected_at, h.dispute_reason, \
    h.minutes_disputed, h.disputed_at";

const FROM: &str = "/* tenancy: every query adds the side's filter on `h` (RLS on the app pool) */ \
    human_time_entries h LEFT JOIN LATERAL (SELECT pe.slug, pe.display_name FROM people pe WHERE pe.id = h.person_id) p ON true";

fn row(r: &PgRow) -> Result<TimeLog, sqlx::Error> {
    let status: String = r.try_get("status")?;
    let created: OffsetDateTime = r.try_get("created_at")?;
    let corrected: Option<OffsetDateTime> = r.try_get("corrected_at")?;
    let ended: OffsetDateTime = r.try_get("ended_at")?;
    let dispute = match (
        r.try_get::<Option<String>, _>("dispute_reason")?,
        r.try_get::<Option<i32>, _>("minutes_disputed")?,
        r.try_get::<Option<OffsetDateTime>, _>("disputed_at")?,
    ) {
        (Some(reason), Some(minutes), Some(at)) => Some(LogDispute {
            reason,
            minutes,
            at,
        }),
        _ => None,
    };
    let source: String = r.try_get("source")?;
    Ok(TimeLog {
        id: r.try_get("id")?,
        engagement_id: r.try_get("engagement_id")?,
        person: LogPerson {
            slug: r.try_get::<Option<String>, _>("person_slug")?,
            name: r
                .try_get::<Option<String>, _>("person_name")?
                .unwrap_or_default(),
        },
        started_at: r.try_get("started_at")?,
        ended_at: ended,
        minutes: r.try_get("minutes")?,
        description: r.try_get("description")?,
        task_ref: r.try_get("task_ref")?,
        evidence: r.try_get("evidence")?,
        // a backdated log waits for the buyer; a corrected one restarts its 72 hours
        auto_approves_at: (status == "pending"
            && created - ended <= time::Duration::days(BACKDATED_DAYS))
        .then(|| corrected.unwrap_or(created) + time::Duration::hours(AUTO_APPROVE_HOURS)),
        status,
        logged_via: if source == "portal_timer" {
            source
        } else if source == "manual" {
            "manual".to_owned()
        } else {
            source
        },
        approved_at: r.try_get("approved_at")?,
        dispute,
    })
}

/// `?from&to&status`.
#[derive(Debug, Default, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct LogFilter {
    /// Started at or after (RFC 3339).
    pub from: Option<String>,
    /// Started before (RFC 3339).
    pub to: Option<String>,
    /// `pending` | `approved` | `rejected` | `reported` | `disputed`.
    pub status: Option<String>,
}

const STATUSES: [&str; 5] = ["pending", "approved", "rejected", "reported", "disputed"];

fn parse_time(
    field: &'static str,
    v: Option<&String>,
) -> Result<Option<OffsetDateTime>, TimeLogError> {
    v.map(|s| {
        OffsetDateTime::parse(s, &time::format_description::well_known::Rfc3339)
            .map_err(|_| invalid(field, "invalid", "an RFC 3339 timestamp"))
    })
    .transpose()
}

/// An engagement's time logs one side sees (newest first, at most 500).
pub async fn list(
    conn: &mut PgConnection,
    side: Side,
    engagement: Uuid,
    f: &LogFilter,
) -> Result<Vec<TimeLog>, TimeLogError> {
    if f.status.as_deref().is_some_and(|s| !STATUSES.contains(&s)) {
        return Err(invalid(
            "status",
            "enum_invalid",
            "status is pending, approved, rejected, reported or disputed",
        ));
    }
    let from = parse_time("from", f.from.as_ref())?;
    let to = parse_time("to", f.to.as_ref())?;
    let (scope, key) = side.filter("h");
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {COLUMNS} FROM {FROM} WHERE {scope} AND h.engagement_id = $2 \
           AND ($3::timestamptz IS NULL OR h.started_at >= $3) AND ($4::timestamptz IS NULL OR h.started_at < $4) \
           AND ($5::text IS NULL OR h.status = $5) \
         ORDER BY h.started_at DESC, h.id LIMIT 500"
    )))
    .bind(key)
    .bind(engagement)
    .bind(from)
    .bind(to)
    .bind(&f.status)
    .fetch_all(&mut *conn)
    .await?;
    rows.iter()
        .map(row)
        .collect::<Result<_, _>>()
        .map_err(Into::into)
}

/// One time log one side sees.
pub async fn get(conn: &mut PgConnection, side: Side, id: Uuid) -> Result<TimeLog, TimeLogError> {
    let (scope, key) = side.filter("h");
    let r = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {COLUMNS} FROM {FROM} WHERE {scope} AND h.id = $2"
    )))
    .bind(key)
    .bind(id)
    .fetch_optional(&mut *conn)
    .await?
    .ok_or(TimeLogError::NotFound)?;
    Ok(row(&r)?)
}

/// The customer org of a time log in the caller's customer scope.
pub async fn org_of(conn: &mut PgConnection, id: Uuid) -> Result<(Uuid, Uuid), TimeLogError> {
    sqlx::query_as(
        "SELECT org_id, provider_id FROM human_time_entries WHERE id = $1 AND org_id = ANY (app_org_ids())",
    )
    .bind(id)
    .fetch_optional(conn)
    .await?
    .ok_or(TimeLogError::NotFound)
}

/// Who decides on the customer side: an owner, a member where the engagement lets members approve, a key
/// with `approvals:decide` (as its creator).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decider {
    /// An owner in person, or a key whose creator is an owner.
    Owner,
    /// A member in person.
    Member,
}

async fn lock_for_customer(
    conn: &mut PgConnection,
    org: Uuid,
    id: Uuid,
    who: Decider,
) -> Result<(String, OffsetDateTime, i32), TimeLogError> {
    let r = sqlx::query(
        "SELECT h.status, greatest(h.ended_at, coalesce(h.corrected_at, h.created_at)) AS window_from, \
           (extract(epoch FROM h.ended_at - h.started_at) / 60)::int AS minutes, \
           e.members_can_approve FROM human_time_entries h JOIN engagements e ON e.id = h.engagement_id \
         WHERE h.id = $2 AND h.org_id = $1 AND h.org_id = ANY (app_org_ids()) FOR UPDATE OF h",
    )
    .bind(org)
    .bind(id)
    .fetch_optional(&mut *conn)
    .await?
    .ok_or(TimeLogError::NotFound)?;
    if who == Decider::Member && !r.try_get::<bool, _>("members_can_approve")? {
        return Err(TimeLogError::Forbidden(
            "members of this organization may not decide time logs on this engagement".to_owned(),
        ));
    }
    Ok((
        r.try_get("status")?,
        r.try_get("window_from")?,
        r.try_get("minutes")?,
    ))
}

/// The buyer approves a pending time log (`409 already_decided` otherwise).
pub async fn approve(
    conn: &mut PgConnection,
    org: Uuid,
    id: Uuid,
    user: Uuid,
    who: Decider,
) -> Result<TimeLog, TimeLogError> {
    let (status, _, _) = lock_for_customer(conn, org, id, who).await?;
    if status != "pending" {
        return Err(TimeLogError::AlreadyDecided(status));
    }
    sqlx::query(
        "UPDATE human_time_entries SET status = 'approved', approved_by_user_id = $3, approved_at = now() \
         WHERE id = $2 AND org_id = $1",
    )
    .bind(org)
    .bind(id)
    .bind(user)
    .execute(&mut *conn)
    .await?;
    get(conn, Side::Customer(org), id).await
}

/// `POST …/dispute` — `{reason, minutes_disputed}`.
#[derive(Debug, Clone, Deserialize, Serialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct Dispute {
    /// Why (at least 20 characters; the provider's desk reads it).
    pub reason: String,
    /// How many of the log's minutes are disputed (1 – the log's minutes).
    pub minutes_disputed: i32,
}

/// The buyer disputes a pending or approved time log within 14 days of its end — or of when it was written or last
/// corrected, whichever is later, so a backdated or re-corrected log stays disputable (`410 expired` after; a reported
/// log is the usage report's — its correction is an adjustment, `409`). The provider's desk gets it.
pub async fn dispute(
    conn: &mut PgConnection,
    org: Uuid,
    id: Uuid,
    user: Uuid,
    who: Decider,
    d: &Dispute,
) -> Result<TimeLog, TimeLogError> {
    let reason = d.reason.trim();
    if reason.chars().count() < 20 || reason.chars().count() > 2000 {
        return Err(invalid(
            "reason",
            "out_of_range",
            "say why in 20–2 000 characters",
        ));
    }
    let (status, window_from, minutes) = lock_for_customer(conn, org, id, who).await?;
    if !(1..=minutes).contains(&d.minutes_disputed) {
        return Err(invalid(
            "minutes_disputed",
            "out_of_range",
            "between 1 and the log's minutes",
        ));
    }
    if !matches!(status.as_str(), "pending" | "approved") {
        return Err(TimeLogError::AlreadyDecided(status));
    }
    if OffsetDateTime::now_utc() - window_from > time::Duration::days(DISPUTE_WINDOW_DAYS) {
        return Err(TimeLogError::Expired);
    }
    sqlx::query(
        "UPDATE human_time_entries SET status = 'disputed', dispute_reason = $3, minutes_disputed = $4, \
           disputed_at = now(), disputed_by = $5 WHERE id = $2 AND org_id = $1",
    )
    .bind(org)
    .bind(id)
    .bind(reason)
    .bind(d.minutes_disputed)
    .bind(user)
    .execute(&mut *conn)
    .await?;
    get(conn, Side::Customer(org), id).await
}

/// `POST …/time-logs` — a log of the caller's own time, or (with `provider.engagements.write`) of a person of
/// the provider.
#[derive(Debug, Clone, Deserialize, Serialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct NewLog {
    /// The person's slug (default: the caller's person).
    #[serde(default)]
    pub person: Option<String>,
    /// From.
    #[serde(with = "time::serde::rfc3339")]
    #[schema(value_type = String, format = DateTime)]
    pub started_at: OffsetDateTime,
    /// To (after `started_at`, at most 16 hours later, not in the future).
    #[serde(with = "time::serde::rfc3339")]
    #[schema(value_type = String, format = DateTime)]
    pub ended_at: OffsetDateTime,
    /// What was done (1–2 000 characters).
    pub description: String,
    /// A task or ticket reference.
    #[serde(default)]
    pub task_ref: Option<String>,
    /// Evidence links (at most 10 https URLs).
    #[serde(default)]
    pub evidence: Vec<String>,
    /// `manual` (default) | `portal_timer` (the portal's timer posts the start and the stop at once).
    #[serde(default)]
    pub logged_via: Option<String>,
}

fn check_span(start: OffsetDateTime, end: OffsetDateTime) -> Result<(), TimeLogError> {
    if end - start < time::Duration::minutes(1) {
        return Err(invalid(
            "ended_at",
            "out_of_range",
            "the end comes at least a minute after the start",
        ));
    }
    if end - start > time::Duration::hours(16) {
        return Err(invalid(
            "ended_at",
            "out_of_range",
            "at most 16 hours in one log",
        ));
    }
    if end > OffsetDateTime::now_utc() + time::Duration::minutes(5) {
        return Err(invalid(
            "ended_at",
            "out_of_range",
            "a log never ends in the future",
        ));
    }
    Ok(())
}

fn check_text(
    description: &str,
    task_ref: Option<&String>,
    evidence: &[String],
) -> Result<(), TimeLogError> {
    let d = description.trim();
    if d.is_empty() || d.chars().count() > 2000 {
        return Err(invalid("description", "out_of_range", "1–2 000 characters"));
    }
    if task_ref.is_some_and(|t| t.chars().count() > 200) {
        return Err(invalid("task_ref", "too_long", "at most 200 characters"));
    }
    if evidence.len() > 10
        || evidence
            .iter()
            .any(|u| !u.starts_with("https://") || u.chars().count() > 500)
    {
        return Err(invalid("evidence", "invalid", "at most 10 https links"));
    }
    Ok(())
}

/// What a log on an engagement depends on, for one person.
#[derive(sqlx::FromRow)]
struct OnEngagement {
    org_id: Uuid,
    kind: String,
    state: String,
    direct_source: Option<String>,
    started_at: Option<OffsetDateTime>,
    billing_mode: Option<String>,
    seat: Option<Uuid>,
    seat_role: Option<String>,
    lead: bool,
    assigned: bool,
    member_billing: Option<String>,
    person_live: bool,
    person_name: Option<String>,
}

/// The provider logs time on an engagement for a person who is on it: a human engagement's member, a team's seat,
/// the engagement's lead operator or an operator assigned to one of its instances (`403 not_assigned` otherwise).
/// The kind follows the engagement (data-model `human_time_entries.kind`): a human engagement's hours; on a team
/// the lead's time of a `team_rate` team (it joins the team-hour union) or a `per_member` member's line; anything
/// else is extra human hours. Billing follows the person's engagement membership (`upwork_record` on Upwork).
///
/// # Errors
/// [`TimeLogError`].
#[allow(
    clippy::too_many_lines,
    reason = "one engagement read, then the rules in the order the spec states them"
)]
pub async fn create(
    conn: &mut PgConnection,
    provider: Uuid,
    engagement: Uuid,
    person: Uuid,
    l: &NewLog,
) -> Result<TimeLog, TimeLogError> {
    check_span(l.started_at, l.ended_at)?;
    check_text(&l.description, l.task_ref.as_ref(), &l.evidence)?;
    let source = match l.logged_via.as_deref() {
        None | Some("manual") => "manual",
        Some("portal_timer") => "portal_timer",
        Some(_) => {
            return Err(invalid(
                "logged_via",
                "enum_invalid",
                "manual or portal_timer",
            ));
        }
    };
    let on: OnEngagement = sqlx::query_as(
        "SELECT e.org_id, e.kind::text AS kind, e.state::text AS state, e.direct_source, e.started_at, \
           e.team_billing_mode::text AS billing_mode, \
           (SELECT tm.id FROM team_members tm WHERE tm.team_id = e.team_id AND tm.person_id = $3 \
              AND upper_inf(tm.active_during) LIMIT 1) AS seat, \
           (SELECT tm.role::text FROM team_members tm WHERE tm.team_id = e.team_id AND tm.person_id = $3 \
              AND upper_inf(tm.active_during) LIMIT 1) AS seat_role, \
           e.lead_operator_person_id IS NOT DISTINCT FROM $3 AS lead, \
           EXISTS (SELECT 1 FROM assignments s JOIN agent_instances i ON i.id = s.instance_id \
                    WHERE i.engagement_id = e.id AND s.operator_person_id = $3 AND upper_inf(s.active_during)) AS assigned, \
           (SELECT em.billing FROM engagement_members em WHERE em.engagement_id = e.id AND em.person_id = $3 \
              AND em.ended_at IS NULL ORDER BY em.started_at DESC LIMIT 1) AS member_billing, \
           EXISTS (SELECT 1 FROM people pe WHERE pe.id = $3 AND pe.provider_id = $1 AND pe.archived_at IS NULL) \
             AS person_live, \
           (SELECT pe.display_name FROM people pe WHERE pe.id = $3 AND pe.provider_id = $1) AS person_name \
         FROM engagements e WHERE e.id = $2 AND e.provider_id = $1 AND e.provider_id = ANY (app_provider_ids())",
    )
    .bind(provider)
    .bind(engagement)
    .bind(person)
    .fetch_optional(&mut *conn)
    .await?
    .ok_or(TimeLogError::NotFound)?;
    if !on.person_live {
        return Err(invalid(
            "person",
            "not_found",
            "no such person of this provider (or the person is archived)",
        ));
    }
    if !matches!(on.state.as_str(), "trial" | "active") {
        return Err(TimeLogError::InvalidState(format!(
            "time is logged on a running engagement (it is {})",
            on.state
        )));
    }
    let on_it = match on.kind.as_str() {
        "human" => on.member_billing.is_some(),
        _ => on.seat.is_some() || on.member_billing.is_some() || on.lead || on.assigned,
    };
    if !on_it {
        return Err(TimeLogError::NotAssigned);
    }
    if on.started_at.is_some_and(|s| l.started_at < s) {
        return Err(invalid(
            "started_at",
            "out_of_range",
            "the time starts before the engagement did",
        ));
    }
    let entry_kind = match (
        on.kind.as_str(),
        on.billing_mode.as_deref(),
        on.seat.is_some(),
        on.seat_role.as_deref(),
    ) {
        ("human", ..) => "human_engagement",
        ("team", Some("team_rate"), true, Some("lead")) => "team_lead",
        ("team", Some("per_member"), true, _) => "team_member",
        _ => "extra_operator",
    };
    let billing = if on.member_billing.as_deref() == Some("upwork_record")
        || on.direct_source.as_deref() == Some("upwork")
    {
        "upwork_record"
    } else {
        "pool"
    };
    let evidence: Vec<serde_json::Value> = l
        .evidence
        .iter()
        .map(|u| serde_json::json!({ "kind": "link", "value": u }))
        .collect();
    let id: Uuid = sqlx::query_scalar(
        "INSERT INTO human_time_entries (org_id, provider_id, engagement_id, person_id, kind, started_at, ended_at, \
           description, source, task_ref, evidence, team_member_id, billing, person_name) \
         VALUES ($2, $1, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14) RETURNING id",
    )
    .bind(provider)
    .bind(on.org_id)
    .bind(engagement)
    .bind(person)
    .bind(entry_kind)
    .bind(l.started_at)
    .bind(l.ended_at)
    .bind(l.description.trim())
    .bind(source)
    .bind(&l.task_ref)
    .bind(serde_json::Value::Array(evidence))
    .bind(on.seat)
    .bind(billing)
    .bind(&on.person_name)
    .fetch_one(&mut *conn)
    .await?;
    get(conn, Side::Provider(provider), id).await
}

/// `PATCH …/time-logs/{id}` — the fields to change.
#[derive(Debug, Clone, Deserialize, Serialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct LogPatch {
    /// From.
    #[serde(default, with = "time::serde::rfc3339::option")]
    #[schema(value_type = Option<String>, format = DateTime)]
    pub started_at: Option<OffsetDateTime>,
    /// To.
    #[serde(default, with = "time::serde::rfc3339::option")]
    #[schema(value_type = Option<String>, format = DateTime)]
    pub ended_at: Option<OffsetDateTime>,
    /// What was done.
    #[serde(default)]
    pub description: Option<String>,
    /// A task reference (`""` clears it).
    #[serde(default)]
    pub task_ref: Option<String>,
}

/// `(the person who logged it, the customer org)` of a time log of the provider. It stays editable while
/// pending or disputed — a disputed log is corrected by the provider and goes back to `pending`.
pub async fn author(
    conn: &mut PgConnection,
    provider: Uuid,
    id: Uuid,
) -> Result<(Uuid, Uuid), TimeLogError> {
    sqlx::query_as(
        "SELECT person_id, org_id FROM human_time_entries WHERE id = $2 AND provider_id = $1 \
           AND provider_id = ANY (app_provider_ids())",
    )
    .bind(provider)
    .bind(id)
    .fetch_optional(conn)
    .await?
    .ok_or(TimeLogError::NotFound)
}

/// `(status, start, end, description, task ref, the engagement's start)` of a log being corrected.
type LogForPatch = (
    String,
    OffsetDateTime,
    OffsetDateTime,
    String,
    Option<String>,
    Option<OffsetDateTime>,
);

/// The provider corrects a log until the buyer approved it: a pending log, or a disputed one — whose correction must
/// change its span and may not add minutes (`422 correction_required`). The log is `pending` again with its dispute
/// and any earlier approval cleared, and its 72-hour auto-approval and 14-day dispute window restart from the
/// correction. Returns the log before and after (the dispute stays in the audit row).
///
/// # Errors
/// [`TimeLogError`].
pub async fn patch(
    conn: &mut PgConnection,
    provider: Uuid,
    id: Uuid,
    p: &LogPatch,
) -> Result<(TimeLog, TimeLog), TimeLogError> {
    let before = get(conn, Side::Provider(provider), id).await?;
    let row: Option<LogForPatch> = sqlx::query_as(
        "SELECT h.status, h.started_at, h.ended_at, h.description, h.task_ref, e.started_at \
         FROM human_time_entries h JOIN engagements e ON e.id = h.engagement_id \
         WHERE h.id = $2 AND h.provider_id = $1 AND h.provider_id = ANY (app_provider_ids()) FOR UPDATE OF h",
    )
    .bind(provider)
    .bind(id)
    .fetch_optional(&mut *conn)
    .await?;
    let (status, start0, end0, description0, task_ref0, engagement_start) =
        row.ok_or(TimeLogError::NotFound)?;
    if !matches!(status.as_str(), "pending" | "disputed") {
        return Err(TimeLogError::AlreadyDecided(status));
    }
    let start = p.started_at.unwrap_or(start0);
    let end = p.ended_at.unwrap_or(end0);
    let description = p
        .description
        .clone()
        .unwrap_or_else(|| description0.clone());
    let task_ref = match p.task_ref.as_deref() {
        None => task_ref0.clone(),
        Some("") => None,
        Some(t) => Some(t.to_owned()),
    };
    if (start, end, description.trim(), task_ref.as_deref())
        == (start0, end0, description0.trim(), task_ref0.as_deref())
    {
        return Err(invalid("body", "unchanged", "nothing to correct"));
    }
    if status == "disputed" && ((start, end) == (start0, end0) || end - start > end0 - start0) {
        return Err(invalid(
            "ended_at",
            "correction_required",
            "a disputed log is corrected by changing its span, without adding minutes",
        ));
    }
    check_span(start, end)?;
    check_text(&description, task_ref.as_ref(), &[])?;
    if engagement_start.is_some_and(|s| start < s) {
        return Err(invalid(
            "started_at",
            "out_of_range",
            "the time starts before the engagement did",
        ));
    }
    sqlx::query(
        "UPDATE human_time_entries SET started_at = $3, ended_at = $4, description = $5, task_ref = $6, \
           status = 'pending', dispute_reason = NULL, minutes_disputed = NULL, disputed_at = NULL, disputed_by = NULL, \
           approved_at = NULL, approved_by_user_id = NULL, corrected_at = now(), updated_at = now() \
         WHERE id = $2 AND provider_id = $1",
    )
    .bind(provider)
    .bind(id)
    .bind(start)
    .bind(end)
    .bind(description.trim())
    .bind(&task_ref)
    .execute(&mut *conn)
    .await?;
    let after = get(conn, Side::Provider(provider), id).await?;
    Ok((before, after))
}

/// The week's human summary of an engagement (Monday 00:00 UTC to now).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct HumanSummary {
    /// The week (minutes logged, approved — the buyer's or the auto-approval's —, reported to Ever Now).
    pub week: WeekMinutes,
    /// Pending logs (the buyer has not decided).
    pub pending: i64,
    /// Disputed logs (the provider's desk corrects them).
    pub disputed: i64,
}

/// Minutes of the week.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct WeekMinutes {
    /// Logged.
    pub logged_min: i64,
    /// Approved or reported.
    pub approved_min: i64,
    /// Reported in a usage report.
    pub reported_min: i64,
}

/// The week's minutes of an engagement one side sees.
pub async fn summary(
    conn: &mut PgConnection,
    side: Side,
    engagement: Uuid,
) -> Result<HumanSummary, TimeLogError> {
    let (scope, key) = side.filter("h");
    let r = sqlx::query(sqlx::AssertSqlSafe(format!(
        "/* tenancy: {{scope}} is the side's tenant filter */ \
         SELECT coalesce(sum(m) FILTER (WHERE week), 0)::bigint AS logged, \
                coalesce(sum(m) FILTER (WHERE week AND status IN ('approved','reported')), 0)::bigint AS approved, \
                coalesce(sum(m) FILTER (WHERE week AND status = 'reported'), 0)::bigint AS reported, \
                count(*) FILTER (WHERE status = 'pending') AS pending, \
                count(*) FILTER (WHERE status = 'disputed') AS disputed \
         FROM (SELECT h.status, (extract(epoch FROM h.ended_at - h.started_at) / 60)::bigint AS m, \
                      h.started_at >= date_trunc('week', now() AT TIME ZONE 'UTC') AT TIME ZONE 'UTC' AS week \
               FROM human_time_entries h WHERE {scope} AND h.engagement_id = $2) x"
    )))
    .bind(key)
    .bind(engagement)
    .fetch_one(&mut *conn)
    .await?;
    Ok(HumanSummary {
        week: WeekMinutes {
            logged_min: r.try_get("logged")?,
            approved_min: r.try_get("approved")?,
            reported_min: r.try_get("reported")?,
        },
        pending: r.try_get("pending")?,
        disputed: r.try_get("disputed")?,
    })
}
