// SPDX-License-Identifier: Apache-2.0
//! Sales on the fake — what Ever Now sends Ever Ops once a linked profile sells.
//!
//! **The sale events are Ever Now's real ones** (its webhook catalogue): every body this module emits
//! validates against the JSON Schemas copied from `ever-co/now` (`crates/contracts/evernow/fixtures/events`, the
//! tests below load them), so the test double cannot drift from the real thing:
//!
//! - `POST /_console/purchases {handle, hours?, sale_type?, buyer?, buyer_handle?, buyer_email?, engagement_ref?,
//!   starts_in_secs?, capture?}` — a buyer wins a slot (console stand-in); emits **`time.slot_won`** v2. As on
//!   Ever Now, that body names no buyer: `buyer` is an account id, `buyer_handle` is `null`, there is no e-mail.
//!   Unless `capture: false`, the payment is captured at once and **`slot.contact_exchange_ready`** follows.
//! - `POST /_console/slots/{id}/capture | start | end | cancel` — the rest of a slot's life:
//!   `slot.contact_exchange_ready`, **`time.slot_started`**, **`time.slot_ended`**, **`time.slot_cancelled`**
//!   (`cancel` takes `{why?: buyer_cancelled | capture_declined}`).
//! - `GET /v1/seller-workspace/slots[?since]`, `GET …/slots/{id}` (`payouts.read`) — the sale read back;
//!   `buyer_contact {email, handle}` and `buyer_handle` only once the contact is exchanged.
//!
//! **Usage reports and payouts are still the specs' shapes** (Ever Now has no usage-report route yet):
//!
//! - `POST /v1/seller-workspace/usage-reports` (`usage.write`) — the contract's `UsageReport` in; idempotent
//!   per slot, day and revision (a re-post of any accepted revision answers it again, `duplicate: true`); a
//!   higher revision corrects the day; beyond the pool `422 pool_exceeded`; answered `202` with the pool and
//!   the settlement it produced.
//! - `POST /_console/payouts {workspace_id}` — pays every unpaid settlement line of the workspace; emits
//!   **`payout.paid`** with `lines[{slot_id, report_id?, kind, minutes?, amount_minor}]`.
//! - `GET /v1/seller-workspace/payouts[?since]` (`payouts.read`).
//!
//! The settlement arithmetic is the fake's, not Ever Now's (integrations-spec §1.9–§1.10):
//! - a sale settles per accepted report, on the minutes it **newly** draws above the day's high-water mark ×
//!   the slot's hourly price ÷ 60, less Ever Now's 10 % seller fee. A correction downwards is accepted
//!   as a revision but neither frees the pool nor claws back (Ever Now's money-back runs on its own books);
//! - a **trial** settles once, at the sale: the $9 verification fee in full, no fee taken, as a
//!   `trial_fee` line; its minutes settle nothing.
//!
//! Ever Ops never sends a price: a usage report carries minutes only.

use std::collections::BTreeMap;

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use ever_ops_evernow_api::{Envelope, UsageReport};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

use super::{Answer, FakeEverNow, Hook, Items, Problem, body, rfc3339_now, unix_now};

