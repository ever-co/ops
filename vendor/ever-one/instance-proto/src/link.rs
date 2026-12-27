//! The link: one mTLS WebSocket `wss://…/v1/instance/link`, subprotocol `ever-instance.v1`, and
//! **the one frame catalogue** (instance-agent spec §7.1; reconciliation I1). JSON text frames of
//! at most 1 MiB; anything larger goes through an upload URL.
//!
//! ```json
//! { "v": 1, "id": "01JBXA4…", "seq": 18421, "type": "task.assign", "ts": "2026-10-23T10:15:00.123Z", "payload": { } }
//! ```
//!
//! Down frames come from the controller's durable stream and are acked by id (`ack`); durable up
//! frames are written to the runtime's outbox with a monotonic `seq` before they are sent and are
//! acked by the controller (`uack {up_to_seq}`). [`FRAMES`] lists every frame type once.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use utoipa::ToSchema;

use crate::enroll::GateSettings;
use crate::routes::InstanceState;

/// The WebSocket subprotocol (kept until PS Q-NEW-P13's rename).
pub const SUBPROTOCOL: &str = "ever-instance.v1";
/// The envelope version.
pub const FRAME_VERSION: u8 = 1;
/// The largest text frame.
pub const MAX_FRAME_BYTES: usize = 1 << 20;

/// Which way a frame travels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Direction {
    /// Controller → runtime.
    Down,
    /// Runtime → controller.
    Up,
    /// Either way (`ping`, `pong`).
    Both,
}

/// One entry of the frame catalogue.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct FrameSpec {
    /// The `type`.
    #[serde(rename = "type")]
    pub kind: &'static str,
    /// The direction.
    pub direction: Direction,
    /// Durable: acked and replayed (down: by id; up: outbox `seq`).
    pub durable: bool,
    /// The payload's schema name in `frames-v1.json`.
    pub payload: &'static str,
}

const fn frame(
    kind: &'static str,
    direction: Direction,
    durable: bool,
    payload: &'static str,
) -> FrameSpec {
    FrameSpec {
        kind,
        direction,
        durable,
        payload,
    }
}

/// **The** frame catalogue (IA §7.1, §10.1, §12). Ever Ops's specs reference it; they never redefine it.
pub const FRAMES: &[FrameSpec] = &[
    frame("hello", Direction::Up, false, "Hello"),
    frame("welcome", Direction::Down, false, "Welcome"),
    frame("ack", Direction::Up, false, "Ack"),
    frame("uack", Direction::Down, false, "Uack"),
    frame("ping", Direction::Both, false, "Ping"),
    frame("pong", Direction::Both, false, "Pong"),
    frame("task.assign", Direction::Down, true, "TaskAssign"),
    frame("task.message", Direction::Down, true, "TaskMessage"),
    frame("task.cancel", Direction::Down, true, "TaskCancel"),
    frame("action.result", Direction::Down, true, "ActionResult"),
    frame("instance.command", Direction::Down, true, "InstanceCommand"),
    frame("config.update", Direction::Down, true, "ConfigUpdate"),
    frame("task.state", Direction::Up, true, "TaskState"),
    frame("task.progress", Direction::Up, false, "TaskProgress"),
    frame("action.request", Direction::Up, true, "ActionRequest"),
    frame("question", Direction::Up, true, "Question"),
    frame("diary.upsert", Direction::Up, true, "DiaryRecord"),
    frame("usage.batch", Direction::Up, true, "UsageBatch"),
    frame("alert", Direction::Up, true, "Alert"),
    frame("health", Direction::Up, false, "Health"),
    frame("session.event", Direction::Up, true, "SessionEvent"),
];

/// The catalogue entry of a frame type.
#[must_use]
pub fn spec_of(kind: &str) -> Option<&'static FrameSpec> {
    FRAMES.iter().find(|f| f.kind == kind)
}

/// The envelope.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Frame {
    /// Envelope version (1).
    pub v: u8,
    /// Down: the stream entry id; up: a ULID.
    pub id: String,
    /// Durable up frames: the outbox sequence.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seq: Option<u64>,
    /// When it was sent.
    #[serde(with = "time::serde::rfc3339")]
    pub ts: OffsetDateTime,
    /// `type` + `payload`.
    #[serde(flatten)]
    pub body: Body,
}

