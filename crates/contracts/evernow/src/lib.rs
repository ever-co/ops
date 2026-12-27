// SPDX-License-Identifier: Apache-2.0
//! The Ever Now contract (tier T1): what Ever Ops calls on Ever Now and what Ever Now sends back.
//!
//! Ever Now is the commerce master; Ever Ops is the operations master with no commerce (Now-vs-Ops).
//! The seams:
//!
//! - **Seller workspace + listing API** (`/v1/seller-workspace`):
//!   [`SellerWorkspaceApi`] — the workspace read, accounts
//!   (one handle each), the profile (operational facts: kind, badges, members, the Ever Ops link,
//!   skills / experience / track record), pause, webhooks, and the **read-back** of the listing
//!   (price, block discounts, billing mode, member rates, trial slot, next slot) that Ever Ops mirrors
//!   with `read_at`. **Ever Ops never writes a listing** in this contract: no method sends a price.
//! - **Webhooks in** (Ever Now's webhook catalogue): the envelope `{id, type, timestamp, data}`,
//!   signed with Standard Webhooks ([`webhook`]); event names are Ever Now's real ones.
//! - **Usage reports out**: [`SellerWorkspace::post_usage_report`].
//!
//! The shapes follow Ever Now's specs.

pub mod events;
pub mod listed;
pub mod webhook;

use std::collections::BTreeMap;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};

/// Ever Now's webhook event names Ever Ops consumes (the names of Ever Now's webhook catalogue).
/// Anything else is stored as `ignored`.
pub const CONSUMED_EVENTS: [&str; 16] = [
    events::SLOT_WON,
    events::SLOT_STARTED,
    events::SLOT_ENDED,
    events::SLOT_CANCELLED,
    events::CONTACT_EXCHANGE_READY,
    "escrow.disputed",
    "escrow.resolved",
    "money.refund_started",
    "money.refund_settled",
    "money.refund_failed",
    "trial.applied",
    "trial.approved",
    "listing.updated",
    "payout.paid",
    "feedback.revealed",
    "escrow.released",
];

/// One day of used minutes against one sold slot's minute pool.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsageReport {
    /// Ever Now's slot id (never an order id).
    pub slot_id: String,
    /// The engagement day (`YYYY-MM-DD` in the customer's billing zone).
    pub day: String,
    /// Used minutes, rounded to the nearest 6 per instance per day.
    pub minutes: u32,
    /// Revision (1 = first report; corrections increment it).
    pub revision: u32,
}

/// Ever Now's acknowledgement.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsageAck {
    /// Ever Now's report id.
    pub report_id: String,
    /// Whether this exact revision had already been accepted (an idempotent re-post).
    pub duplicate: bool,
}

/// Contract errors.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum EverNowError {
    /// The report draws more minutes than the pool holds, or names an unknown slot.
    #[error("usage report rejected: {0}")]
    Rejected(String),
    /// Ever Now refused the request (a 4xx with a problem code): never retried as is.
    #[error("Ever Now refused ({status} {code}): {detail}")]
    Refused {
        /// HTTP status.
        status: u16,
        /// The problem's `code` (`handle_taken`, `seller_kind_mismatch`, `missing_scope` …).
        code: String,
        /// The problem's text.
        detail: String,
    },
    /// Transport or server failure (retry with backoff).
    #[error("Ever Now unavailable: {0}")]
    Unavailable(String),
}

impl EverNowError {
    /// The refusal code, if Ever Now refused.
    #[must_use]
    pub fn code(&self) -> Option<&str> {
        match self {
            Self::Refused { code, .. } => Some(code),
            _ => None,
        }
    }
}

/// Ever Now's seller-workspace usage-report API as Ever Ops uses it.
#[async_trait]
pub trait SellerWorkspace: Send + Sync {
    /// Posts one usage report revision (idempotent per slot, day and revision).
    async fn post_usage_report(&self, report: UsageReport) -> Result<UsageAck, EverNowError>;
}

// ── the seller workspace and its accounts ─────────────────────────────────────────────────────────