/// A sold slot as the seller workspace reads it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SlotView {
    /// Ever Now's slot id (never an order id).
    pub slot_id: String,
    /// The workspace.
    pub workspace_id: String,
    /// The seller account.
    pub seller: String,
    /// Its handle.
    pub seller_handle: String,
    /// `buy_now` | `auction` | `trial`.
    pub sale_type: String,
    /// The capture reference.
    pub sale: String,
    /// The buyer's account id.
    pub buyer: String,
    /// The buyer's public handle — only once the contact is exchanged.
    pub buyer_handle: Option<String>,
    /// The purchased window.
    pub slot: SlotWindow,
    /// The committed start (the window's).
    pub scheduled_start: String,
    /// The price before the buyer fee.
    pub amount_minor: i64,
    /// `sold` | `started` | `ended` | `cancelled`.
    pub status: String,
    /// When the payment was captured and the contact exchanged.
    pub contact_exchanged_at: Option<String>,
    /// The buyer's contact — only once exchanged.
    pub buyer_contact: Option<ContactView>,
    /// The pool: hours × 60 (trials: up to 240).
    pub pool_minutes: u32,
    /// Minutes drawn: the sum of each day's high-water mark.
    pub used_minutes: u32,
    /// What the buyer paid.
    pub price_paid_minor: i64,
    /// The listing's hourly price at the sale.
    pub hourly_minor: i64,
    /// ISO currency.
    pub currency: String,
    /// The accepted reports (the latest revision per day).
    pub reports: Vec<ReportView>,
    /// Settled to the seller so far (minor units).
    pub settled_minor: i64,
    /// When it sold.
    pub created_at: String,
}

/// A purchased window (RFC 3339).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SlotWindow {
    /// Start.
    pub start: String,
    /// End.
    pub end: String,
}

/// The buyer's contact as the read-back reveals it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContactView {
    /// E-mail.
    pub email: Option<String>,
    /// Handle.
    pub handle: Option<String>,
}

/// One accepted usage-report revision.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReportView {
    /// Ever Now's report id.
    pub report_id: String,
    /// The engagement day.
    pub day: String,
    /// Minutes.
    pub minutes: u32,
    /// Revision.
    pub revision: u32,
}

/// One settlement line of a payout.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PayoutLine {
    /// The slot.
    pub slot_id: String,
    /// The report revision that produced it (`usage` lines).
    pub report_id: Option<String>,
    /// `usage` | `trial_fee`.
    pub kind: String,
    /// Minutes newly drawn by that revision (`usage` lines).
    pub minutes: Option<u32>,
    /// The seller's amount (after Ever Now's fee where one applies).
    pub amount_minor: i64,
}

/// A payout to the workspace's payee.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PayoutView {
    /// Id.
    pub payout_id: String,
    /// The workspace.
    pub workspace_id: String,
    /// Total.
    pub amount_minor: i64,
    /// ISO currency.
    pub currency: String,
    /// What it covers.
    pub lines: Vec<PayoutLine>,
    /// When.
    pub paid_at: String,
}

/// A slot, every accepted revision per day, the days' high-water marks and the unpaid lines.
#[derive(Debug, Clone)]
pub(super) struct Slot {
    view: SlotView,
    /// What the read-back reveals once the contact is exchanged.
    contact: ContactView,
    /// The body of `time.slot_won`, for the events that repeat its facts.
    won: Value,
    /// day → accepted revisions `(revision, minutes, report id)`, oldest first.
    accepted: BTreeMap<String, Vec<(u32, u32, String)>>,
    /// day → the most minutes ever accepted for it (what has been drawn and settled).
    high_water: BTreeMap<String, u32>,
    unpaid: Vec<PayoutLine>,
}

/// Slots by id (part of the fake's state).
pub(super) type Slots = BTreeMap<String, Slot>;

/// Ever Now's seller fee on a sale below $1,000 a month — the fake's settlement arithmetic.
const SELLER_FEE_BPS: i64 = 1_000;
/// The trial verification fee, passed through to the provider in full.
const TRIAL_FEE_MINOR: i64 = 900;

fn settle(minutes: u32, hourly_minor: i64) -> i64 {
    let gross = i64::from(minutes) * hourly_minor / 60;
    gross - gross * SELLER_FEE_BPS / 10_000
}

fn at(rfc3339: &str) -> Option<OffsetDateTime> {
    OffsetDateTime::parse(rfc3339, &Rfc3339).ok()
}

