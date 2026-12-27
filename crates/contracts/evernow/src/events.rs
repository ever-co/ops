// SPDX-License-Identifier: Apache-2.0
//! The payloads of the Ever Now events a purchase is made of, as Ever Now really sends them (its webhook
//! catalogue; the JSON Schemas and fixtures are copied under `fixtures/events/`, see `SOURCE.md` there for
//! the source commit).
//!
//! What a reader must know about the real shapes:
//!
//! - **`time.slot_won` never names the buyer.** `buyer` is Ever Now's account id; `buyer_handle` is always
//!   `null` at the sale and there is no e-mail. The buyer is named on **`slot.contact_exchange_ready`** (once
//!   the payment was captured), and the contact itself is read back with `GET /v1/seller-workspace/slots/{id}`.
//! - **`seller` is the handle**, the same value as `seller_handle` (not an account id).
//! - **`slot` is a window** `{start, end}` on `time.slot_won` / `_started` / `_ended`, and **the slot id as a
//!   string** on `time.slot_cancelled` and `slot.contact_exchange_ready`. `slot_id` is the id everywhere.
//! - **Minutes:** `pool_minutes` is `null` until Ever Now has minute pools. A fixed-price purchase
//!   carries `block_hours`; any other sale is its window. [`SlotWon::minutes`] reads them in that order.
//! - **The seller fee is not known at the sale** (`price.seller_fee_minor` and `price.net_minor` are `null`): Ever
//!   Now fixes it at settlement.
//!
//! Every struct tolerates fields it does not know: a body written at a later schema version is a strict superset.

use serde::{Deserialize, Serialize};
use time::OffsetDateTime;

use crate::EverOpsLink;

/// `time.slot_won`: a block was sold.
pub const SLOT_WON: &str = "time.slot_won";
/// `time.slot_started`: a purchased block's time has begun.
pub const SLOT_STARTED: &str = "time.slot_started";
/// `time.slot_ended`: a purchased block's time has passed.
pub const SLOT_ENDED: &str = "time.slot_ended";
/// `time.slot_cancelled`: a purchased block will not happen.
pub const SLOT_CANCELLED: &str = "time.slot_cancelled";
/// `slot.contact_exchange_ready`: the payment was captured and the buyer is named to the seller.
pub const CONTACT_EXCHANGE_READY: &str = "slot.contact_exchange_ready";

/// The events a purchase is made of (what the sale import consumes).
pub const SALE_EVENTS: [&str; 5] = [
    SLOT_WON,
    SLOT_STARTED,
    SLOT_ENDED,
    SLOT_CANCELLED,
    CONTACT_EXCHANGE_READY,
];

/// A purchased block: when it starts and when it ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Window {
    /// Start.
    #[serde(with = "time::serde::rfc3339")]
    pub start: OffsetDateTime,
    /// End.
    #[serde(with = "time::serde::rfc3339")]
    pub end: OffsetDateTime,
}

impl Window {
    /// Whole minutes between start and end (0 for a window that does not run forward).
    #[must_use]
    pub fn minutes(&self) -> i64 {
        (self.end - self.start).whole_minutes().max(0)
    }
}

/// What the buyer paid, as Ever Now reports it at the sale. Ever Ops stores it and never computes with it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SalePrice {
    /// The price before the buyer fee.
    pub amount_minor: i64,
    /// The buyer fee as charged.
    #[serde(default)]
    pub buyer_fee_minor: i64,
    /// Amount plus buyer fee.
    #[serde(default)]
    pub total_charge_minor: i64,
    /// `null` at the sale: fixed at settlement.
    #[serde(default)]
    pub seller_fee_minor: Option<i64>,
    /// `null` at the sale.
    #[serde(default)]
    pub net_minor: Option<i64>,
    /// The list price of a fixed-price listing.
    #[serde(default)]
    pub list_price_minor: Option<i64>,
    /// The block discount of a fixed-price purchase.
    #[serde(default)]
    pub discount_bps: Option<i64>,
    /// ISO 4217.
    pub currency: String,
}