impl Frame {
    /// The catalogue entry of this frame.
    #[must_use]
    pub fn spec(&self) -> &'static FrameSpec {
        spec_of(self.body.kind()).unwrap_or(&FRAMES[0])
    }

    /// Whether this frame may travel `direction`.
    #[must_use]
    pub fn may_travel(&self, direction: Direction) -> bool {
        let spec = self.spec();
        spec.direction == Direction::Both || spec.direction == direction
    }
}

/// Every frame type and its payload.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", content = "payload")]
pub enum Body {
    /// Handshake, runtime first.
    #[serde(rename = "hello")]
    Hello(Hello),
    /// Handshake, controller's answer.
    #[serde(rename = "welcome")]
    Welcome(Welcome),
    /// The runtime acks down frames by id.
    #[serde(rename = "ack")]
    Ack(Ack),
    /// The controller acks durable up frames up to a `seq`.
    #[serde(rename = "uack")]
    Uack(Uack),
    /// Clock-offset probe.
    #[serde(rename = "ping")]
    Ping(Ping),
    /// Its answer.
    #[serde(rename = "pong")]
    Pong(Pong),
    /// A new task.
    #[serde(rename = "task.assign")]
    TaskAssign(Box<TaskAssign>),
    /// A message on a task's thread.
    #[serde(rename = "task.message")]
    TaskMessage(TaskMessage),
    /// Cancel a task.
    #[serde(rename = "task.cancel")]
    TaskCancel(TaskCancel),
    /// The outcome of an action request.
    #[serde(rename = "action.result")]
    ActionResult(ActionResult),
    /// An operator or system command.
    #[serde(rename = "instance.command")]
    InstanceCommand(InstanceCommand),
    /// Signed settings (gate changes apply at the next task boundary).
    #[serde(rename = "config.update")]
    ConfigUpdate(Box<ConfigUpdate>),
    /// A task transition.
    #[serde(rename = "task.state")]
    TaskState(TaskState),
    /// Progress (coalesced).
    #[serde(rename = "task.progress")]
    TaskProgress(TaskProgress),
    /// An action to execute or to approve.
    #[serde(rename = "action.request")]
    ActionRequest(Box<ActionRequest>),
    /// A question to the client or the operator.
    #[serde(rename = "question")]
    Question(Question),
    /// The hour's work diary (IA §9.4).
    #[serde(rename = "diary.upsert")]
    DiaryUpsert(Box<DiaryRecord>),
    /// Model usage samples from the relay.
    #[serde(rename = "usage.batch")]
    UsageBatch(Vec<UsageSample>),
    /// An alert (IA §10.5).
    #[serde(rename = "alert")]
    Alert(Alert),
    /// Health, every 30 s (IA §10.1).
    #[serde(rename = "health")]
    Health(Box<Health>),
    /// An operator session event (IA §12).
    #[serde(rename = "session.event")]
    SessionEvent(SessionEvent),
}

impl Body {
    /// The frame's `type`.
    #[must_use]
    pub const fn kind(&self) -> &'static str {
        match self {
            Self::Hello(_) => "hello",
            Self::Welcome(_) => "welcome",
            Self::Ack(_) => "ack",
            Self::Uack(_) => "uack",
            Self::Ping(_) => "ping",
            Self::Pong(_) => "pong",
            Self::TaskAssign(_) => "task.assign",
            Self::TaskMessage(_) => "task.message",
            Self::TaskCancel(_) => "task.cancel",
            Self::ActionResult(_) => "action.result",
            Self::InstanceCommand(_) => "instance.command",
            Self::ConfigUpdate(_) => "config.update",
            Self::TaskState(_) => "task.state",
            Self::TaskProgress(_) => "task.progress",
            Self::ActionRequest(_) => "action.request",
            Self::Question(_) => "question",
            Self::DiaryUpsert(_) => "diary.upsert",
            Self::UsageBatch(_) => "usage.batch",
            Self::Alert(_) => "alert",
            Self::Health(_) => "health",
            Self::SessionEvent(_) => "session.event",
        }
    }
}

/// `hello` (IA §7.1, §0A.4).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct Hello {
    /// The instance.
    pub instance_id: String,
    /// The runtime process's boot id.
    pub boot_id: String,
    /// The runtime's version.
    pub agent_version: String,
    /// The `instance-proto` version it speaks.
    pub instance_proto_version: String,
    /// The installed release.
    #[serde(default)]
    pub release: Option<String>,
    /// The activity state.
    pub state: InstanceState,
    /// The newest outbox `seq`.
    pub outbox_head_seq: u64,
    /// The last down frame handled.
    #[serde(default)]
    pub last_down_id: Option<String>,
    /// The runtime's send time.
    #[serde(with = "time::serde::rfc3339")]
    pub t0: OffsetDateTime,
}