/// `GET /v1/seller-workspace`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Workspace {
    /// The workspace id (Ever Ops's `providers.ever_now_workspace_ref`).
    pub id: String,
    /// Name.
    pub name: String,
    /// Accounts the workspace holds.
    pub accounts: u32,
    /// Payees attached to the workspace.
    #[serde(default)]
    pub payees: Vec<Payee>,
    /// The calling credential's scopes.
    #[serde(default)]
    pub scopes: Vec<String>,
}

/// A payee attached to a workspace.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Payee {
    /// Id.
    pub id: String,
    /// Label.
    pub label: String,
    /// `own` (the workspace owner, a self-hosted Ever Ops) | `seller_of_record` (hosted Ever Ops).
    pub kind: String,
    /// KYC state.
    pub kyc: String,
}

/// `POST /v1/seller-workspace/accounts` (idempotent on `(workspace, handle)`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewAccount {
    /// The handle (Ever Ops: the slug; `<slug>-<provider>` on a collision).
    pub handle: String,
    /// `human` | `agent` | `team` (write-once).
    pub kind: String,
    /// Display name.
    pub display_name: String,
    /// Ever Ops's link id (an idempotency key reused with another handle is refused).
    pub idempotency_key: String,
}

/// A workspace-owned account (one handle).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Account {
    /// Ever Now's account id.
    pub id: String,
    /// The handle.
    pub handle: String,
    /// `human` | `agent` | `team`.
    pub kind: String,
    /// Display name.
    pub display_name: String,
    /// Paused (no new sales).
    pub paused: bool,
    /// Deactivated (off every public surface; reversible).
    pub deactivated: bool,
    /// The payee its payouts go to.
    #[serde(default)]
    pub payee: Option<String>,
    /// Profile version.
    pub profile_version: u64,
    /// Listing version.
    pub listing_version: u64,
    /// The public profile URL (`https://now.ever.co/@<handle>`).
    pub profile_url: String,
}

/// One account of the workspace as `GET /v1/seller-workspace/accounts` lists it (what both Ever Now and
/// `ever-now-fake` answer; an account nobody gave a handle has none).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountRef {
    /// Ever Now's account id.
    pub id: String,
    /// The handle.
    #[serde(default)]
    pub handle: Option<String>,
    /// `human` | `agent` | `team`.
    pub kind: String,
    /// Paused (no new sales).
    #[serde(default)]
    pub paused: bool,
    /// Deactivated.
    #[serde(default)]
    pub deactivated: bool,
}

/// `PATCH /v1/seller-workspace/accounts/{id}`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountPatch {
    /// Pause / resume new sales.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paused: Option<bool>,
    /// Deactivate / reactivate.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deactivated: Option<bool>,
}

/// `managed_by` of a profile linked to Ever Ops; Ever Now stores and returns it.
pub const MANAGED_BY: &str = "ever-ops";

/// The private link back to Ever Ops: never on a public read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EverOpsLink {
    /// The Ever Ops instance (`https://ops-app.ever.co`, or a self-hosted instance's host).
    pub instance_url: String,
    /// `agent` | `team` | `human`.
    pub kind: String,
    /// Ever Ops's id of the agent / team / person.
    #[serde(rename = "ref")]
    pub reference: String,
    /// Ever Ops's provider id.
    pub provider_ref: String,
}

/// The "operated by {provider}" line of a profile.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OperatedBy {
    /// The provider's name.
    pub name: String,
    /// The provider's site.
    pub url: String,
}

/// One past project (at most 20 per profile).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrackEntry {
    /// Project.
    pub project: String,
    /// Role.
    pub role: String,
    /// The operator.
    #[serde(default)]
    pub operator: Option<String>,
    /// Outcome.
    pub outcome: String,
    /// `YYYY-MM`.
    pub from: String,
    /// `YYYY-MM`, or none while running.
    #[serde(default)]
    pub to: Option<String>,
}

/// A team member, by value (no foreign key across the two systems).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TeamMember {
    /// The member's own handle, when it has a profile.
    #[serde(default)]
    pub member_handle: Option<String>,
    /// Display name.
    pub display_name: String,
    /// Role in the team.
    #[serde(default)]
    pub role: Option<String>,
    /// `human` | `agent`.
    pub member_kind: String,
    /// Agents: `true` operated, `false` automated; humans: none.
    #[serde(default)]
    pub operated: Option<bool>,
    /// The team's lead.
    #[serde(default)]
    pub is_lead: bool,
}

