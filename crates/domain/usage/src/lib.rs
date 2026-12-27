// SPDX-License-Identifier: Apache-2.0
//! Hours and balances (api-spec §5.2, §5.4, §5A.4): what an engagement used and what it has left —
//! **in minutes only**. Ever Ops holds no price and no money for buyers: Ever Now sells the
//! hours, Ever Ops counts them (6-minute increments) and mirrors the pools Ever Now's purchases
//! created. A direct engagement has no pool in Ever Ops: "billed by <provider> outside Ever Ops".
//!
//! Every read runs in the caller's tenant transaction: the engagement is resolved through the
//! side's tenant filter first (`404` otherwise), then its minutes and pools are read under RLS with
//! the engagement's own tenant keys.

use ever_ops_domain_engagements::Side;
use serde::{Deserialize, Serialize};
use sqlx::{PgConnection, Row};
use time::{Date, Duration, OffsetDateTime};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

/// Failures of a usage read.
#[derive(Debug, thiserror::Error)]
pub enum UsageError {
    /// Not in the caller's scope.
    #[error("not found")]
    NotFound,
    /// A parameter is invalid (`field`, `code`, message).
    #[error("invalid {0}: {2}")]
    Invalid(&'static str, &'static str, String),
    /// Database failure.
    #[error(transparent)]
    Db(#[from] sqlx::Error),
}

/// `?from&to&group`.
#[derive(Debug, Default, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct HoursQuery {
    /// First billing day (`YYYY-MM-DD`, UTC; default: 30 days ago).
    pub from: Option<String>,
    /// Last billing day (default: today; at most 366 days after `from`).
    pub to: Option<String>,
}

/// Minutes of one billing day.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct DayMinutes {
    /// The UTC billing day.
    pub day: String,
    /// Billable minutes (6-minute increments).
    pub minutes: i64,
}

/// Minutes of one instance over the range.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct InstanceMinutes {
    /// The instance.
    pub instance_id: Uuid,
    /// Billable minutes.
    pub minutes: i64,
}

/// An engagement's hours over a range.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct EngagementHours {
    /// The engagement.
    pub engagement_id: Uuid,
    /// `instance_minutes` | `team_minutes` (Billed as a team) | `member_minutes` (Billed per member) |
    /// `human_minutes`.
    pub unit: String,
    /// First day.
    pub from: String,
    /// Last day.
    pub to: String,
    /// The range's total.
    pub total_min: i64,
    /// Per billing day.
    pub days: Vec<DayMinutes>,
    /// Per instance (agent engagements and team members that are agents).
    pub by_instance: Vec<InstanceMinutes>,
}

const FMT: &[time::format_description::FormatItem<'static>] =
    time::macros::format_description!("[year]-[month]-[day]");

fn day(field: &'static str, v: Option<&str>, default: Date) -> Result<Date, UsageError> {
    match v {
        None => Ok(default),
        Some(s) => Date::parse(s, FMT).map_err(|_| {
            UsageError::Invalid(
                field,
                "enum_invalid",
                format!("{field} is a date: YYYY-MM-DD"),
            )
        }),
    }
}

/// The engagement as one side sees it: `(kind, team billing mode, channel, org, provider, provider
/// name, Ever Now profile URL)`.
#[allow(clippy::type_complexity)]
async fn engagement(
    conn: &mut PgConnection,
    side: Side,
    id: Uuid,
) -> Result<
    (
        String,
        Option<String>,
        String,
        Uuid,
        Uuid,
        String,
        Option<String>,
    ),
    UsageError,
> {
    let (scope, key) = side.filter("e");
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "/* tenancy: {{scope}} is the side's tenant filter */ \
         SELECT e.kind::text AS kind, e.team_billing_mode::text AS mode, e.channel::text AS channel, e.org_id, \
                e.provider_id, pt.provider_name, l.profile_url \
         FROM engagements e LEFT JOIN LATERAL engagement_parties(e.id) pt ON true \
         LEFT JOIN ever_now_profile_links l ON l.id = e.ever_now_profile_link_id AND l.archived_at IS NULL \
         WHERE {scope} AND e.id = $2"
    )))
    .bind(key)
    .bind(id)
    .fetch_optional(conn)
    .await?
    .ok_or(UsageError::NotFound)?;
    Ok((
        row.try_get("kind")?,
        row.try_get("mode")?,
        row.try_get("channel")?,
        row.try_get("org_id")?,
        row.try_get("provider_id")?,
        row.try_get::<Option<String>, _>("provider_name")?
            .unwrap_or_default(),
        row.try_get("profile_url")?,
    ))
}