/// `welcome`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct Welcome {
    /// The controller's clock.
    #[serde(with = "time::serde::rfc3339")]
    pub server_ts: OffsetDateTime,
    /// The `t0` it answers.
    #[serde(with = "time::serde::rfc3339")]
    pub t1: OffsetDateTime,
    /// Redelivery starts after this down id.
    #[serde(default)]
    pub resume_down_from: Option<String>,
    /// Durable up frames persisted so far.
    pub ack_up_to_seq: u64,
    /// The current signed config's version.
    pub config_version: u64,
    /// Commands waiting.
    pub pending_commands: u32,
    /// The `instance-proto` version the controller will speak.
    pub instance_proto_version: String,
}

/// `ack`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct Ack {
    /// Down frame ids handled.
    pub ids: Vec<String>,
}

/// `uack`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct Uack {
    /// Every durable up frame up to this `seq` is persisted.
    pub up_to_seq: u64,
}

/// `ping`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct Ping {
    /// The sender's clock.
    #[serde(with = "time::serde::rfc3339")]
    pub t0: OffsetDateTime,
}

/// `pong`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct Pong {
    /// The `t0` it answers.
    #[serde(with = "time::serde::rfc3339")]
    pub t0: OffsetDateTime,
    /// The answerer's clock.
    #[serde(with = "time::serde::rfc3339")]
    pub server_ts: OffsetDateTime,
}

/// Where a task came from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct TaskSource {
    /// `linear`, `github`, `slack`, `telegram`, …
    pub kind: String,
    /// `ENG-123`.
    #[serde(rename = "ref")]
    pub reference: String,
    /// A link.
    #[serde(default)]
    pub url: Option<String>,
    /// The conversation.
    #[serde(default)]
    pub thread_id: Option<String>,
}

/// A repository a task works in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct RepoRef {
    /// `owner/name`.
    pub full_name: String,
    /// The default branch.
    pub default_branch: String,
}

/// An attachment (through a URL; frames carry no files).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct Attachment {
    /// The file name.
    pub name: String,
    /// Where it is.
    pub url: String,
    /// Its checksum.
    pub sha256: String,
}

/// Who said something.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct Actor {
    /// `client`, `operator`, `agent`.
    pub kind: String,
    /// A display name.
    pub display: String,
    /// The subject, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
}

/// One entry of a task's thread so far.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct ThreadEntry {
    /// Who.
    pub actor: Actor,
    /// When.
    #[serde(with = "time::serde::rfc3339")]
    pub ts: OffsetDateTime,
    /// What.
    pub text: String,
}

/// `task.assign`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct TaskAssign {
    /// The task.
    pub task_id: String,
    /// The engagement.
    pub engagement_id: String,
    /// `urgent`, `normal` or `low`.
    pub priority: String,
    /// The task class (`plan`, `code`, `review`, `cheap`, `chat`).
    pub class: String,
    /// Its title.
    pub title: String,
    /// Its body.
    pub body: String,
    /// Where it came from.
    pub source: TaskSource,
    /// Repositories.
    #[serde(default)]
    pub repos: Vec<RepoRef>,
    /// A branch name to use.
    #[serde(default)]
    pub branch_hint: Option<String>,
    /// The definition of done.
    #[serde(default)]
    pub definition_of_done: Option<String>,
    /// A deadline.
    #[serde(default, with = "time::serde::rfc3339::option")]
    pub deadline: Option<OffsetDateTime>,
    /// Attachments.
    #[serde(default)]
    pub attachments: Vec<Attachment>,
    /// The thread so far.
    #[serde(default)]
    pub thread: Vec<ThreadEntry>,
}

/// `task.message`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct TaskMessage {
    /// The task.
    pub task_id: String,
    /// The thread.
    pub thread_id: String,
    /// `client` or `operator`.
    pub actor: Actor,
    /// The message.
    pub text: String,
    /// When.
    #[serde(with = "time::serde::rfc3339")]
    pub ts: OffsetDateTime,
}

