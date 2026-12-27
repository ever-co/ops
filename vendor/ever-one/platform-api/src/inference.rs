//! Inference control API v1 — the wire types (inference-gateway spec §3.2, §4.4).
//!
//! Path-versioned under `/control/v1`. Tenancy: every route is scoped to the caller; the first
//! `PUT …/policy` of a tenant creates it for that caller (IG §3.2). Quotas are part of the tenant
//! policy (daily and monthly spend caps, max concurrent requests).

use std::collections::BTreeMap;

use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use utoipa::ToSchema;

/// The tenant layer (IG §4.1 layer 2). `null` = no restriction from this layer.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct InferenceTenantPolicy {
    /// Allowed model providers (`anthropic`, `openai`, `openrouter`, `google`, `local`).
    #[serde(default)]
    pub allowed_model_providers: Option<Vec<String>>,
    /// Allowed models (`anthropic/claude-sonnet-5-5`).
    #[serde(default)]
    pub allowed_models: Option<Vec<String>>,
    /// Highest list price per million tokens, USD.
    #[serde(default)]
    #[schema(value_type = Option<String>)]
    pub max_list_price_usd_per_mtok: Option<Decimal>,
    /// Data-handling exclusions.
    #[serde(default)]
    pub data_exclusions: Vec<String>,
    /// Daily spend cap for all the tenant's instances, USD.
    #[serde(default)]
    #[schema(value_type = Option<String>)]
    pub daily_cap_usd: Option<Decimal>,
    /// Monthly spend cap, USD.
    #[serde(default)]
    #[schema(value_type = Option<String>)]
    pub monthly_cap_usd: Option<Decimal>,
    /// Max concurrent requests over the tenant's instances (default 200 at the gateway).
    #[serde(default)]
    pub max_concurrent_requests: Option<u32>,
    /// Compare-and-set precondition.
    #[serde(default)]
    pub version: Option<u64>,
}

/// The client layer (IG §4.1 layer 3).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct InferenceClientPolicy {
    /// Allowed model providers.
    #[serde(default)]
    pub allowed_model_providers: Option<Vec<String>>,
    /// Allowed processing regions (`eu-strict`).
    #[serde(default)]
    pub allowed_regions: Option<Vec<String>>,
    /// "No training" (all commercial APIs); default true.
    #[serde(default = "yes")]
    pub no_training: bool,
    /// Named exclusions.
    #[serde(default)]
    pub exclusions: Vec<String>,
    /// Client monthly cap, USD.
    #[serde(default)]
    #[schema(value_type = Option<String>)]
    pub monthly_cap_usd: Option<Decimal>,
    /// Compare-and-set precondition.
    #[serde(default)]
    pub version: Option<u64>,
}

const fn yes() -> bool {
    true
}

/// The optional group layer (Ever Ops: an engagement; a team purchase is one engagement).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct InferenceGroupPolicy {
    /// The group's shared monthly cap, USD.
    #[serde(default)]
    #[schema(value_type = Option<String>)]
    pub monthly_cap_usd: Option<Decimal>,
    /// Compare-and-set precondition.
    #[serde(default)]
    pub version: Option<u64>,
}

/// `GET/PUT /control/v1/tenants/{tenant_id}/policy`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct InferenceTenantPolicyView {
    /// The tenant (scoped to the caller).
    pub tenant_id: String,
    /// The policy.
    pub policy: InferenceTenantPolicy,
    /// Bumped on every write.
    pub version: u64,
    /// When it last changed.
    #[serde(with = "time::serde::rfc3339")]
    pub updated_at: OffsetDateTime,
}

/// `GET/PUT /control/v1/tenants/{tenant_id}/clients/{client_id}/policy`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct InferenceClientPolicyView {
    /// The tenant.
    pub tenant_id: String,
    /// The client.
    pub client_id: String,
    /// The policy.
    pub policy: InferenceClientPolicy,
    /// Bumped on every write.
    pub version: u64,
    /// When it last changed.
    #[serde(with = "time::serde::rfc3339")]
    pub updated_at: OffsetDateTime,
}