/// A team's published member at the sale.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SoldMember {
    /// The member's own handle, when it has a profile.
    #[serde(default)]
    pub handle: Option<String>,
    /// `human` | `agent`.
    pub kind: String,
    /// Agents: operated or automated.
    #[serde(default)]
    pub operated: Option<bool>,
    /// Role in the team.
    #[serde(default)]
    pub role: Option<String>,
}

/// `time.slot_won` (schema v2).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SlotWon {
    /// At least 2.
    pub schema_version: u32,
    /// The sold slot's id: the key of the purchase in Ever Ops.
    pub slot_id: String,
    /// The capture reference (stable across re-deliveries).
    pub sale: String,
    /// `auction` | `buy_now` | `trial`.
    pub sale_type: String,
    /// The seller's handle.
    pub seller_handle: String,
    /// The seller workspace that owns the seller account.
    #[serde(default)]
    pub workspace_id: Option<String>,
    /// The buyer's account id on Ever Now (never a name or an e-mail).
    pub buyer: String,
    /// `human` | `agent` | `team`, when the seller is described.
    #[serde(default)]
    pub kind: Option<String>,
    /// The purchased window.
    pub slot: Window,
    /// The committed start.
    #[serde(with = "time::serde::rfc3339")]
    pub scheduled_start: OffsetDateTime,
    /// `auction_slot` | `operator_slot` | `queue` | `instant`.
    #[serde(default)]
    pub starts_kind: Option<String>,
    /// What was paid.
    pub price: SalePrice,
    /// Hours of a fixed-price purchase.
    #[serde(default)]
    pub block_hours: Option<f64>,
    /// Ever Now's pool id (once minute pools exist).
    #[serde(default)]
    pub pool_id: Option<String>,
    /// The pool's minutes (once minute pools exist).
    #[serde(default)]
    pub pool_minutes: Option<i64>,
    /// Until when the minutes can be used (`null` on a block sale).
    #[serde(default, with = "time::serde::rfc3339::option")]
    pub expires_at: Option<OffsetDateTime>,
    /// The buyer's first purchase from this workspace.
    #[serde(default)]
    pub first_purchase: Option<bool>,
    /// `ever-ops` for a profile Ever Ops operates.
    #[serde(default)]
    pub managed_by: Option<String>,
    /// The profile's link back to Ever Ops (its `ref` is Ever Ops's id of the agent, team or person).
    #[serde(default)]
    pub ever_ops_link: Option<EverOpsLink>,
    /// The team's handle on a team sale.
    #[serde(default)]
    pub team_id: Option<String>,
    /// A team's members at the sale.
    #[serde(default)]
    pub members: Vec<SoldMember>,
    /// `team_rate` | `per_member` on a fixed-price team purchase.
    #[serde(default)]
    pub billing_mode: Option<String>,
    /// The checkout's opaque `ref`: the engagement a "Buy more hours" link named.
    #[serde(default)]
    pub engagement_ref: Option<String>,
}

impl SlotWon {
    /// The minutes this sale bought: the pool's, else the fixed-price block's hours, else the window.
    #[must_use]
    pub fn minutes(&self) -> i64 {
        if let Some(m) = self.pool_minutes.filter(|m| *m > 0) {
            return m;
        }
        if let Some(h) = self.block_hours.filter(|h| h.is_finite() && *h > 0.0) {
            // hours carry at most four decimals: minutes are exact after rounding
            #[allow(
                clippy::cast_possible_truncation,
                reason = "bounded by a block's hours"
            )]
            return (h * 60.0).round() as i64;
        }
        self.slot.minutes()
    }
}

/// `time.slot_started` (schema v1).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SlotStarted {
    /// The slot.
    pub slot_id: String,
    /// The seller's handle.
    pub seller_handle: String,
    /// The buyer's account id.
    pub buyer: String,
    /// The window.
    pub slot: Window,
    /// The workspace.
    #[serde(default)]
    pub workspace_id: Option<String>,
}