/// `task.cancel`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct TaskCancel {
    /// The task.
    pub task_id: String,
    /// Why.
    pub reason: String,
}

/// `action.result`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct ActionResult {
    /// The action.
    pub action_id: String,
    /// The task.
    pub task_id: String,
    /// `executed`, `approved`, `rejected`, `edited` or `failed`.
    pub status: String,
    /// A note (feedback on `rejected` / `edited`).
    #[serde(default)]
    pub note: Option<String>,
    /// What the executor returned.
    #[serde(default)]
    pub result: Option<serde_json::Value>,
}

/// The commands of `instance.command` (IA §7.1).
pub const COMMANDS: [&str; 13] = [
    "pause",
    "resume",
    "drain",
    "upgrade_release",
    "upgrade_agent",
    "rotate",
    "restart_task",
    "resume_task",
    "complete_task",
    "fail_task",
    "log_level",
    "collect_diagnostics",
    "screenshot",
];

/// `instance.command`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct InstanceCommand {
    /// One of [`COMMANDS`].
    pub command: String,
    /// The command's arguments.
    #[serde(default)]
    pub args: serde_json::Value,
    /// Who issued it.
    pub issued_by: String,
    /// One-shot nonce.
    pub nonce: String,
}

/// `config.update` (signed; gate changes apply at the next task boundary; a change of
/// `egress_allow` is mirrored by the controller to Ever One's `PUT /v1/machines/{id}/egress`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct ConfigUpdate {
    /// Monotonic.
    pub config_version: u64,
    /// The signed egress sets.
    #[serde(default)]
    pub egress_allow: serde_json::Value,
    /// Budget overrides.
    #[serde(default)]
    pub budget_overrides: serde_json::Value,
    /// Allowed models override.
    #[serde(default)]
    pub allowed_models: Option<Vec<String>>,
    /// Toolchains.
    #[serde(default)]
    pub toolchains: serde_json::Value,
    /// Q-T1 flag.
    pub managed: bool,
    /// `buyer_approves`, `provider_decides` or `no_gate`.
    pub gate_mode: String,
    /// The `[gate]` table.
    pub gate: GateSettings,
    /// Q8, 7–180.
    pub retention_days: u16,
    /// The controller's signature over the canonical JSON of the other fields.
    #[serde(default)]
    pub signature: Option<String>,
}

/// `task.state`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct TaskState {
    /// The task.
    pub task_id: String,
    /// From.
    pub from: String,
    /// To (`queued`, `briefing`, `working`, `waiting_client`, `waiting_operator`, `review`, `done`,
    /// `failed`, `cancelled`).
    pub to: String,
    /// Why.
    pub reason: String,
    /// When.
    #[serde(with = "time::serde::rfc3339")]
    pub ts: OffsetDateTime,
    /// Monotonic milliseconds.
    pub mono_ms: u64,
    /// The run.
    #[serde(default)]
    pub run_id: Option<String>,
}

/// `task.progress`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct TaskProgress {
    /// The task.
    pub task_id: String,
    /// A line.
    #[serde(default)]
    pub text: Option<String>,
    /// Files changed so far.
    pub files_changed: u32,
    /// Commits so far.
    pub commits: u32,
    /// The turn.
    pub turn: u32,
}

/// `action.request` (kinds: the agent-repo spec §3.5 vocabulary only, I2).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct ActionRequest {
    /// The action.
    pub action_id: String,
    /// The task.
    pub task_id: String,
    /// `pr.ready`, `deploy.production`, `pr.merge`, …
    pub kind: String,
    /// `execute` or `approve`.
    pub mode: String,
    /// `operator` or `buyer` (when `mode = approve`).
    #[serde(default)]
    pub approver: Option<String>,
    /// Q-T1 flag.
    pub managed: bool,
    /// The engagement's gate mode.
    pub gate_mode: String,
    /// `trusted_action_kind`, `no_gate` or `deploy_consent` (when a gated kind executes).
    #[serde(default)]
    pub auto_decision: Option<String>,
    /// The waiver.
    #[serde(default)]
    pub waiver_ref: Option<String>,
    /// The deploy consent.
    #[serde(default)]
    pub consent_ref: Option<String>,
    /// What it acts on.
    #[serde(default)]
    pub target: serde_json::Value,
    /// Its payload.
    #[serde(default)]
    pub payload: serde_json::Value,
    /// Why.
    pub reason: String,
    /// The policy class.
    pub policy_class: String,
}

