//! The Runtime API's HTTP routes besides enrollment (instance-agent spec §0A.1): `/cert/renew`,
//! `/meter-events`, `/uploads`, `/github/token`, `/secrets/lease`. mTLS with the instance
//! certificate, over the tailnet. Bodies the program specs name but do not shape are shaped here
//! (spec 014 decision 25) from IA §2.5, §3.4, §4.2, §5.1 and §9.1.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use utoipa::ToSchema;

/// The meter schema's wire name (kept until PS Q-NEW-P13's rename).
pub const METER_SCHEMA: &str = "ever-tech.meter.v1";

/// `POST /v1/instance/cert/renew` (relayed to Ever One's `:renew-identity`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct CertRenewRequest {
    /// A CSR for a **new** key.
    pub csr: String,
    /// The current serial.
    pub current_serial: String,
    /// The one-shot nonce of a forced rotation (`instance.command rotate`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rotate_nonce: Option<String>,
}

/// `200` for a renewal.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct CertRenewResponse {
    /// The new 7-day certificate.
    pub client_cert: String,
    /// The chain.
    pub ca_chain: String,
}

/// An instance's activity state (IA §8, metering spec §4).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum InstanceState {
    /// Enrolled, nothing to do.
    Ready,
    /// A task is `working` (the only billable state).
    Working,
    /// Waiting for someone.
    Waiting,
    /// Paused by the client or an operator.
    Paused,
    /// Suspended (billing).
    Suspended,
    /// Failed.
    Failed,
}

/// `state_change` or `heartbeat`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum MeterKind {
    /// An activity transition.
    StateChange,
    /// Every 60 s while `working` and active.
    Heartbeat,
}

/// The meter reasons of IA §9.1 (metering spec §4.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum MeterReason {
    /// A task entered `working`.
    TaskStarted,
    /// A task resumed.
    TaskResumed,
    /// The last working task ended.
    TaskDone,
    /// Waiting for the client's answer.
    ClientReply,
    /// A PR awaits the client's review.
    ClientReview,
    /// A PR awaits the client's merge.
    ClientMerge,
    /// Waiting for the operator (review, stalled, time cap, loop, link lost).
    OperatorReview,
    /// An approval-required action blocks the task.
    ApprovalPending,
    /// An operator took over (IA §12).
    OperatorTakeover,
    /// The harness waits on CI for > 120 s.
    CiWait,
    /// The gateway answered 5xx for ≥ 60 s.
    ProviderOutage,
    /// The gateway answered 429 for ≥ 60 s.
    RateLimited,
    /// `budget.100`.
    BudgetStop,
    /// The client paused.
    ClientPause,
    /// An operator paused.
    OperatorPause,
    /// A billing suspension.
    BillingSuspend,
    /// A release upgrade.
    Upgrade,
    /// The smoke eval.
    SmokeEval,
    /// The process (re)started.
    Recovery,
}

/// The runtime adapters (Q-CP3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "kebab-case")]
pub enum RuntimeKind {
    /// Claude Code (CLI and Agent SDK).
    ClaudeCode,
    /// Codex.
    Codex,
    /// `OpenClaw` (under IA §6.7's constraints).
    Openclaw,
    /// `OpenHands`.
    Openhands,
    /// Ever Zero agents (reserved).
    EverZero,
}

/// One meter event (IA §9.1), the type the runtime emits and the controller ingests.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct MeterEvent {
    /// Always `ever-tech.meter.v1`.
    pub schema: String,
    /// ULID minted on the machine: the idempotency key.
    pub event_id: String,
    /// The instance.
    pub instance_id: String,
    /// New on every start of the runtime process.
    pub boot_id: String,
    /// 1, 2, 3 … per `boot_id`; never reused.
    pub seq: u64,
    /// `state_change` or `heartbeat`.
    pub kind: MeterKind,
    /// The state after the event.
    pub state: InstanceState,
    /// Required for `state_change`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prev_state: Option<InstanceState>,
    /// Required into `waiting`, `paused`, `suspended`, `failed`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<MeterReason>,
    /// Required when `state = working`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_id: Option<String>,
    /// The machine's wall clock (diagnostic only).
    #[serde(with = "time::serde::rfc3339")]
    pub occurred_at: OffsetDateTime,
    /// Milliseconds since the process started (authoritative for durations).
    pub mono_ms: u64,
    /// `juno-caldris@1.4.0`.
    pub release: String,
    /// The adapter.
    pub runtime: RuntimeKind,
}

impl MeterEvent {
    /// The field rules of IA §9.1 a controller checks before ingestion.
    ///
    /// # Errors
    /// The first rule broken.
    pub fn check(&self) -> Result<(), &'static str> {
        if self.schema != METER_SCHEMA {
            return Err("schema must be ever-tech.meter.v1");
        }
        if self.seq == 0 {
            return Err("seq starts at 1");
        }
        if self.kind == MeterKind::StateChange && self.prev_state.is_none() {
            return Err("a state_change needs prev_state");
        }
        if matches!(
            self.state,
            InstanceState::Waiting
                | InstanceState::Paused
                | InstanceState::Suspended
                | InstanceState::Failed
        ) && self.reason.is_none()
            && self.kind == MeterKind::StateChange
        {
            return Err("a transition into waiting, paused, suspended or failed needs a reason");
        }
        if self.state == InstanceState::Working && self.task_id.is_none() {
            return Err("working needs a task_id");
        }
        Ok(())
    }
}

