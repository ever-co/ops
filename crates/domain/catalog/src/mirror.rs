// SPDX-License-Identifier: Apache-2.0
//! The **read-only** mirror of a profile's Ever Now listing (catalogue-spec §1 "Price mirror"; api-spec
//! §5A.2 `…/prices`, served at `…/price-mirror`): the newest `ever_now_price_mirror` row through the view
//! `ever_now_listing_current`. Every value carries its provenance — `source: "ever_now"`, Ever Now's
//! listing revision and the time Ever Ops read it — and nothing in Ever Ops writes it (the Ever Now sync
//! does, worker only, append-only). No team price floor.

use serde::Serialize;
use serde_json::Value;
use sqlx::{PgConnection, Row};
use time::OffsetDateTime;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::CatalogError;

/// An amount as Ever Now listed it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct ListedAmount {
    /// Minor units.
    pub amount_minor: i64,
    /// ISO currency.
    pub currency: String,
    /// `operated agent-hour` | `agent-hour` | `team-hour` | `member-hour` | `hour`.
    pub unit: String,
}

/// A team member's mirrored rate (per-member teams).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct MemberListed {
    /// `team_members.id`.
    pub member_id: String,
    /// The member's listed hourly amount.
    pub amount: ListedAmount,
}

/// One block offer as the provider set it in Ever Now.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct BlockOffer {
    /// Hours in the block.
    pub hours: i64,
    /// The discount in basis points.
    pub discount_bps: i64,
}

/// Where a mirrored value was read (a closed set: the no-commerce gate exempts only objects whose
/// `source` is pinned to these channels).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum MirrorSource {
    /// Ever Now's seller-workspace listing.
    EverNow,
}

impl MirrorSource {
    fn parse(s: &str) -> Result<Self, sqlx::Error> {
        match s {
            "ever_now" => Ok(Self::EverNow),
            other => Err(sqlx::Error::Decode(
                format!("mirror source `{other}` is not a mirror channel").into(),
            )),
        }
    }
}

/// The mirrored Ever Now listing of one profile — everything inside carries this object's
/// `source` and `read_at`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct ListingMirror {
    /// Always `ever_now`: Ever Ops never shows a price it did not read from Ever Now.
    pub source: MirrorSource,
    /// Ever Now's listing revision.
    pub source_version: String,
    /// When Ever Ops read it.
    #[serde(with = "time::serde::rfc3339")]
    #[schema(value_type = String, format = DateTime)]
    pub read_at: OffsetDateTime,
    /// The hourly listing (agents, humans).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hourly: Option<ListedAmount>,
    /// Teams: `per_member` | `team_rate` as listed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub billing_mode: Option<String>,
    /// Teams billed as a team: the team rate.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub team_rate: Option<ListedAmount>,
    /// Teams billed per member: each member's rate.
    pub member_rates: Vec<MemberListed>,
    /// Block offers.
    pub block_discounts: Vec<BlockOffer>,
    /// Trial slot size (minutes ≤ 240), when offered.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub trial_minutes: Option<i64>,
    /// The next slot as Ever Now shows it.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(value_type = Option<String>, format = DateTime)]
    pub next_slot_at: Option<String>,
}

/// `subject_kind` of the mirror for a catalogue kind (`agent` → `agent_profile`).
#[must_use]
pub fn mirror_kind(kind: &str) -> &'static str {
    match kind {
        "agent" => "agent_profile",
        "team" => "team",
        _ => "person",
    }
}

/// The current mirrored listing of a subject in the caller's scope (`None` = not listed / not read yet).
pub async fn current(
    conn: &mut PgConnection,
    kind: &str,
    subject: Uuid,
) -> Result<Option<ListingMirror>, CatalogError> {
    let row = sqlx::query(
        "SELECT hourly_minor, team_billing_mode::text AS mode, team_hourly_minor, member_rates, block_offers, trial_slot, \
                next_slot_at, currency::text AS currency, source, source_version, read_at \
         FROM ever_now_listing_current \
         WHERE subject_kind = $1::subject_kind AND subject_ref = $2 AND provider_id = ANY (app_provider_ids())",
    )
    .bind(mirror_kind(kind))
    .bind(subject)
    .fetch_optional(conn)
    .await?;
    let Some(r) = row else {
        return Ok(None);
    };
    let currency: String = r.try_get("currency")?;
    let currency = currency.trim().to_owned();
    let unit = match kind {
        "agent" => "operated agent-hour",
        "team" => "team-hour",
        _ => "hour",
    };
    let amount = |minor: Option<i64>, unit: &str| {
        minor.map(|amount_minor| ListedAmount {
            amount_minor,
            currency: currency.clone(),
            unit: unit.to_owned(),
        })
    };
    let rates: Value = r.try_get("member_rates")?;
    let member_rates = rates
        .as_object()
        .map(|m| {
            m.iter()
                .filter_map(|(id, v)| {
                    v.as_i64().map(|minor| MemberListed {
                        member_id: id.clone(),
                        amount: ListedAmount {
                            amount_minor: minor,
                            currency: currency.clone(),
                            unit: "member-hour".to_owned(),
                        },
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    let offers: Value = r.try_get("block_offers")?;
    let block_discounts = offers
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|o| {
                    Some(BlockOffer {
                        hours: o.get("hours")?.as_i64()?,
                        discount_bps: o.get("discount_bps")?.as_i64()?,
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    let trial: Option<Value> = r.try_get("trial_slot")?;
    let next: Option<OffsetDateTime> = r.try_get("next_slot_at")?;
    Ok(Some(ListingMirror {
        source: MirrorSource::parse(&r.try_get::<String, _>("source")?)?,
        source_version: r.try_get("source_version")?,
        read_at: r.try_get("read_at")?,
        hourly: amount(r.try_get("hourly_minor")?, unit),
        billing_mode: r.try_get("mode")?,
        team_rate: amount(r.try_get("team_hourly_minor")?, "team-hour"),
        member_rates,
        block_discounts,
        trial_minutes: trial
            .as_ref()
            .and_then(|t| t.get("minutes"))
            .and_then(Value::as_i64),
        next_slot_at: next.and_then(|t| {
            t.format(&time::format_description::well_known::Rfc3339)
                .ok()
        }),
    }))
}