/// `time.slot_ended` (schema v2).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SlotEnded {
    /// The slot.
    pub slot_id: String,
    /// The seller's handle.
    pub seller: String,
    /// The buyer's account id.
    pub buyer: String,
    /// The window.
    pub slot: Window,
}

/// `time.slot_cancelled` (schema v2): the buyer cancelled before the start (the whole charge refunded), or the
/// payment's capture was declined (no money moved).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SlotCancelled {
    /// The slot.
    pub slot_id: String,
    /// The seller's handle.
    pub seller: String,
    /// The buyer's account id.
    pub buyer: String,
    /// `buyer_cancelled` | `capture_declined` (absent on an old body: a buyer's cancellation).
    #[serde(default)]
    pub why: Option<String>,
}

impl SlotCancelled {
    /// Why, with the default of a body written before the field existed.
    #[must_use]
    pub fn reason(&self) -> &str {
        self.why.as_deref().unwrap_or("buyer_cancelled")
    }
}

/// `slot.contact_exchange_ready` (schema v2): the capture succeeded; the buyer is named to the seller.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContactExchangeReady {
    /// The slot.
    pub slot_id: String,
    /// The seller's handle.
    pub seller: String,
    /// The buyer's account id.
    pub buyer: String,
    /// The buyer's public handle, when they hold one.
    #[serde(default)]
    pub buyer_handle: Option<String>,
}

/// The buyer's contact as `GET /v1/seller-workspace/slots/{id}` reveals it once the contact is exchanged.
/// `Debug` never shows the address.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BuyerContact {
    /// The buyer's e-mail.
    #[serde(default)]
    pub email: Option<String>,
    /// The buyer's public handle.
    #[serde(default)]
    pub handle: Option<String>,
}

impl std::fmt::Debug for BuyerContact {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BuyerContact")
            .field("email", &self.email.as_ref().map(|_| "<redacted>"))
            .field("handle", &self.handle)
            .finish()
    }
}

/// `GET /v1/seller-workspace/slots/{id}`: one sale as the workspace reads it back (scope `payouts.read`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SoldSlot {
    /// The slot.
    pub slot_id: String,
    /// The seller's handle.
    pub seller_handle: String,
    /// The buyer's account id.
    pub buyer: String,
    /// The slot's status on Ever Now.
    #[serde(default)]
    pub status: Option<String>,
    /// When the contact was exchanged (the payment captured); none before.
    #[serde(default)]
    pub contact_exchanged_at: Option<String>,
    /// The buyer's contact, once exchanged.
    #[serde(default)]
    pub buyer_contact: Option<BuyerContact>,
}

/// One page of `GET /v1/seller-workspace/events?after&limit`: the workspace's events, oldest first, each the
/// same body a delivery carries.
///
/// An item that is not a readable envelope does not fail the page: it is kept in `unreadable`, so the replay
/// records it and moves on instead of asking for the same page for ever.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct EventPage {
    /// The events.
    pub events: Vec<crate::Envelope>,
    /// Items of the page that are not readable envelopes, as Ever Now sent them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unreadable: Vec<serde_json::Value>,
    /// The cursor of the next page (`null` on an empty page: keep the previous cursor).
    pub next_after: Option<String>,
}

impl<'de> Deserialize<'de> for EventPage {
    fn deserialize<D: serde::Deserializer<'de>>(de: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        struct Wire {
            #[serde(default)]
            events: Vec<serde_json::Value>,
            #[serde(default)]
            next_after: Option<String>,
        }
        let wire = Wire::deserialize(de)?;
        let mut page = Self {
            events: Vec::with_capacity(wire.events.len()),
            unreadable: Vec::new(),
            next_after: wire.next_after,
        };
        for item in wire.events {
            match serde_json::from_value::<crate::Envelope>(item.clone()) {
                Ok(event) => page.events.push(event),
                Err(_) => page.unreadable.push(item),
            }
        }
        Ok(page)
    }
}

#[cfg(test)]
mod tests {
    use serde::de::DeserializeOwned;
    use serde_json::Value;

    use super::{ContactExchangeReady, SlotCancelled, SlotEnded, SlotStarted, SlotWon};