fn unit_of(kind: &str, mode: Option<&str>) -> &'static str {
    match (kind, mode) {
        ("human", _) => "human_minutes",
        ("team", Some("per_member")) => "member_minutes",
        ("team", _) => "team_minutes",
        _ => "instance_minutes",
    }
}

/// An engagement's hours (`GET …/engagements/{id}/hours`).
///
/// # Errors
/// Not the caller's engagement, a bad range, or the database.
pub async fn hours(
    conn: &mut PgConnection,
    side: Side,
    id: Uuid,
    q: &HoursQuery,
) -> Result<EngagementHours, UsageError> {
    let (kind, mode, _, org, provider, _, _) = engagement(conn, side, id).await?;
    let today = OffsetDateTime::now_utc().date();
    let to = day("to", q.to.as_deref(), today)?;
    let from = day("from", q.from.as_deref(), to - Duration::days(30))?;
    if from > to || to - from > Duration::days(366) {
        return Err(UsageError::Invalid(
            "from",
            "out_of_range",
            "from ≤ to, at most 366 days".to_owned(),
        ));
    }
    let days: Vec<(Date, i64)> = sqlx::query_as(
        "/* tenancy: the engagement was resolved in scope; the view reads its tables under RLS */ \
         SELECT billing_day, sum(minutes)::bigint FROM engagement_day_minutes \
         WHERE engagement_id = $1 AND billing_day BETWEEN $2 AND $3 GROUP BY 1 ORDER BY 1",
    )
    .bind(id)
    .bind(from)
    .bind(to)
    .fetch_all(&mut *conn)
    .await?;
    let by_instance: Vec<(Uuid, i64)> = sqlx::query_as(
        "SELECT bm.instance_id, sum(bm.billable_minutes)::bigint FROM billable_minutes bm \
         JOIN agent_instances i ON i.id = bm.instance_id \
         WHERE i.engagement_id = $1 AND bm.org_id = $4 AND bm.provider_id = $5 AND bm.is_current \
           AND bm.billing_day BETWEEN $2 AND $3 GROUP BY 1 ORDER BY 1",
    )
    .bind(id)
    .bind(from)
    .bind(to)
    .bind(org)
    .bind(provider)
    .fetch_all(&mut *conn)
    .await?;
    let fmt = |d: Date| d.format(FMT).unwrap_or_default();
    Ok(EngagementHours {
        engagement_id: id,
        unit: unit_of(&kind, mode.as_deref()).to_owned(),
        from: fmt(from),
        to: fmt(to),
        total_min: days.iter().map(|(_, m)| m).sum(),
        days: days
            .into_iter()
            .map(|(d, minutes)| DayMinutes {
                day: fmt(d),
                minutes,
            })
            .collect(),
        by_instance: by_instance
            .into_iter()
            .map(|(instance_id, minutes)| InstanceMinutes {
                instance_id,
                minutes,
            })
            .collect(),
    })
}

/// One minute pool (no money: what Ever Now charged stays Ever Now's).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct PoolView {
    /// Id.
    pub id: Uuid,
    /// `trial` | `ever_now_slot` | `staff_credit` | `everworks_postpaid` | `direct`.
    pub kind: String,
    /// `pending` | `active` | `refunding` | `disputed` | `exhausted` | `expired` | …
    pub status: String,
    /// `organization` | `engagement` | `instance`.
    pub scope: String,
    /// Minutes bought or granted (absent for postpaid / direct pools).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub minutes_total: Option<i32>,
    /// Minutes left.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub minutes_remaining: Option<i32>,
    /// Minutes refunded (Ever Now's money-back, mirrored).
    pub minutes_refunded: i32,
    /// Minutes that expired.
    pub minutes_expired: i32,
    /// When it was bought (Ever Now's).
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(with = "time::serde::rfc3339::option")]
    #[schema(value_type = Option<String>, format = DateTime)]
    pub purchased_at: Option<OffsetDateTime>,
    /// Until when it can be used (Ever Now's `expires_at`, mirrored).
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(with = "time::serde::rfc3339::option")]
    #[schema(value_type = Option<String>, format = DateTime)]
    pub expires_at: Option<OffsetDateTime>,
    /// The customer's first block at this provider.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub first_purchase: Option<bool>,
    /// Ever Now's slot id (purchases in).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ever_now_slot_id: Option<String>,
}