/// A profile link.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProfileLinkOut {
    /// Label.
    pub label: String,
    /// URL.
    pub url: String,
}

/// `PUT /v1/seller-workspace/accounts/{id}/profile`: the operational facts Ever Ops owns (integrations
/// §1.2) plus the profile copy authored in Ever Ops. **No price field exists here.**
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Profile {
    /// "Jolt Crane — Virtual Senior Full Stack Engineer".
    pub display_name: String,
    /// One line.
    #[serde(default)]
    pub tagline: Option<String>,
    /// Bio (generated from the definition + the disclosure, integrations §1.2).
    #[serde(default)]
    pub bio: String,
    /// Tier (`engineer` | `senior` | `lead`) for the board's category.
    #[serde(default)]
    pub tier: Option<String>,
    /// Tags (technologies).
    #[serde(default)]
    pub tags: Vec<String>,
    /// Links (the provider's page of the profile, the provider site, a public repo).
    #[serde(default)]
    pub links: Vec<ProfileLinkOut>,
    /// The avatar.
    #[serde(default)]
    pub avatar_url: Option<String>,
    /// [`MANAGED_BY`] for a linked profile.
    #[serde(default)]
    pub managed_by: Option<String>,
    /// The private link back to Ever Ops.
    #[serde(default)]
    pub ever_ops_link: Option<EverOpsLink>,
    /// Agents: `true` = Automated badge, `false` = Operated (the "Ops" label; public badge key `m`).
    #[serde(default)]
    pub automated: Option<bool>,
    /// "Claude-based coding agent, supervised".
    #[serde(default)]
    pub model_info: Option<String>,
    /// `supervised` | `autonomous`.
    #[serde(default)]
    pub autonomy: Option<String>,
    /// Skills.
    #[serde(default)]
    pub skills: Vec<String>,
    /// Experience summary.
    #[serde(default)]
    pub experience_summary: Option<String>,
    /// Track record.
    #[serde(default)]
    pub track_record: Vec<TrackEntry>,
    /// "operated by {provider}".
    #[serde(default)]
    pub operated_by: Option<OperatedBy>,
    /// What a buyer must bring.
    #[serde(default)]
    pub intake: Option<String>,
    /// Hand-off after a sale (private: shown to the buyer only after settlement).
    #[serde(default)]
    pub access_endpoint: Option<String>,
    /// Hand-off docs.
    #[serde(default)]
    pub access_docs_url: Option<String>,
    /// Hand-off note.
    #[serde(default)]
    pub access_notes: Option<String>,
    /// Teams: the member list.
    #[serde(default)]
    pub members: Vec<TeamMember>,
}

/// A stored profile with its version.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredProfile {
    /// The profile version.
    pub version: u64,
    /// `workspace_api` | `console`.
    pub source: String,
    /// The profile.
    #[serde(flatten)]
    pub profile: Profile,
}

/// A block discount (provider-set in Ever Now).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BlockDiscount {
    /// Block size in hours.
    pub hours: u32,
    /// Discount in basis points.
    pub discount_bps: u32,
}

/// The trial slot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrialSlot {
    /// Offered.
    pub offered: bool,
    /// Size (≤ 240 minutes).
    pub minutes: u32,
    /// The verification fee, passed through to the provider.
    #[serde(default)]
    pub fee_minor: Option<i64>,
}

/// `GET /v1/seller-workspace/accounts/{id}/listing` — the listing as Ever Now holds it (Ever Now is the
/// master; Ever Ops **reads** it into `ever_now_price_mirror` with `read_at` and never writes it back).
/// The price fields follow integrations-spec §1.2 (fixed-price listings).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Listing {
    /// The listing version (Ever Ops's mirror `source_version`).
    pub version: u64,
    /// `console` | `workspace_api` | `engine`.
    pub source: String,
    /// When Ever Now last changed it (RFC 3339).
    pub updated_at: String,
    /// ISO currency.
    pub currency: String,
    /// The hourly list price, in minor units.
    #[serde(default)]
    pub price_minor: Option<i64>,
    /// Block discounts.
    #[serde(default)]
    pub block_discounts: Vec<BlockDiscount>,
    /// Teams: `per_member` | `team_rate`.
    #[serde(default)]
    pub billing_mode: Option<String>,
    /// Teams billed as a team: the team rate, in minor units.
    #[serde(default)]
    pub team_rate_minor: Option<i64>,
    /// Teams billed per member: member handle → hourly rate in minor units.
    #[serde(default)]
    pub member_rates: BTreeMap<String, i64>,
    /// The trial slot.
    #[serde(default)]
    pub trial: Option<TrialSlot>,
    /// The next start a buyer sees (RFC 3339).
    #[serde(default)]
    pub next_slot_at: Option<String>,
    /// Concurrent sales.
    #[serde(default)]
    pub concurrency: Option<u32>,
    /// Paused.
    #[serde(default)]
    pub paused: bool,
}