    fn read(name: &str) -> Value {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("fixtures/events")
            .join(name);
        let text = std::fs::read_to_string(&path).unwrap_or_default();
        assert!(!text.is_empty(), "fixture {} is missing", path.display());
        serde_json::from_str(&text).unwrap_or(Value::Null)
    }

    fn validator(event: &str) -> jsonschema::Validator {
        let schema = read(&format!("{event}.schema.json"));
        match jsonschema::validator_for(&schema) {
            Ok(v) => v,
            Err(e) => panic!("{event}: the copied schema does not compile: {e}"),
        }
    }

    fn parsed<T: DeserializeOwned>(event: &str, fixture: &str) -> T {
        let body = read(fixture);
        assert!(
            validator(event).is_valid(&body),
            "{fixture} does not validate against Ever Now's {event} schema"
        );
        match serde_json::from_value(body) {
            Ok(v) => v,
            Err(e) => panic!("{fixture}: Ever Ops cannot read Ever Now's own fixture: {e}"),
        }
    }

    #[test]
    fn ever_nows_own_fixtures_read_into_the_typed_payloads() {
        let won: SlotWon = parsed("time.slot_won.v2", "time.slot_won.v2.valid.json");
        assert_eq!(won.slot_id, "01M67GCNZTJFHM4KGQ4H106ZWX");
        assert_eq!(won.seller_handle, "cteam914245000x1");
        assert_eq!(won.buyer, "01M67GCNYG91CFC68S7X0JFTWB");
        assert_eq!(won.kind.as_deref(), Some("team"));
        assert_eq!(won.managed_by.as_deref(), Some("ever-ops"));
        assert_eq!(won.price.amount_minor, 6000);
        assert_eq!(
            won.price.seller_fee_minor, None,
            "the fee is not known at the sale"
        );
        assert_eq!(
            won.ever_ops_link.as_ref().map(|l| l.reference.as_str()),
            Some("team-ref-1")
        );
        // no pool and no block hours: the purchase is its one-hour window
        assert_eq!((won.pool_minutes, won.block_hours), (None, None));
        assert_eq!(won.minutes(), 60);
        assert_eq!(won.members.len(), 1);

        let started: SlotStarted =
            parsed("time.slot_started.v1", "time.slot_started.v1.valid.json");
        assert_eq!(started.slot_id, won.slot_id);
        let ended: SlotEnded = parsed("time.slot_ended.v2", "time.slot_ended.v2.valid.json");
        assert_eq!(ended.slot_id, won.slot_id);
        let ready: ContactExchangeReady = parsed(
            "slot.contact_exchange_ready.v2",
            "slot.contact_exchange_ready.v2.valid.json",
        );
        assert_eq!(ready.buyer_handle.as_deref(), Some("cbuyer11742300x4"));
        let cancelled: SlotCancelled = parsed(
            "time.slot_cancelled.v2",
            "time.slot_cancelled.v2.valid.json",
        );
        assert_eq!(cancelled.reason(), "buyer_cancelled");
        let declined: SlotCancelled = parsed(
            "time.slot_cancelled.v2",
            "time.slot_cancelled.v2.valid-capture-declined.json",
        );
        assert_eq!(declined.reason(), "capture_declined");
    }

    #[test]
    fn the_copied_schemas_refuse_ever_nows_own_invalid_fixtures() {
        // the control: a validator that accepts everything would pass the test above
        let v = validator("time.slot_won.v2");
        for bad in [
            "time.slot_won.v2.invalid-missing-slot-id.json",
            "time.slot_won.v2.invalid-missing-sale.json",
        ] {
            assert!(!v.is_valid(&read(bad)), "{bad} must not validate");
        }
    }

    #[test]
    fn minutes_prefer_the_pool_then_the_block_then_the_window() {
        let mut won: SlotWon = parsed("time.slot_won.v2", "time.slot_won.v2.valid.json");
        won.block_hours = Some(2.5);
        assert_eq!(won.minutes(), 150);
        won.pool_minutes = Some(1200);
        assert_eq!(won.minutes(), 1200);
    }
}