/// `HoursBalance` (api-spec §5.2): the engagement's minute pools.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct HoursBalance {
    /// The engagement.
    pub engagement_id: Uuid,
    /// `ever_now` | `ever_works` | `direct`.
    pub channel: String,
    /// Minutes bought or granted (absent when nothing is counted in Ever Ops).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub purchased_min: Option<i64>,
    /// Minutes drawn.
    pub used_min: i64,
    /// Minutes refunded.
    pub refunded_min: i64,
    /// Minutes expired.
    pub expired_min: i64,
    /// Minutes left (absent for a direct engagement: billed outside Ever Ops).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub remaining_min: Option<i64>,
    /// The pools.
    pub pools: Vec<PoolView>,
    /// Where to buy more: the profile on Ever Now (Ever Now engagements).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub buy_more_url: Option<String>,
    /// "billed by <provider> outside Ever Ops" (direct engagements).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// An engagement's balance (`GET …/engagements/{id}/balance`).
///
/// # Errors
/// Not the caller's engagement, or the database.
pub async fn balance(
    conn: &mut PgConnection,
    side: Side,
    id: Uuid,
) -> Result<HoursBalance, UsageError> {
    let (_, _, channel, org, provider, provider_name, profile_url) =
        engagement(conn, side, id).await?;
    let rows = sqlx::query(
        "SELECT id, kind::text AS kind, status::text AS status, scope::text AS scope, minutes_total, minutes_remaining, \
           minutes_refunded, minutes_expired, minutes_revoked, purchased_at, valid_until, first_purchase, ever_now_slot_id \
         FROM entitlement_pools WHERE org_id = $2 AND provider_id = $3 \
           AND (engagement_id = $1 OR scope = 'organization' \
                OR instance_id IN (SELECT id FROM agent_instances WHERE engagement_id = $1 AND org_id = $2)) \
         ORDER BY coalesce(purchased_at, valid_from), id",
    )
    .bind(id)
    .bind(org)
    .bind(provider)
    .fetch_all(&mut *conn)
    .await?;
    let mut pools = Vec::with_capacity(rows.len());
    let (mut purchased, mut used, mut refunded, mut expired, mut remaining) =
        (0_i64, 0_i64, 0, 0, 0);
    let mut counted = false;
    for r in &rows {
        let total: Option<i32> = r.try_get("minutes_total")?;
        let left: Option<i32> = r.try_get("minutes_remaining")?;
        let refund: i32 = r.try_get("minutes_refunded")?;
        let expire: i32 = r.try_get("minutes_expired")?;
        let revoke: i32 = r.try_get("minutes_revoked")?;
        if let (Some(t), Some(l)) = (total, left) {
            counted = true;
            purchased += i64::from(t);
            remaining += i64::from(l);
            used += i64::from(t - l - refund - expire - revoke);
        }
        refunded += i64::from(refund);
        expired += i64::from(expire);
        pools.push(PoolView {
            id: r.try_get("id")?,
            kind: r.try_get("kind")?,
            status: r.try_get("status")?,
            scope: r.try_get("scope")?,
            minutes_total: total,
            minutes_remaining: left,
            minutes_refunded: refund,
            minutes_expired: expire,
            purchased_at: r.try_get("purchased_at")?,
            expires_at: r.try_get("valid_until")?,
            first_purchase: r.try_get("first_purchase")?,
            ever_now_slot_id: r.try_get("ever_now_slot_id")?,
        });
    }
    let direct = channel == "direct";
    if direct || !counted {
        // Nothing counted in pools: what was used is what the meter billed.
        let all: Option<i64> = sqlx::query_scalar(
            "/* tenancy: the engagement was resolved in scope; the view reads its tables under RLS */ \
             SELECT sum(minutes)::bigint FROM engagement_day_minutes WHERE engagement_id = $1",
        )
        .bind(id)
        .fetch_one(&mut *conn)
        .await?;
        used = all.unwrap_or(0);
    }
    Ok(HoursBalance {
        engagement_id: id,
        purchased_min: counted.then_some(purchased),
        used_min: used,
        refunded_min: refunded,
        expired_min: expired,
        remaining_min: (counted && !direct).then_some(remaining),
        pools,
        buy_more_url: if channel == "ever_now" {
            profile_url
        } else {
            None
        },
        note: direct.then(|| format!("billed by {provider_name} outside Ever Ops")),
        channel,
    })
}