/// `GET/PUT /control/v1/tenants/{tenant_id}/groups/{group_id}/policy`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct InferenceGroupPolicyView {
    /// The tenant.
    pub tenant_id: String,
    /// The group.
    pub group_id: String,
    /// The policy.
    pub policy: InferenceGroupPolicy,
    /// Bumped on every write.
    pub version: u64,
    /// When it last changed.
    #[serde(with = "time::serde::rfc3339")]
    pub updated_at: OffsetDateTime,
}

/// One task class's models (from the release's `[models]`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct ClassModels {
    /// The model.
    pub primary: String,
    /// Fallbacks, at most 2 hops.
    #[serde(default)]
    pub fallbacks: Vec<String>,
}

/// An instance's budget (`[models.budget]`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct Budget {
    /// USD per working hour.
    #[schema(value_type = String)]
    pub usd_per_working_hour: Decimal,
    /// When `budget.soft` fires (default 0.8).
    #[schema(value_type = String)]
    pub warn_ratio: Decimal,
    /// `pause_task` (default for automated instances), `downgrade_class` or `continue`.
    pub on_exhausted: String,
}

/// `PUT /control/v1/instances/{instance_id}`: register or update an instance before its machine
/// is created (IG §3.2; PS §7.3 P3).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct InstanceRegistration {
    /// The tenant.
    pub tenant_id: String,
    /// The client.
    pub client_id: String,
    /// The group (Ever Ops: the engagement).
    #[serde(default)]
    pub group_id: Option<String>,
    /// Opaque labels, at most 16.
    #[serde(default)]
    pub labels: BTreeMap<String, String>,
    /// Q-T1 flag; changes no policy.
    pub managed: bool,
    /// `claude-code`, `codex`, `openclaw`, `openhands` or `ever-zero`.
    pub runtime: String,
    /// Task class → models.
    pub models: BTreeMap<String, ClassModels>,
    /// The budget.
    pub budget: Budget,
    /// Instance monthly cap, USD.
    #[serde(default)]
    #[schema(value_type = Option<String>)]
    pub monthly_cap_usd: Option<Decimal>,
    /// `production`, `trial`, `eval` or `e2e`.
    pub cost_centre: String,
    /// The model providers the runtime can call (IA §6.9).
    #[serde(default)]
    pub runtime_providers_callable: Vec<String>,
}

/// `200` for a registration: where the gateway wrote the token (never the token).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct RegistrationResult {
    /// `kv-instances/<instance_id>/llm`.
    pub token_kv_path: String,
    /// The policy version it resolved.
    pub policy_version: u64,
}

/// One activity transition (forwarded from the caller's meter fold).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct ActivityEvent {
    /// The instance.
    pub instance_id: String,
    /// `working`, `waiting` or `paused`.
    pub state: String,
    /// When.
    #[serde(with = "time::serde::rfc3339")]
    pub at: OffsetDateTime,
    /// The caller's working-hour bucket.
    pub hour_bucket: String,
}

/// `POST /control/v1/activity`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct ActivityBatch {
    /// The transitions.
    pub events: Vec<ActivityEvent>,
}

/// `POST /control/v1/instances/{instance_id}/budget-override`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct BudgetOverride {
    /// The hour.
    pub hour_bucket: String,
    /// The new cap, USD.
    #[schema(value_type = String)]
    pub limit_usd: Decimal,
    /// Who approved.
    pub approver_subject: String,
    /// `operator`, `buyer` or `provider_admin`.
    pub approver_role: String,
    /// Why.
    pub reason: String,
}

/// One row of `GET /control/v1/usage`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct UsageRow {
    /// The `group_by` keys of this row.
    pub group: BTreeMap<String, String>,
    /// Input tokens.
    pub input_tokens: u64,
    /// Output tokens.
    pub output_tokens: u64,
    /// Cache reads.
    pub cache_read_tokens: u64,
    /// Cache writes.
    pub cache_write_tokens: u64,
    /// Cost at Ever One's price, USD.
    #[schema(value_type = String)]
    pub cost_usd: Decimal,
    /// Requests.
    pub requests: u64,
    /// Fallback hops.
    pub fallbacks: u64,
}