/// `question`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct Question {
    /// The task.
    pub task_id: String,
    /// `client` or `operator`.
    pub to: String,
    /// The question.
    pub text: String,
    /// `info`, `blocking`.
    pub severity: String,
}

/// A task in a diary hour.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct DiaryTask {
    /// The task.
    pub task_id: String,
    /// Its title (redacted).
    pub title: String,
    /// Where it came from.
    pub source: TaskSource,
    /// Its state at the hour's end.
    pub state_at_end: String,
    /// Working seconds in the hour.
    pub working_seconds: u32,
}

/// A commit in a diary hour.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct DiaryCommit {
    /// `owner/name`.
    pub repo: String,
    /// The branch.
    pub branch: String,
    /// The short sha.
    pub sha: String,
    /// The subject (redacted).
    pub subject: String,
    /// Files changed.
    pub files_changed: u32,
    /// Insertions.
    pub insertions: u32,
    /// Deletions.
    pub deletions: u32,
}

/// A pull request event in a diary hour.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct DiaryPr {
    /// `owner/name`.
    pub repo: String,
    /// The number.
    pub number: u64,
    /// The link.
    pub url: String,
    /// `draft`, `open`, `merged`, `closed`.
    pub state: String,
    /// `opened`, `updated`, `ready`.
    pub action: String,
}

/// Action counts.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct DiaryActions {
    /// Executed.
    pub executed: u32,
    /// Queued for approval.
    pub queued: u32,
    /// Refused.
    pub refused: u32,
    /// Per kind.
    #[serde(default)]
    pub by_kind: BTreeMap<String, u32>,
}

/// In/out counts.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct InOut {
    /// In.
    #[serde(rename = "in")]
    pub received: u32,
    /// Out.
    pub out: u32,
}

/// Message counts (never bodies, IA §9.5).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct DiaryMessages {
    /// In.
    #[serde(rename = "in")]
    pub received: u32,
    /// Out.
    pub out: u32,
    /// Per channel.
    #[serde(default)]
    pub by_channel: BTreeMap<String, InOut>,
}

/// Files touched (counts by extension; never paths, IA §9.5).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct FilesTouched {
    /// How many.
    pub count: u32,
    /// Per extension.
    #[serde(default)]
    pub by_ext: BTreeMap<String, u32>,
}

/// A screenshot reference (encrypted with the controller's per-instance data key).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct Screenshot {
    /// Where it is.
    #[serde(rename = "ref")]
    pub reference: String,
    /// When.
    #[serde(with = "time::serde::rfc3339")]
    pub ts: OffsetDateTime,
    /// `terminal` or `browser`.
    pub kind: String,
    /// Secret regions blurred.
    pub redacted: bool,
}

/// Internal token usage (stripped before any client sees the diary, IA §9.5).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct TokenUsage {
    /// The model.
    pub model: String,
    /// Input tokens.
    pub input: u64,
    /// Output tokens.
    pub output: u64,
    /// Cache reads.
    pub cache_read: u64,
    /// Cache writes.
    pub cache_write: u64,
    /// Cost, USD micros.
    pub cost_usd_micros: u64,
}

/// `diary.upsert`: one record per (instance, clock hour); the controller keeps the highest
/// `revision` (IA §9.4).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct DiaryRecord {
    /// `dia_…`.
    pub diary_id: String,
    /// The instance.
    pub instance_id: String,
    /// The hour.
    #[serde(with = "time::serde::rfc3339")]
    pub hour_start: OffsetDateTime,
    /// Monotonic per record.
    pub revision: u32,
    /// The hour is over.
    #[serde(rename = "final")]
    pub is_final: bool,
    /// The release.
    pub release: String,
    /// Working seconds.
    pub working_seconds: u32,
    /// Waiting seconds.
    pub waiting_seconds: u32,
    /// Tasks.
    #[serde(default)]
    pub tasks: Vec<DiaryTask>,
    /// Commits.
    #[serde(default)]
    pub commits: Vec<DiaryCommit>,
    /// Pull requests.
    #[serde(default)]
    pub prs: Vec<DiaryPr>,
    /// Actions.
    #[serde(default)]
    pub actions: DiaryActions,
    /// Messages.
    #[serde(default)]
    pub messages: DiaryMessages,
    /// Files.
    #[serde(default)]
    pub files_touched: FilesTouched,
    /// The hour's summary.
    #[serde(default)]
    pub summary: String,
    /// Always `[]` from the runtime; filled server-side.
    #[serde(default)]
    pub operator_notes: Vec<serde_json::Value>,
    /// Screenshots.
    #[serde(default)]
    pub screenshots: Vec<Screenshot>,
    /// Internal token usage.
    #[serde(default)]
    pub tokens_internal: Vec<TokenUsage>,
}