/// `POST /v1/seller-workspace/webhooks`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewWebhook {
    /// Where Ever Now delivers (`https://ops-hooks.ever.co/v1/webhooks/ever-now/{workspace_id}`).
    pub url: String,
    /// Event types (empty = all).
    #[serde(default)]
    pub event_types: Vec<String>,
}

impl NewWebhook {
    /// The endpoint an Ever Ops instance registers for a workspace: every event Ever Ops consumes (purchases,
    /// the listing read-back, settlements), at Ever Now's latest schema versions.
    #[must_use]
    pub fn for_ever_ops(url: String) -> Self {
        Self {
            url,
            event_types: CONSUMED_EVENTS.iter().map(|e| (*e).to_owned()).collect(),
        }
    }
}

/// A registered endpoint; `secret` (`whsec_…`) is answered once, at creation. `Debug` never shows it.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Webhook {
    /// Id.
    pub id: String,
    /// URL.
    pub url: String,
    /// The signing secret (creation answer only).
    #[serde(default)]
    pub secret: Option<String>,
}

impl std::fmt::Debug for Webhook {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Webhook")
            .field("id", &self.id)
            .field("url", &self.url)
            .field("secret", &self.secret.as_ref().map(|_| "<redacted>"))
            .finish()
    }
}

/// An endpoint as `GET /v1/seller-workspace/webhooks` lists it (never its secret). Ever Now turns an endpoint
/// off by itself after repeated failed deliveries: `disabled_at` says so.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WebhookEndpoint {
    /// Id.
    pub id: String,
    /// URL.
    pub url: String,
    /// The event names it hears.
    #[serde(default)]
    pub event_types: Vec<String>,
    /// When it was turned off (RFC 3339); none while it is live.
    #[serde(default)]
    pub disabled_at: Option<String>,
}

impl WebhookEndpoint {
    /// Whether deliveries still go to it.
    #[must_use]
    pub fn live(&self) -> bool {
        self.disabled_at.is_none()
    }
}

/// The delivered body, the same on a delivery and on the replay (`GET …/events`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Envelope {
    /// The event id (ULID): the dedupe key — the same on every retry, every endpoint and the replay.
    pub id: String,
    /// The event type.
    #[serde(rename = "type")]
    pub kind: String,
    /// When the event was committed: **unix seconds**, as Ever Now sends it (an RFC 3339 string is read too).
    #[serde(deserialize_with = "timestamp_seconds")]
    pub timestamp: i64,
    /// The payload (its version is `data.schema_version`; absent = 1).
    pub data: serde_json::Value,
}

/// The instants an envelope's `timestamp` may name: 2000-01-01 to 2100-01-01, in unix seconds. A value outside
/// (milliseconds or microseconds sent by mistake) is refused here, not stored as a date in the year 50000.
const TIMESTAMP_RANGE: std::ops::RangeInclusive<i64> = 946_684_800..=4_102_444_800;

/// Reads the envelope's `timestamp`: unix seconds (Ever Now), or an RFC 3339 instant.
fn timestamp_seconds<'de, D: serde::Deserializer<'de>>(de: D) -> Result<i64, D::Error> {
    use serde::de::Error as _;
    let seconds = match serde_json::Value::deserialize(de)? {
        serde_json::Value::Number(n) => n
            .as_i64()
            .ok_or_else(|| D::Error::custom("timestamp is not whole unix seconds"))?,
        serde_json::Value::String(s) => {
            time::OffsetDateTime::parse(&s, &time::format_description::well_known::Rfc3339)
                .map(time::OffsetDateTime::unix_timestamp)
                .map_err(|_| D::Error::custom("timestamp is neither unix seconds nor RFC 3339"))?
        }
        _ => {
            return Err(D::Error::custom(
                "timestamp is neither a number nor a string",
            ));
        }
    };
    if TIMESTAMP_RANGE.contains(&seconds) {
        Ok(seconds)
    } else {
        Err(D::Error::custom(
            "timestamp is out of range for unix seconds",
        ))
    }
}