/// One hourly row (`llm_usage_hourly`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct UsageHourlyRow {
    /// The hour.
    #[serde(with = "time::serde::rfc3339")]
    pub hour_utc: OffsetDateTime,
    /// The instance.
    pub instance_id: String,
    /// The tenant.
    pub tenant_id: String,
    /// The client.
    pub client_id: String,
    /// The group.
    pub group_id: Option<String>,
    /// The runtime.
    pub runtime: String,
    /// The model.
    pub model: String,
    /// The task class.
    pub task_class: String,
    /// Requests.
    pub requests: u64,
    /// Input tokens.
    pub input_tokens: u64,
    /// Output tokens.
    pub output_tokens: u64,
    /// Cost, USD.
    #[schema(value_type = String)]
    pub cost_usd: Decimal,
}

/// `GET /control/v1/usage/hourly`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct UsageHourlyPage {
    /// The rows after the cursor.
    pub rows: Vec<UsageHourlyRow>,
    /// Pass back as `after`.
    pub cursor: String,
}

/// One line of a usage statement (IG §4.4).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct StatementLine {
    /// The client.
    pub client_id: String,
    /// The group.
    pub group_id: Option<String>,
    /// The instance.
    pub instance_id: String,
    /// Q-T1 flag.
    pub managed: bool,
    /// The runtime.
    pub runtime: String,
    /// The model provider.
    pub model_provider: String,
    /// The model.
    pub model: String,
    /// The cost centre.
    pub cost_centre: String,
    /// Requests.
    pub requests: u64,
    /// Input tokens.
    pub input_tokens: u64,
    /// Output tokens.
    pub output_tokens: u64,
    /// Cost, USD (6 dp).
    #[schema(value_type = String)]
    pub cost_usd: Decimal,
}

/// `GET /control/v1/tenants/{tenant_id}/statements` — **evidence** behind the `CostStatement`'s
/// `inference_usd`, never booked (I7).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct UsageStatement {
    /// The statement.
    pub statement_id: String,
    /// The caller.
    pub caller: String,
    /// The tenant.
    pub tenant_id: String,
    /// `YYYY-MM`.
    pub period: String,
    /// Revision.
    pub revision: u32,
    /// `open` or `closed`.
    pub status: String,
    /// `USD`.
    pub currency: String,
    /// The lines.
    pub lines: Vec<StatementLine>,
    /// Totals.
    #[schema(value_type = String)]
    pub total_usd: Decimal,
    /// `computed` or `reconciled`.
    pub basis: String,
    /// Ed25519 over the canonical JSON.
    pub signature: String,
}

/// `POST /control/v1/kill`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct KillRequest {
    /// `instance`, `group`, `client`, `tenant`, `label`, `model_provider` (`global` is staff-only).
    pub scope: String,
    /// The scope's id (`key=value` for `label`).
    pub id: String,
    /// The tenant (for every scope but `model_provider`).
    #[serde(default)]
    pub tenant_id: Option<String>,
    /// Why.
    pub reason: String,
    /// Who.
    pub issued_by: String,
}

/// `200` for a kill switch.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct KillCreated {
    /// Lift it with `DELETE /control/v1/kill/{kill_id}`.
    pub kill_id: String,
}

/// `POST /control/v1/instances/{instance_id}/capture`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct CaptureRequest {
    /// At most 24.
    pub hours: u8,
    /// Who approved.
    pub approver_subject: String,
    /// Why.
    pub reason: String,
}

/// `200` for a capture.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct CaptureCreated {
    /// The capture.
    pub capture_id: String,
}

/// One model provider's health.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct ModelProviderHealth {
    /// The provider.
    pub name: String,
    /// Healthy.
    pub ok: bool,
}

/// `GET /control/v1/health`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct InferenceHealth {
    /// `ok`.
    pub status: String,
    /// Per model provider (empty until routing exists).
    pub model_providers: Vec<ModelProviderHealth>,
}