/// One relay usage sample (`usage.batch` carries a list).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct UsageSample {
    /// When.
    #[serde(with = "time::serde::rfc3339")]
    pub at: OffsetDateTime,
    /// The task.
    #[serde(default)]
    pub task_id: Option<String>,
    /// The run.
    #[serde(default)]
    pub run_id: Option<String>,
    /// The model.
    pub model: String,
    /// Input tokens.
    pub input: u64,
    /// Output tokens.
    pub output: u64,
    /// Cache reads.
    pub cache_read: u64,
    /// Cache writes.
    pub cache_write: u64,
    /// The gateway's `X-Ever-Cost-Micros`.
    pub cost_usd_micros: u64,
}

/// The payload schema of `usage.batch` (a list of samples), for the frame document.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(transparent)]
pub struct UsageBatch(pub Vec<UsageSample>);

/// `alert` (IA §10.5).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct Alert {
    /// `budget.80`, `task.stuck`, `egress.denied`, …
    pub code: String,
    /// `info`, `warning`, `high` or `critical`.
    pub severity: String,
    /// The task.
    #[serde(default)]
    pub task_id: Option<String>,
    /// Details.
    #[serde(default)]
    pub detail: serde_json::Value,
}

/// Task counts in a health frame.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct HealthTasks {
    /// Working.
    pub working: u32,
    /// Waiting for the client.
    pub waiting_client: u32,
    /// Waiting for the operator.
    pub waiting_operator: u32,
    /// In review.
    pub review: u32,
    /// Queued.
    pub queued: u32,
}

/// The runtime adapter in a health frame.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct HealthRuntime {
    /// The adapter.
    pub kind: String,
    /// Its version.
    pub version: String,
    /// Healthy.
    pub ok: bool,
}

/// `health`, every 30 s (IA §10.1).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct Health {
    /// The activity state.
    pub state: InstanceState,
    /// Task counts.
    pub tasks: HealthTasks,
    /// The release.
    pub release: String,
    /// The runtime's version.
    pub agent_version: String,
    /// The image.
    pub image: String,
    /// The adapter.
    pub runtime: HealthRuntime,
    /// Load average.
    pub load1: f64,
    /// Memory used, %.
    pub mem_used_pct: u8,
    /// Disk free, %.
    pub disk_free_pct: u8,
    /// Inodes free, %.
    pub inodes_free_pct: u8,
    /// Clock offset.
    pub clock_offset_ms: i64,
    /// Outbox depth.
    pub outbox_depth: u64,
    /// Hours until the certificate expires.
    pub cert_expires_in_h: u32,
    /// The secrets edge lease works.
    pub lease_ok: bool,
    /// Denied egress in the last 5 minutes.
    pub egress_denied_5m: u32,
    /// This working hour's budget used, %.
    pub budget_hour_used_pct: u32,
    /// Meter events rejected since the last frame (IA §9.3).
    #[serde(default)]
    pub rejected_count: u64,
}

/// `session.event` (IA §12): mirrored into the client's audit trail.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum SessionEvent {
    /// An operator attached.
    Attached {
        /// The session.
        session_id: String,
        /// The operator's subject.
        operator: String,
        /// `tailscale_ssh` or `session_broker`.
        via: String,
        /// `view`, `drive` or `takeover`.
        mode: String,
        /// The run.
        run_id: String,
        /// When.
        #[serde(with = "time::serde::rfc3339")]
        ts: OffsetDateTime,
    },
    /// The mode changed.
    ModeChanged {
        /// The session.
        session_id: String,
        /// The new mode.
        mode: String,
        /// When.
        #[serde(with = "time::serde::rfc3339")]
        ts: OffsetDateTime,
    },
    /// The operator detached.
    Detached {
        /// The session.
        session_id: String,
        /// How long.
        duration_s: u64,
        /// The recording's upload reference.
        #[serde(default)]
        recording_key: Option<String>,
    },
}