/// Whether `when` is at or after `since` (both RFC 3339; compared as instants, not strings).
fn since_ok(when: &str, since: Option<&str>) -> Answer<bool> {
    let Some(since) = since else {
        return Ok(true);
    };
    let floor = at(since).ok_or_else(|| {
        Problem::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "validation",
            "since is an RFC 3339 instant",
        )
    })?;
    Ok(at(when).is_some_and(|w| w >= floor))
}

/// Records an event of the workspace and delivers it to every subscribed endpoint (signed, retried).
fn emit(s: &FakeEverNow, workspace: &str, kind: &str, data: Value) {
    let (event, hooks) = {
        let mut n = s.lock();
        let id = n.id("evt");
        let event = Envelope {
            id,
            kind: kind.to_owned(),
            timestamp: unix_now(),
            data,
        };
        let Some(w) = n.workspaces.get_mut(workspace) else {
            return;
        };
        w.events.push(event.clone());
        let hooks: Vec<Hook> = w
            .hooks
            .iter()
            .filter(|h| !h.disabled)
            .filter(|h| h.event_types.is_empty() || h.event_types.iter().any(|t| t == kind))
            .cloned()
            .collect();
        (event, hooks)
    };
    for hook in hooks {
        let this = s.clone();
        let event = event.clone();
        tokio::spawn(async move { this.deliver(hook, event).await });
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Purchase {
    handle: String,
    #[serde(default)]
    hours: Option<u32>,
    #[serde(default)]
    sale_type: Option<String>,
    /// The buyer's account id (a returning buyer buys with the same one).
    #[serde(default)]
    buyer: Option<String>,
    #[serde(default)]
    buyer_handle: Option<String>,
    #[serde(default)]
    buyer_email: Option<String>,
    /// The checkout's opaque `ref` (a "Buy more hours" link names the engagement).
    #[serde(default)]
    engagement_ref: Option<String>,
    /// Seconds from now to the slot's start (default one hour).
    #[serde(default)]
    starts_in_secs: Option<i64>,
    /// `false` leaves the payment uncaptured (no `slot.contact_exchange_ready` until `…/capture`).
    #[serde(default)]
    capture: Option<bool>,
}

fn rfc3339(at: OffsetDateTime) -> String {
    at.format(&Rfc3339).unwrap_or_default()
}

/// `engagement_ref` as Ever Now's checkout accepts it: 1–64 characters of `[A-Za-z0-9-]`.
fn ref_ok(r: &str) -> bool {
    (1..=64).contains(&r.len()) && r.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

/// `POST /_console/purchases` — a buyer wins a slot of a listed profile (console stand-in).
#[allow(clippy::too_many_lines)]
pub(super) async fn console_purchase(
    State(s): State<FakeEverNow>,
    raw: axum::body::Bytes,
) -> Answer<Response> {
    let p: Purchase = body(&raw)?;
    let sale_type = p.sale_type.unwrap_or_else(|| "buy_now".to_owned());
    if !["buy_now", "auction", "trial"].contains(&sale_type.as_str()) {
        return Err(Problem::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "validation",
            "sale_type is buy_now, auction or trial",
        ));
    }
    if p.engagement_ref.as_deref().is_some_and(|r| !ref_ok(r)) {
        return Err(Problem::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "validation",
            "ref is 1-64 characters of letters, digits and hyphens",
        ));
    }
    let hours = p.hours.unwrap_or(1).clamp(1, 1_000);
    let trial = sale_type == "trial";
    let (view, won) = {
        let mut n = s.lock();
        let account = n
            .handles
            .get(&p.handle)
            .and_then(|id| n.accounts.get(id))
            .filter(|a| !a.deactivated)
            .cloned()
            .ok_or_else(|| Problem::new(StatusCode::NOT_FOUND, "not_found", "no such handle"))?;
        let hourly = account.listing.price_minor.ok_or_else(|| {
            Problem::new(
                StatusCode::CONFLICT,
                "no_price",
                "the listing has no price yet (set it in the console)",
            )
        })?;
        let (pool, paid) = if trial {
            (hours.saturating_mul(60).min(240), TRIAL_FEE_MINOR)
        } else {
            (hours.saturating_mul(60), i64::from(hours) * hourly)
        };
        let slot_id = n.id("slot");
        let buyer = p
            .buyer
            .clone()
            .unwrap_or_else(|| format!("acct_buyer_{slot_id}"));
        let first_purchase = !n
            .slots
            .values()
            .any(|x| x.view.workspace_id == account.workspace && x.view.buyer == buyer);
        let start =
            OffsetDateTime::now_utc() + time::Duration::seconds(p.starts_in_secs.unwrap_or(3_600));
        let end = start + time::Duration::minutes(i64::from(pool));
        let sale = format!("fake:{slot_id}:capture");
        let view = SlotView {
            slot_id: slot_id.clone(),
            workspace_id: account.workspace.clone(),
            seller: account.id.clone(),
            seller_handle: account.handle.clone(),
            sale_type: sale_type.clone(),
            sale: sale.clone(),
            buyer: buyer.clone(),
            buyer_handle: None,
            slot: SlotWindow {
                start: rfc3339(start),
                end: rfc3339(end),
            },
            scheduled_start: rfc3339(start),
            amount_minor: paid,
            status: "sold".to_owned(),
            contact_exchanged_at: None,
            buyer_contact: None,
            pool_minutes: pool,
            used_minutes: 0,
            price_paid_minor: paid,
            hourly_minor: hourly,
            currency: account.listing.currency.clone(),
            reports: Vec::new(),
            settled_minor: if trial { TRIAL_FEE_MINOR } else { 0 },
            created_at: rfc3339_now(),
        };
        // a trial settles its verification fee once, in full, at the sale
        let unpaid = if trial {
            vec![PayoutLine {
                slot_id: slot_id.clone(),
                report_id: None,
                kind: "trial_fee".to_owned(),
                minutes: None,
                amount_minor: TRIAL_FEE_MINOR,
            }]
        } else {
            Vec::new()
        };
        // the operated facts of the profile, as its owner wrote them: private to the seller's endpoints
        let profile = account.profile.clone().unwrap_or_default();
        let link = profile.ever_ops_link.clone();
        let team = account.kind == "team";
        let members: Vec<Value> = profile
            .members
            .iter()
            .map(|m| {
                json!({ "handle": m.member_handle, "kind": m.member_kind, "operated": m.operated, "role": m.role })
            })
            .collect();
        // the buyer fee (5 %) is the fake's arithmetic; the seller fee is fixed at settlement, so `null` here
        let buyer_fee = paid * 5 / 100;
        let won = json!({
            "schema_version": 2,
            "sale": sale,
            "seller": account.handle,
            "seller_handle": account.handle,
            "buyer": buyer,
            "buyer_handle": null,
            "amount_minor": paid,
            "currency": view.currency,
            "escrow": false,
            "slot": { "start": view.slot.start, "end": view.slot.end },
            "scheduled_start": view.scheduled_start,
            "starts_kind": "queue",
            "slot_id": slot_id,
            "sale_type": sale_type,
            "workspace_id": account.workspace,
            "kind": account.kind,
            "price": {
                "amount_minor": paid, "buyer_fee_minor": buyer_fee, "total_charge_minor": paid + buyer_fee,
                "seller_fee_minor": null, "net_minor": null,
                "list_price_minor": if trial { Value::Null } else { json!(hourly) },
                "discount_bps": if trial { Value::Null } else { json!(0) },
                "currency": view.currency,
            },
            "settlement": "block",
            "block_hours": f64::from(pool) / 60.0,
            "pool_id": null,
            "pool_minutes": null,
            "expires_at": null,
            "first_purchase": first_purchase,
            "managed_by": profile.managed_by,
            "provider_ref": link.as_ref().map(|l| l.provider_ref.clone()),
            "ever_ops_link": link,
            "team_id": if team { json!(account.handle) } else { Value::Null },
            "members": if team { json!(members) } else { json!([]) },
            "billing_mode": account.listing.billing_mode,
            "engagement_ref": p.engagement_ref,
            "trial_application_id": null,
            "risk": null,
        });
        n.slots.insert(
            slot_id,
            Slot {
                view: view.clone(),
                contact: ContactView {
                    email: p.buyer_email.clone(),
                    handle: p.buyer_handle.clone(),
                },
                won: won.clone(),
                accepted: BTreeMap::new(),
                high_water: BTreeMap::new(),
                unpaid,
            },
        );
        (view, won)
    };
    emit(&s, &view.workspace_id, "time.slot_won", won);
    let view = if p.capture.unwrap_or(true) {
        capture(&s, &view.slot_id)?
    } else {
        view
    };
    Ok((StatusCode::CREATED, Json(view)).into_response())
}

/// Captures a slot's payment: the contact is exchanged and `slot.contact_exchange_ready` goes out (once).
fn capture(s: &FakeEverNow, slot_id: &str) -> Answer<SlotView> {
    let (view, data) = {
        let mut n = s.lock();
        let slot = n.slots.get_mut(slot_id).ok_or_else(no_slot)?;
        if slot.view.status == "cancelled" {
            return Err(Problem::new(
                StatusCode::CONFLICT,
                "slot_cancelled",
                "a cancelled slot is not captured",
            ));
        }
        if slot.view.contact_exchanged_at.is_some() {
            return Ok(slot.view.clone());
        }
        slot.view.contact_exchanged_at = Some(rfc3339_now());
        slot.view.buyer_handle = slot.contact.handle.clone();
        slot.view.buyer_contact = Some(slot.contact.clone());
        let v = &slot.view;
        let data = json!({
            "schema_version": 2,
            "slot": v.slot_id,
            "slot_id": v.slot_id,
            "seller": v.seller_handle,
            "buyer": v.buyer,
            "buyer_handle": v.buyer_handle,
            "amount_minor": v.amount_minor,
            "charged_minor": slot.won["price"]["total_charge_minor"],
            "currency": v.currency,
            "escrow": false,
            "slot_window": { "start": v.slot.start, "end": v.slot.end },
        });
        (slot.view.clone(), data)
    };
    emit(s, &view.workspace_id, "slot.contact_exchange_ready", data);
    Ok(view)
}

fn no_slot() -> Problem {
    Problem::new(StatusCode::NOT_FOUND, "slot_not_found", "no such slot")
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct Cancel {
    #[serde(default)]
    why: Option<String>,
}

/// `POST /_console/slots/{id}/{capture|start|end|cancel}` — the rest of a slot's life (console stand-in for Ever
/// Now's own jobs and the buyer's cancel button).
pub(super) async fn console_slot(
    State(s): State<FakeEverNow>,
    Path((id, step)): Path<(String, String)>,
    raw: axum::body::Bytes,
) -> Answer<Json<SlotView>> {
    if step == "capture" {
        return capture(&s, &id).map(Json);
    }
    let cancel: Cancel = if raw.is_empty() {
        Cancel::default()
    } else {
        body(&raw)?
    };
    let (view, kind, data) = {
        let mut n = s.lock();
        let slot = n.slots.get_mut(&id).ok_or_else(no_slot)?;
        let v = &mut slot.view;
        let refuse = |why: &'static str| Problem::new(StatusCode::CONFLICT, "slot_state", why);
        let charged = slot.won["price"]["total_charge_minor"].clone();
        let (kind, data) = match step.as_str() {
            "start" => {
                if v.status != "sold" {
                    return Err(refuse("only a sold slot starts"));
                }
                "started".clone_into(&mut v.status);
                (
                    "time.slot_started",
                    json!({
                        "schema_version": 1, "slot_id": v.slot_id, "sale": v.sale, "seller": v.seller_handle,
                        "seller_handle": v.seller_handle, "buyer": v.buyer,
                        "slot": { "start": v.slot.start, "end": v.slot.end },
                        "scheduled_start": v.scheduled_start, "workspace_id": v.workspace_id,
                        "managed_by": slot.won["managed_by"],
                    }),
                )
            }
            "end" => {
                if v.status == "cancelled" || v.status == "ended" {
                    return Err(refuse("the slot is over already"));
                }
                "ended".clone_into(&mut v.status);
                (
                    "time.slot_ended",
                    json!({
                        "schema_version": 2, "slot_id": v.slot_id, "sale": v.sale,
                        "slot": { "start": v.slot.start, "end": v.slot.end }, "seller": v.seller_handle,
                        "buyer": v.buyer, "charged_minor": charged, "currency": v.currency, "escrow": false,
                        "refusal_closes": v.slot.end,
                    }),
                )
            }
            "cancel" => {
                let why = cancel.why.unwrap_or_else(|| "buyer_cancelled".to_owned());
                if !["buyer_cancelled", "capture_declined"].contains(&why.as_str()) {
                    return Err(Problem::new(
                        StatusCode::UNPROCESSABLE_ENTITY,
                        "validation",
                        "why is buyer_cancelled or capture_declined",
                    ));
                }
                if v.status != "sold" {
                    return Err(refuse("only a slot that has not started is cancelled"));
                }
                "cancelled".clone_into(&mut v.status);
                (
                    "time.slot_cancelled",
                    json!({
                        "schema_version": 2, "slot": v.slot_id, "slot_id": v.slot_id, "seller": v.seller_handle,
                        "buyer": v.buyer, "charged_minor": charged, "currency": v.currency,
                        "outcome": "cancelled", "why": why,
                        "movement_key": format!("fake.{why}|{}", v.sale),
                    }),
                )
            }
            _ => {
                return Err(Problem::new(
                    StatusCode::NOT_FOUND,
                    "not_found",
                    "capture, start, end or cancel",
                ));
            }
        };
        (slot.view.clone(), kind, data)
    };
    emit(&s, &view.workspace_id, kind, data);
    Ok(Json(view))
}

fn ack(slot: &Slot, report_id: &str, revision: u32, duplicate: bool, amount: i64) -> Response {
    let body = json!({
        "report_id": report_id,
        "version": revision,
        "duplicate": duplicate,
        "status": "accepted",
        "pools": [{ "slot_id": slot.view.slot_id, "minutes_left": slot.view.pool_minutes.saturating_sub(slot.view.used_minutes) }],
        "settlement": { "amount_minor": amount, "currency": slot.view.currency },
    });
    (StatusCode::ACCEPTED, Json(body)).into_response()
}

/// `POST /v1/seller-workspace/usage-reports` (`usage.write`).
pub(super) async fn usage_report(
    State(s): State<FakeEverNow>,
    h: HeaderMap,
    raw: axum::body::Bytes,
) -> Answer<Response> {
    let (ws, _) = s.auth(&h, Some("usage.write"))?;
    let r: UsageReport = body(&raw)?;
    if r.revision == 0 {
        return Err(Problem::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "validation",
            "revision starts at 1",
        ));
    }
    let mut n = s.lock();
    let report_id = n.id("rep");
    let slot = n
        .slots
        .get_mut(&r.slot_id)
        .filter(|slot| slot.view.workspace_id == ws)
        .ok_or_else(|| {
            Problem::new(
                StatusCode::NOT_FOUND,
                "not_found",
                "no such slot in this workspace",
            )
        })?;
    let day: &[(u32, u32, String)] = slot.accepted.get(&r.day).map_or(&[], Vec::as_slice);
    // idempotent: any revision already accepted for this day answers again
    if let Some((_, minutes, id)) = day.iter().find(|(rev, _, _)| *rev == r.revision) {
        if *minutes == r.minutes {
            let id = id.clone();
            return Ok(ack(slot, &id, r.revision, true, 0));
        }
        return Err(Problem::new(
            StatusCode::CONFLICT,
            "revision_conflict",
            format!(
                "revision {} of {} was accepted with {minutes} minutes",
                r.revision, r.day
            ),
        ));
    }
    if let Some((latest, _, _)) = day.last()
        && r.revision < *latest
    {
        return Err(Problem::new(
            StatusCode::CONFLICT,
            "stale_revision",
            format!("revision {latest} of {} is newer", r.day),
        ));
    }
    let high = slot.high_water.get(&r.day).copied().unwrap_or(0);
    let newly = r.minutes.saturating_sub(high);
    let used = slot.view.used_minutes.checked_add(newly).ok_or_else(|| {
        Problem::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "validation",
            "minutes out of range",
        )
    })?;
    if used > slot.view.pool_minutes {
        return Err(Problem::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "pool_exceeded",
            format!(
                "{used} minutes exceed the slot's pool of {}",
                slot.view.pool_minutes
            ),
        ));
    }
    slot.accepted.entry(r.day.clone()).or_default().push((
        r.revision,
        r.minutes,
        report_id.clone(),
    ));
    slot.high_water.insert(r.day.clone(), high.max(r.minutes));
    slot.view.used_minutes = used;
    slot.view.reports.retain(|x| x.day != r.day);
    slot.view.reports.push(ReportView {
        report_id: report_id.clone(),
        day: r.day.clone(),
        minutes: r.minutes,
        revision: r.revision,
    });
    // a trial's minutes settle nothing (its fee settled at the sale); a sale settles the newly drawn minutes
    let amount = if slot.view.sale_type == "trial" {
        0
    } else {
        settle(newly, slot.view.hourly_minor)
    };
    if amount > 0 {
        slot.view.settled_minor += amount;
        slot.unpaid.push(PayoutLine {
            slot_id: slot.view.slot_id.clone(),
            report_id: Some(report_id.clone()),
            kind: "usage".to_owned(),
            minutes: Some(newly),
            amount_minor: amount,
        });
    }
    Ok(ack(slot, &report_id, r.revision, false, amount))
}