/// `POST /v1/instance/meter-events`: at most 500 events and 512 KB per request.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct MeterBatch {
    /// The events, in (`boot_id`, `seq`) order.
    pub events: Vec<MeterEvent>,
}

/// One rejected meter event (logged by the runtime, counted in the next health frame, never retried).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct MeterRejection {
    /// The event.
    pub event_id: String,
    /// Why.
    pub reason: String,
}

/// `200` for a meter batch: what the runtime may delete from its spool.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct MeterAck {
    /// Per `boot_id`, the highest `seq` the controller persisted.
    pub acked: BTreeMap<String, u64>,
    /// Events refused.
    #[serde(default)]
    pub rejected: Vec<MeterRejection>,
}

/// The most events per meter request.
pub const MAX_METER_EVENTS: usize = 500;
/// The most bytes per meter request.
pub const MAX_METER_BYTES: usize = 512 * 1024;

/// `POST /v1/instance/uploads`: a presigned URL for one object (the VM never holds bucket
/// credentials).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct UploadRequest {
    /// `transcript`, `recording`, `screenshot` or `diary_attachment`.
    pub kind: String,
    /// The object's media type.
    pub content_type: String,
    /// Its size.
    pub bytes: u64,
    /// Its checksum.
    pub sha256: String,
    /// The task it belongs to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_id: Option<String>,
}

/// `200` for an upload: a single-use presigned URL.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct UploadGrant {
    /// The upload (the reference diary records and session events carry).
    pub upload_id: String,
    /// Where to send it.
    pub url: String,
    /// `PUT`.
    pub method: String,
    /// Headers the upload must send.
    #[serde(default)]
    pub headers: BTreeMap<String, String>,
    /// When the URL expires.
    #[serde(with = "time::serde::rfc3339")]
    pub expires_at: OffsetDateTime,
}

/// `POST /v1/instance/github/token` (IA §5.1).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct GithubTokenRequest {
    /// `owner/name`.
    pub repo: String,
    /// `git` or `gh`.
    pub purpose: String,
    /// The task that owns the repo.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_id: Option<String>,
}

/// `200` for a GitHub token: repo-scoped, ≤ 1 h.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct GithubToken {
    /// The installation token.
    pub token: String,
    /// When it expires.
    #[serde(with = "time::serde::rfc3339")]
    pub expires_at: OffsetDateTime,
}

impl std::fmt::Debug for GithubToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GithubToken")
            .field("token", &"<redacted>")
            .field("expires_at", &self.expires_at)
            .finish()
    }
}

/// `POST /v1/instance/secrets/lease`: the controller's own items only (`mcp/<server>`); never the
/// inference token (C8).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct SecretsLeaseRequest {
    /// `mcp/<server>`.
    pub item: String,
}

/// `200` for a lease (≤ 1 h, renewed at 50 %, memory only on the machine).
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct SecretsLease {
    /// The item.
    pub item: String,
    /// `<secret_name>: <value>` for each name in `tools/mcp.toml`.
    pub values: BTreeMap<String, String>,
    /// When the lease ends.
    #[serde(with = "time::serde::rfc3339")]
    pub expires_at: OffsetDateTime,
}

impl std::fmt::Debug for SecretsLease {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SecretsLease")
            .field("item", &self.item)
            .field("values", &self.values.keys().collect::<Vec<_>>())
            .field("expires_at", &self.expires_at)
            .finish()
    }
}

/// `403 {"error":"item_not_allowed"}`: an item outside the release's `tools/mcp.toml`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct ItemNotAllowed {
    /// Always `item_not_allowed`.
    pub error: String,
}

/// Whether a lease item is one a controller may hand out (`mcp/<server>`).
#[must_use]
pub fn leasable_item(item: &str) -> bool {
    item.strip_prefix("mcp/").is_some_and(|server| {
        !server.is_empty()
            && server.len() <= 64
            && server
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'_'))
    })
}

#[cfg(test)]
mod tests {
    use super::{InstanceState, MeterEvent, MeterKind, MeterReason, RuntimeKind, leasable_item};

    fn event() -> MeterEvent {
        MeterEvent {
            schema: "ever-tech.meter.v1".into(),
            event_id: "01JBX".into(),
            instance_id: "0192f4a0".into(),
            boot_id: "b1".into(),
            seq: 1,
            kind: MeterKind::StateChange,
            state: InstanceState::Working,
            prev_state: Some(InstanceState::Ready),
            reason: Some(MeterReason::TaskStarted),
            task_id: Some("tsk_1".into()),
            occurred_at: time::OffsetDateTime::UNIX_EPOCH,
            mono_ms: 10,
            release: "juno-caldris@1.4.0".into(),
            runtime: RuntimeKind::ClaudeCode,
        }
    }

    #[test]
    fn meter_events_follow_ia_9_1() {
        let ok = event();
        assert!(ok.check().is_ok());
        let json = serde_json::to_value(&ok).expect("json");
        assert_eq!(json["runtime"], "claude-code");
        assert_eq!(json["kind"], "state_change");
        let mut no_task = ok.clone();
        no_task.task_id = None;
        assert!(no_task.check().is_err());
        let mut waiting = ok;
        waiting.state = InstanceState::Waiting;
        waiting.reason = None;
        assert!(waiting.check().is_err());
    }

    #[test]
    fn only_mcp_items_are_leasable() {
        assert!(leasable_item("mcp/linear"));
        assert!(
            !leasable_item("llm"),
            "the inference token is never leased here (C8)"
        );
        assert!(!leasable_item("mcp/"));
        assert!(!leasable_item("mcp/../volume"));
    }
}