/// `listing.updated` v1 data: the full listing as held, never a diff.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ListingUpdated {
    /// 1.
    pub schema_version: u32,
    /// Ever Now's account id.
    pub seller: String,
    /// The handle.
    pub seller_handle: String,
    /// The workspace.
    #[serde(default)]
    pub workspace_id: Option<String>,
    /// The listing.
    pub listing: Listing,
    /// Changed attributes.
    #[serde(default)]
    pub changed: Vec<String>,
    /// `console` | `workspace_api` | `engine`.
    pub source: String,
    /// The listing version.
    pub version: u64,
    /// RFC 3339.
    pub updated_at: String,
}

/// Ever Now's seller-workspace API, as Ever Ops calls it with one workspace credential.
/// Note what is absent: no listing write — "List on Ever Now" pushes operational facts only, and
/// every price is entered in Ever Now's console and read back.
#[async_trait]
pub trait SellerWorkspaceApi: Send + Sync {
    /// The workspace the credential acts for.
    async fn workspace(&self) -> Result<Workspace, EverNowError>;
    /// Creates an account (idempotent on `(workspace, handle)`).
    async fn create_account(&self, account: &NewAccount) -> Result<Account, EverNowError>;
    /// One account.
    async fn account(&self, id: &str) -> Result<Account, EverNowError>;
    /// Every account of the workspace (all pages).
    async fn accounts(&self) -> Result<Vec<AccountRef>, EverNowError>;
    /// Writes the profile (returns the new profile version; unchanged bytes keep it).
    async fn put_profile(&self, id: &str, profile: &Profile)
    -> Result<StoredProfile, EverNowError>;
    /// Pauses / resumes / deactivates.
    async fn patch_account(&self, id: &str, patch: &AccountPatch) -> Result<Account, EverNowError>;
    /// The listing as Ever Now holds it.
    async fn listing(&self, id: &str) -> Result<Listing, EverNowError>;
    /// The listing's price facts in Ever Now's real shape (the read-back Ever Ops mirrors; read only).
    async fn listed(&self, id: &str) -> Result<listed::ListedFacts, EverNowError>;
    /// Registers a workspace webhook endpoint (the secret is answered once).
    async fn register_webhook(&self, webhook: &NewWebhook) -> Result<Webhook, EverNowError>;
    /// Stops deliveries to an endpoint (disabled, never deleted).
    async fn disable_webhook(&self, id: &str) -> Result<(), EverNowError>;
    /// The workspace's endpoints, live and disabled (`GET /webhooks`; needs `webhooks.write`).
    async fn webhooks(&self) -> Result<Vec<WebhookEndpoint>, EverNowError>;
    /// The workspace's events after a cursor, oldest first (`GET /events?after&limit`): the catch-up of what a
    /// delivery may have missed. Each item is the body a delivery carries, with the same `id`.
    async fn events(
        &self,
        after: Option<&str>,
        limit: u32,
    ) -> Result<events::EventPage, EverNowError>;
    /// One sale read back (`GET /slots/{id}`), with the buyer's contact once it is exchanged.
    async fn slot(&self, id: &str) -> Result<events::SoldSlot, EverNowError>;
}

#[cfg(test)]
mod tests {
    use serde_json::{Map, Value, json};

    use super::{EverOpsLink, MANAGED_BY, Profile, StoredProfile};

    fn link() -> Value {
        json!({ "instance_url": "https://ops-app.ever.co", "kind": "agent", "ref": "a1", "provider_ref": "p1" })
    }

    fn body(pairs: &[(&str, Value)]) -> Value {
        Value::Object(
            pairs
                .iter()
                .map(|(k, v)| ((*k).to_owned(), v.clone()))
                .collect::<Map<_, _>>(),
        )
    }