#[derive(Deserialize)]
pub(super) struct Since {
    #[serde(default)]
    since: Option<String>,
}

/// `GET /v1/seller-workspace/slots[?since]` (`payouts.read`).
pub(super) async fn slots(
    State(s): State<FakeEverNow>,
    h: HeaderMap,
    Query(q): Query<Since>,
) -> Answer<Json<Items<SlotView>>> {
    let (ws, _) = s.auth(&h, Some("payouts.read"))?;
    let n = s.lock();
    let mut items = Vec::new();
    for slot in n.slots.values().filter(|slot| slot.view.workspace_id == ws) {
        if since_ok(&slot.view.created_at, q.since.as_deref())? {
            items.push(slot.view.clone());
        }
    }
    Ok(Json(Items { items }))
}

/// `GET /v1/seller-workspace/slots/{id}` (`payouts.read`).
pub(super) async fn slot(
    State(s): State<FakeEverNow>,
    h: HeaderMap,
    Path(id): Path<String>,
) -> Answer<Json<SlotView>> {
    let (ws, _) = s.auth(&h, Some("payouts.read"))?;
    let n = s.lock();
    n.slots
        .get(&id)
        .filter(|slot| slot.view.workspace_id == ws)
        .map(|slot| Json(slot.view.clone()))
        .ok_or_else(|| {
            Problem::new(
                StatusCode::NOT_FOUND,
                "not_found",
                "no such slot in this workspace",
            )
        })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PayoutRun {
    workspace_id: String,
}

/// `POST /_console/payouts` — pays every unpaid settlement line of a workspace (console stand-in; one
/// currency per payout, as the workspace's listings are priced).
pub(super) async fn console_payout(
    State(s): State<FakeEverNow>,
    raw: axum::body::Bytes,
) -> Answer<Response> {
    let run: PayoutRun = body(&raw)?;
    let payout = {
        let mut n = s.lock();
        if !n.workspaces.contains_key(&run.workspace_id) {
            return Err(Problem::new(
                StatusCode::NOT_FOUND,
                "not_found",
                "no such workspace",
            ));
        }
        let currencies: Vec<String> = n
            .slots
            .values()
            .filter(|slot| slot.view.workspace_id == run.workspace_id && !slot.unpaid.is_empty())
            .map(|slot| slot.view.currency.clone())
            .collect();
        let Some(currency) = currencies.first().cloned() else {
            return Err(Problem::new(
                StatusCode::CONFLICT,
                "nothing_to_pay",
                "no unpaid settlement in this workspace",
            ));
        };
        if currencies.iter().any(|c| *c != currency) {
            return Err(Problem::new(
                StatusCode::UNPROCESSABLE_ENTITY,
                "mixed_currencies",
                "one payout carries one currency",
            ));
        }
        let mut lines = Vec::new();
        for slot in n
            .slots
            .values_mut()
            .filter(|slot| slot.view.workspace_id == run.workspace_id)
        {
            lines.append(&mut slot.unpaid);
        }
        let payout = PayoutView {
            payout_id: n.id("po"),
            workspace_id: run.workspace_id.clone(),
            amount_minor: lines.iter().map(|l| l.amount_minor).sum(),
            currency,
            lines,
            paid_at: rfc3339_now(),
        };
        n.payouts.push(payout.clone());
        payout
    };
    emit(
        &s,
        &payout.workspace_id,
        "payout.paid",
        serde_json::to_value(&payout).unwrap_or_default(),
    );
    Ok((StatusCode::CREATED, Json(payout)).into_response())
}

/// `GET /v1/seller-workspace/payouts[?since]` (`payouts.read`).
pub(super) async fn payouts(
    State(s): State<FakeEverNow>,
    h: HeaderMap,
    Query(q): Query<Since>,
) -> Answer<Json<Items<PayoutView>>> {
    let (ws, _) = s.auth(&h, Some("payouts.read"))?;
    let n = s.lock();
    let mut items = Vec::new();
    for p in n.payouts.iter().filter(|p| p.workspace_id == ws) {
        if since_ok(&p.paid_at, q.since.as_deref())? {
            items.push(p.clone());
        }
    }
    Ok(Json(Items { items }))
}

#[cfg(test)]
mod tests {
    use super::{ref_ok, settle, since_ok};

    #[test]
    fn the_checkout_ref_is_ever_nows_shape() {
        assert!(ref_ok("019b0c5e-7d3a-7c1e-9a44-0d6f0e1b2c3d"));
        assert!(!ref_ok(""));
        assert!(!ref_ok("has space"));
        assert!(!ref_ok(&"x".repeat(65)));
    }

    #[test]
    fn settlement_is_the_minutes_at_the_hourly_price_less_the_seller_fee() {
        // 90 minutes at $29/h = $43.50 gross, $39.15 to the seller
        assert_eq!(settle(90, 2900), 3915);
        assert_eq!(settle(0, 2900), 0);
    }

    #[test]
    fn since_compares_instants_not_strings() {
        // "…:56.5Z" sorts before "…:56Z" as text but is later as an instant
        assert_eq!(
            since_ok("2026-11-02T10:00:56.5Z", Some("2026-11-02T10:00:56Z")).ok(),
            Some(true)
        );
        assert_eq!(
            since_ok("2026-11-02T10:00:55Z", Some("2026-11-02T10:00:56Z")).ok(),
            Some(false)
        );
        assert!(since_ok("2026-11-02T10:00:55Z", Some("yesterday")).is_err());
    }
}