    #[test]
    fn the_envelope_reads_ever_nows_unix_timestamp_and_an_rfc3339_one() -> serde_json::Result<()> {
        let real: super::Envelope = serde_json::from_value(
            json!({ "id": "01J", "type": "time.slot_won", "timestamp": 1_793_000_000, "data": {} }),
        )?;
        assert_eq!(real.timestamp, 1_793_000_000);
        let text: super::Envelope = serde_json::from_value(
            json!({ "id": "01J", "type": "x", "timestamp": "2026-10-30T22:55:20Z", "data": {} }),
        )?;
        assert_eq!(text.timestamp, 1_793_400_920);
        assert!(
            serde_json::from_value::<super::Envelope>(
                json!({ "id": "01J", "type": "x", "timestamp": true, "data": {} })
            )
            .is_err()
        );
        // what goes out is what Ever Now sends: a number
        assert_eq!(serde_json::to_value(&real)?["timestamp"], 1_793_000_000);
        // milliseconds or microseconds sent by mistake are refused, not stored as a date in the year 50000
        for wrong in [1_793_000_000_000_i64, 1_793_000_000_000_000, 0, -5] {
            assert!(
                serde_json::from_value::<super::Envelope>(
                    json!({ "id": "01J", "type": "x", "timestamp": wrong, "data": {} })
                )
                .is_err(),
                "{wrong}"
            );
        }
        Ok(())
    }

    #[test]
    fn a_replay_page_keeps_the_item_it_cannot_read() -> serde_json::Result<()> {
        let page: super::events::EventPage = serde_json::from_value(json!({
            "events": [
                { "id": "01A", "type": "time.slot_won", "timestamp": 1_793_000_000, "data": {} },
                { "id": "01B", "type": "time.slot_won", "timestamp": 1.5, "data": {} },
                { "id": "01C", "type": "time.slot_won", "data": {} },
                "not an object",
                { "id": "01D", "type": "time.slot_started", "timestamp": 1_793_000_100, "data": {} }
            ],
            "next_after": "01D",
            "limit": 200
        }))?;
        assert_eq!(
            page.events
                .iter()
                .map(|e| e.id.as_str())
                .collect::<Vec<_>>(),
            ["01A", "01D"],
            "the readable events, in order"
        );
        assert_eq!(
            page.unreadable.len(),
            3,
            "one bad item never fails the page"
        );
        assert_eq!(page.unreadable[0]["id"], "01B");
        assert_eq!(page.next_after.as_deref(), Some("01D"));
        let empty: super::events::EventPage = serde_json::from_value(json!({ "events": [] }))?;
        assert!(
            empty.events.is_empty() && empty.unreadable.is_empty() && empty.next_after.is_none()
        );
        Ok(())
    }

    #[test]
    fn the_registered_endpoint_hears_every_sale_event() {
        let hook = super::NewWebhook::for_ever_ops("https://ops-hooks.example/v1/x".to_owned());
        for e in super::events::SALE_EVENTS {
            assert!(hook.event_types.iter().any(|t| t == e), "{e}");
        }
        assert!(hook.event_types.iter().any(|t| t == "listing.updated"));
    }

    #[test]
    fn the_link_is_read_and_written_as_ever_ops_link() -> serde_json::Result<()> {
        let expected = EverOpsLink {
            instance_url: "https://ops-app.ever.co".to_owned(),
            kind: "agent".to_owned(),
            reference: "a1".to_owned(),
            provider_ref: "p1".to_owned(),
        };
        let p: Profile = serde_json::from_value(body(&[
            ("display_name", json!("Jolt")),
            ("managed_by", json!(MANAGED_BY)),
            ("ever_ops_link", link()),
        ]))?;
        assert_eq!(p.ever_ops_link.as_ref(), Some(&expected));
        let stored: StoredProfile = serde_json::from_value(body(&[
            ("version", json!(2)),
            ("source", json!("workspace_api")),
            ("display_name", json!("Jolt")),
            ("ever_ops_link", link()),
        ]))?;
        assert_eq!(
            stored.profile.ever_ops_link.as_ref(),
            Some(&expected),
            "stored profile"
        );
        let out = serde_json::to_value(&p)?;
        assert_eq!(out["ever_ops_link"], link(), "{out}");
        assert_eq!(out["managed_by"], MANAGED_BY, "{out}");
        Ok(())
    }
}
