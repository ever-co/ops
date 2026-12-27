//! Provisioner API v1 — the wire types (provisioning spec §2A.3, §2A.4, §2B, §2C, §9.2, §9.3).
//!
//! Tenants, quotas and target policy are first-class resources (spec 014 decision 8). Nothing here
//! names a customer, a persona or a price for a buyer; labels are slugs and ids (PS §2A.3).

use std::collections::BTreeMap;

use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use utoipa::ToSchema;

use crate::ids::{check_labels, valid_id, valid_slug};

/// A machine's mode (PS §1 label `one.ever.co/mode`).
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, ToSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    /// A paid engagement.
    Production,
    /// A trial (30 days from the scheduled start; PS I9).
    Trial,
    /// A release eval on a throwaway machine.
    Eval,
}

impl Mode {
    /// `production`, `trial` or `eval`.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Production => "production",
            Self::Trial => "trial",
            Self::Eval => "eval",
        }
    }
}

/// How a machine is isolated (Q-CP5): `sandbox` = one `gVisor` pod per instance (Kubernetes only,
/// the default); `vm` = a VM guest. VM backends answer both with a VM.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum Isolation {
    /// A `gVisor`-sandboxed pod per instance.
    #[default]
    Sandbox,
    /// A VM guest (Hetzner, Proxmox, `KubeVirt`, other clouds).
    Vm,
}

impl Isolation {
    /// `sandbox` or `vm`.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Sandbox => "sandbox",
            Self::Vm => "vm",
        }
    }
}

/// Size classes (PS §9.1); `null` in a request = the tier's default.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum SizeClass {
    /// 2 vCPU / 4 GB.
    Small,
    /// 4 vCPU / 8 GB.
    Standard,
    /// 4 dedicated vCPU / 16 GB.
    Heavy,
    /// 8 dedicated vCPU / 32 GB.
    Xheavy,
}

impl SizeClass {
    /// vCPU and RAM (GB) of the class (PS §9.1).
    #[must_use]
    pub const fn shape(self) -> (u32, u32) {
        match self {
            Self::Small => (2, 4),
            Self::Standard => (4, 8),
            Self::Heavy => (4, 16),
            Self::Xheavy => (8, 32),
        }
    }

    /// The default class for a tier label (PS §9.1: engineer and senior → standard, lead → heavy,
    /// specialist → small; anything else → standard).
    #[must_use]
    pub fn for_tier(tier: Option<&str>) -> Self {
        match tier {
            Some("lead") => Self::Heavy,
            Some("specialist") => Self::Small,
            _ => Self::Standard,
        }
    }
}

/// A release channel of the base image.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum Channel {
    /// The current stable image.
    #[default]
    Stable,
    /// The canary image.
    Canary,
}

/// The machine table of a request (from the agent manifest's `[machine]`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct MachineRequest {
    /// `null` = the tier's default (PS §9.1).
    #[serde(default)]
    pub size_class: Option<SizeClass>,
    /// Data volume size; `null` = the class's default.
    #[serde(default)]
    pub disk_gb: Option<u32>,
    /// Extra egress profiles Ever One adds to its base sets (`registries-extra`, `browsers`).
    #[serde(default)]
    pub egress_profile: Vec<String>,
    /// `sandbox` (default) or `vm` (releases that need rootless Docker: `OpenClaw`, `OpenHands`).
    #[serde(default)]
    pub isolation: Isolation,
}

/// The caller's signed egress sets (PS §6.3).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct EgressAllow {
    /// Monotonic version.
    pub version: u64,
    /// Exact host names (no wildcards).
    pub hosts: Vec<String>,
    /// Ed25519 over the sets, the caller's egress-policy key (base64).
    pub signature: String,
}

/// The image a machine boots.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct ImageChoice {
    /// `stable` (default) or `canary`.
    #[serde(default)]
    pub channel: Channel,
    /// A pinned version (`2026.10`), or the channel's current one.
    #[serde(default)]
    pub version: Option<String>,
}

/// A one-time enrollment token the caller minted (IA §3.1). **Write-only**: Ever One renders it
/// for the machine and never stores, logs or returns it.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct EnrollmentToken {
    /// `etie_…`.
    pub token: String,
    /// When it stops working.
    #[serde(with = "time::serde::rfc3339")]
    pub expires_at: OffsetDateTime,
}

impl std::fmt::Debug for EnrollmentToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EnrollmentToken")
            .field("token", &"<redacted>")
            .field("expires_at", &self.expires_at)
            .finish()
    }
}

/// `POST /v1/machines` (and each item of a batch): a machine for one of the caller's instances.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct MachineSpec {
    /// The caller's instance id (opaque).
    pub instance_id: String,
    /// The tenant (Ever Ops: the provider id).
    pub tenant_id: String,
    /// The tenant's client (Ever Ops: the customer org id); required for `production` and `trial`.
    #[serde(default)]
    pub client_id: Option<String>,
    /// Opaque labels, at most 8 (Ever Ops: `engagement`, `team_engagement`, `agent`, `tier`).
    #[serde(default)]
    pub labels: BTreeMap<String, Option<String>>,
    /// Informational (Q-T1): `true` = an operated agent, `false` = an automated one.
    #[serde(default)]
    pub managed: bool,
    /// `production`, `trial` or `eval`.
    pub mode: Mode,
    /// The residency code (PS §8.6) the caller takes from its client.
    pub residency: String,
    /// `auto` (target policy decides) or a backend name.
    #[serde(default = "auto")]
    pub backend: String,
    /// One target the policy allows, or `null`.
    #[serde(default)]
    pub target_id: Option<String>,
    /// Size, disk, egress profiles, isolation.
    #[serde(default)]
    pub machine: MachineRequest,
    /// The caller's signed egress sets.
    #[serde(default)]
    pub egress_allow: Option<EgressAllow>,
    /// The image.
    #[serde(default)]
    pub image: ImageChoice,
    /// The write-only enrollment token.
    pub enrollment: EnrollmentToken,
}

fn auto() -> String {
    "auto".to_owned()
}

impl MachineSpec {
    /// The PS §2A.3 / §2B request rules that need no state. `required_labels` is the caller's
    /// registration (spec 014 §2.5 item 10).
    ///
    /// # Errors
    /// What is wrong, for a `422 invalid_request`.
    pub fn validate(&self, required_labels: &[String]) -> Result<(), String> {
        if !valid_id(&self.instance_id) {
            return Err("instance_id must match [A-Za-z0-9._-]{1,64}".into());
        }
        if !valid_id(&self.tenant_id) {
            return Err("tenant_id is required and must match [A-Za-z0-9._-]{1,64}".into());
        }
        match (&self.client_id, self.mode) {
            (Some(client), _) if !valid_id(client) => {
                return Err("client_id must match [A-Za-z0-9._-]{1,64}".into());
            }
            (None, Mode::Production | Mode::Trial) => {
                return Err("client_id is required for production and trial machines".into());
            }
            _ => {}
        }
        check_labels(&self.labels)?;
        if matches!(self.mode, Mode::Production | Mode::Trial) {
            for label in required_labels {
                if self.labels.get(label).and_then(Option::as_ref).is_none() {
                    return Err(format!(
                        "label `{label}` is required for production and trial machines of this caller"
                    ));
                }
            }
        }
        if !valid_slug(&self.residency) {
            return Err("residency must be a residency code (PS §8.6)".into());
        }
        if self.backend != "auto" && !valid_slug(&self.backend) {
            return Err("backend must be `auto` or a backend name".into());
        }
        if let Some(target) = &self.target_id
            && !valid_slug(target)
        {
            return Err("target_id must be a target id".into());
        }
        if self.enrollment.token.is_empty() || self.enrollment.token.len() > 256 {
            return Err("enrollment.token is required".into());
        }
        if let Some(egress) = &self.egress_allow
            && egress.hosts.iter().any(|h| h.contains('*') || h.is_empty())
        {
            return Err("egress_allow.hosts are exact names, no wildcards".into());
        }
        Ok(())
    }

    /// The size class this request resolves to.
    #[must_use]
    pub fn size_class(&self) -> SizeClass {
        self.machine.size_class.unwrap_or_else(|| {
            SizeClass::for_tier(self.labels.get("tier").and_then(|t| t.as_deref()))
        })
    }
}

/// A machine's state as callers see it (PS §2A.3 `MachineView.state`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum MachineState {
    /// Being created.
    Creating,
    /// Running.
    Running,
    /// Powered off (compute still billed on VM backends, A5).
    Stopped,
    /// VM backends: server deleted, volume kept; Kubernetes: stopped.
    Hibernated,
    /// Gone.
    Deleted,
    /// Behind the quarantine network mode.
    Quarantined,
    /// A job failed after compensation.
    Failed,
}

/// `202` for `POST /v1/machines`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct MachineAccepted {
    /// Ever One's machine id.
    pub machine_id: String,
    /// The job that creates it.
    pub pjob_id: String,
    /// `creating`.
    pub state: MachineState,
}

/// `202` for a lifecycle verb.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct JobAccepted {
    /// The job.
    pub pjob_id: String,
    /// The machine.
    pub machine_id: String,
    /// A new machine (resume after hibernation, image upgrade).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub new_machine_id: Option<String>,
}

/// The machine's tailnet device.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct TailnetView {
    /// The device.
    pub device_id: Option<String>,
    /// Its tailnet address.
    pub ip: Option<String>,
    /// Its tags.
    pub tags: Vec<String>,
}

/// The data volume.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct VolumeView {
    /// The backend's id.
    pub id: Option<String>,
    /// Size.
    pub size_gb: u32,
}

/// The machine's current certificate.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct IdentityView {
    /// The certificate serial.
    pub serial: Option<String>,
    /// When it expires.
    #[serde(default, with = "time::serde::rfc3339::option")]
    pub expires_at: Option<OffsetDateTime>,
}

/// `GET /v1/machines/{machine_id}` (PS §2A.3 `MachineView`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct MachineView {
    /// Ever One's id.
    pub machine_id: String,
    /// The caller's instance.
    pub instance_id: String,
    /// Tenant.
    pub tenant_id: String,
    /// Client.
    pub client_id: Option<String>,
    /// The caller's labels.
    pub labels: BTreeMap<String, Option<String>>,
    /// Q-T1 flag.
    pub managed: bool,
    /// Mode.
    pub mode: Mode,
    /// Where it runs.
    pub target_id: String,
    /// The target's backend.
    pub backend: String,
    /// `sandbox` on a `gVisor` pod; `vm` on every VM guest.
    pub isolation: Isolation,
    /// The backend's id (server id, VMID or object UID).
    pub provider_server_id: Option<String>,
    /// The backend's location.
    pub location: Option<String>,
    /// The backend's size name.
    pub size_name: Option<String>,
    /// The image.
    pub image_version: Option<String>,
    /// State.
    pub state: MachineState,
    /// The tailnet device.
    pub tailnet: TailnetView,
    /// The data volume.
    pub volume: VolumeView,
    /// The certificate.
    pub identity: IdentityView,
    /// When it was requested.
    #[serde(with = "time::serde::rfc3339")]
    pub created_at: OffsetDateTime,
    /// Estimated cost per running hour, when known.
    #[schema(value_type = Option<String>)]
    pub est_cost_eur_hour: Option<Decimal>,
}

/// A page of machines.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct MachinePage {
    /// The machines.
    pub items: Vec<MachineView>,
    /// The next page's cursor.
    pub next_cursor: Option<String>,
}

/// `POST /v1/machines/{id}:stop`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct StopRequest {
    /// `graceful` (default) or `force`.
    #[serde(default = "graceful")]
    pub mode: String,
    /// Seconds before the caller decides (default 90).
    #[serde(default = "ninety")]
    pub timeout_s: u32,
}

fn graceful() -> String {
    "graceful".to_owned()
}

const fn ninety() -> u32 {
    90
}

/// `POST /v1/machines/{id}:hibernate`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct HibernateRequest {
    /// A verified export newer than the machine's last running period (VM backends).
    #[serde(default)]
    pub export_id: Option<String>,
}

/// `POST /v1/machines/{id}:resume`, `:rejoin` and `:upgrade-image` carry a fresh token.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct ResumeRequest {
    /// Required for a hibernated machine (a new machine enrolls).
    #[serde(default)]
    pub enrollment: Option<EnrollmentToken>,
}

/// `POST /v1/machines/{id}:rejoin`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct RejoinRequest {
    /// The fresh token.
    pub enrollment: EnrollmentToken,
}

/// `POST /v1/machines/{id}:snapshot`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct SnapshotRequest {
    /// `root` or `forensic`.
    pub kind: String,
    /// Why.
    pub reason: String,
    /// How long to keep it.
    pub retention_days: u16,
}

/// `POST /v1/machines/{id}/exports`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct ExportRequest {
    /// `offboarding`, `hibernate`, `safety`, `incident` or `trial_end`.
    pub reason: String,
    /// The engagement's 7–180 (Q8) for offboarding and hibernation; 7 for safety exports.
    pub retention_days: u16,
}

/// The presigned multipart upload of an export.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct UploadPlan {
    /// One URL per part.
    pub urls: Vec<String>,
    /// Part size in bytes.
    pub part_size: u64,
    /// When the URLs expire.
    #[serde(with = "time::serde::rfc3339")]
    pub expires_at: OffsetDateTime,
}

/// `201` for `POST /v1/machines/{id}/exports`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct ExportCreated {
    /// The export.
    pub export_id: String,
    /// Where to upload it.
    pub upload: UploadPlan,
    /// Kept until.
    #[serde(with = "time::serde::rfc3339")]
    pub retention_until: OffsetDateTime,
}

/// The runtime's manifest of an uploaded export.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct ExportManifest {
    /// Files in the tar.
    pub file_count: u64,
    /// Plaintext bytes.
    pub bytes: u64,
    /// The runtime's checksum of the tar.
    pub sha256_tar: String,
}

/// `POST /v1/exports/{export_id}:complete`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct ExportComplete {
    /// The manifest Ever One verifies against (PS §7.6 E3).
    pub manifest: ExportManifest,
}

/// An export's state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ExportState {
    /// Waiting for the upload.
    Pending,
    /// Being verified.
    Verifying,
    /// Fully verified (stream-decrypted, `tar -t`, counts and Ever One's own checksum).
    Verified,
    /// A check failed.
    Failed,
    /// Crypto-shredded.
    Wiped,
}

/// `GET /v1/exports/{export_id}` (PS §7.6 `ExportView`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct ExportView {
    /// The export.
    pub export_id: String,
    /// The instance.
    pub instance_id: String,
    /// The machine it came from.
    pub machine_id: String,
    /// Why.
    pub reason: String,
    /// State.
    pub state: ExportState,
    /// Ever One's figures, once verified.
    pub file_count: Option<u64>,
    /// Plaintext bytes.
    pub bytes: Option<u64>,
    /// Ever One's checksum of the ciphertext.
    pub sha256_ciphertext: Option<String>,
    /// Ever One's checksum of the tar.
    pub sha256_tar: Option<String>,
    /// The failed check.
    pub failed_check: Option<String>,
    /// Kept until.
    #[serde(with = "time::serde::rfc3339")]
    pub retention_until: OffsetDateTime,
    /// Under legal hold.
    pub legal_hold: bool,
    /// When.
    #[serde(with = "time::serde::rfc3339")]
    pub created_at: OffsetDateTime,
}

/// `POST /v1/exports/{export_id}:handover`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct HandoverRequest {
    /// The age public key to re-encrypt to.
    pub age_recipient: String,
    /// `customer` or `caller_held`.
    pub recipient_kind: String,
    /// Link lifetime (default 72).
    #[serde(default = "seventy_two")]
    pub ttl_h: u16,
}

const fn seventy_two() -> u16 {
    72
}

/// `200` for a hand-over.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct HandoverView {
    /// The hand-over.
    pub handover_id: String,
    /// Presigned GET of the re-encrypted object.
    pub url: String,
    /// When it expires.
    #[serde(with = "time::serde::rfc3339")]
    pub expires_at: OffsetDateTime,
}

/// `PUT /v1/instances/{instance_id}/legal-hold`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct LegalHoldRequest {
    /// Set or lift.
    pub legal_hold: bool,
    /// Why.
    pub reason: String,
    /// The case.
    #[serde(default)]
    pub case_ref: Option<String>,
}

/// `200` for a legal hold.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct LegalHoldView {
    /// Set.
    pub legal_hold: bool,
    /// By whom (the caller and its subject).
    pub set_by: String,
    /// When.
    #[serde(with = "time::serde::rfc3339")]
    pub set_at: OffsetDateTime,
}

/// `POST /v1/machines/{id}:upgrade-image`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct UpgradeImageRequest {
    /// The image to move to.
    pub target_image_version: String,
    /// The new machine's token.
    pub enrollment: EnrollmentToken,
}

/// `POST /v1/machines/{id}:resize`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct ResizeRequest {
    /// A new size class.
    #[serde(default)]
    pub size_class: Option<SizeClass>,
    /// A larger volume.
    #[serde(default)]
    pub volume_gb: Option<u32>,
}

/// `POST /v1/machines/{id}:quarantine` and `:revoke`, `:rotate-identity`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct ReasonRequest {
    /// Why.
    pub reason: String,
    /// The incident (`:quarantine`).
    #[serde(default)]
    pub incident_id: Option<String>,
}

/// `PUT /v1/machines/{id}/egress`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct EgressUpdate {
    /// The new signed sets.
    pub egress_allow: EgressAllow,
}

/// `POST /v1/machines/{id}:issue-identity` (Ever Ops's enroll handler, after it consumed the token).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct IssueIdentityRequest {
    /// PEM CSR (CN `ins_<id>`).
    pub csr: String,
    /// The backend's id the runtime reported.
    pub provider_server_id: String,
    /// The enrollment request's source address (Hetzner binds it).
    #[serde(default)]
    pub source_ip: Option<String>,
    /// The image the runtime reports.
    pub image_version: String,
    /// The runtime's boot id.
    pub boot_id: String,
    /// IA §3.3 `host_facts`.
    #[serde(default)]
    pub host_facts: serde_json::Value,
    /// A `:rejoin` re-enrollment.
    #[serde(default)]
    pub reenroll: bool,
}

/// The volume's encryption, for the runtime's unlock step.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct VolumeEncryption {
    /// `luks` (VM guests) or `csi` (`sandbox` pods).
    pub encryption: String,
    /// Where the guest sees the device.
    #[serde(default)]
    pub device_hint: Option<String>,
}

/// Ever One's endpoints for the machine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct MachineEndpoints {
    /// The secrets edge.
    pub bao_edge: String,
    /// The inference gateway.
    pub inference: String,
    /// Log shipping.
    pub loki: String,
}

/// `200` for `:issue-identity`: what Ever One issues (IA §3.3 "From: Ever One" rows).
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct IdentityMaterial {
    /// The 7-day certificate, URI SAN `spiffe://one.ever.co/instance/<id>`.
    pub client_cert: String,
    /// The chain to the Instance CA.
    pub ca_chain: String,
    /// Single-use, 15 min (secret).
    pub tailscale_auth_key: String,
    /// `instance-<id>`.
    pub bao_role: String,
    /// The volume's encryption.
    pub volume: VolumeEncryption,
    /// Ever One's endpoints.
    pub endpoints: MachineEndpoints,
    /// Log and metric settings.
    #[serde(default)]
    pub telemetry: serde_json::Value,
}

impl std::fmt::Debug for IdentityMaterial {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("IdentityMaterial")
            .field("bao_role", &self.bao_role)
            .field("tailscale_auth_key", &"<redacted>")
            .finish_non_exhaustive()
    }
}

/// `POST /v1/machines/{id}:renew-identity`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct RenewIdentityRequest {
    /// A CSR for a **new** key.
    pub csr: String,
    /// The current serial.
    pub current_serial: String,
    /// After a forced rotation.
    #[serde(default)]
    pub rotate_nonce: Option<String>,
}

/// `200` for a renewal.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct CertBundle {
    /// The new certificate.
    pub client_cert: String,
    /// The chain.
    pub ca_chain: String,
}

/// `200` for `:rotate-identity`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct RotateIdentityResponse {
    /// The one-shot nonce the caller sends in `instance.command rotate`.
    pub rotate_nonce: String,
}

/// `POST /v1/machines/{id}:destroy`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct DestroyRequest {
    /// Why (`offboarding`, `trial`, `incident`, `hibernate`, `provision_failed`, `eval_runner`, …).
    pub reason: String,
    /// The caller's approvals; two distinct ones for a prod archive destroy.
    #[serde(default)]
    pub approval_refs: Vec<String>,
    /// The verified export (`archive`).
    #[serde(default)]
    pub export_id: Option<String>,
    /// `archive` (default) or `destroy_now` (never held a client workspace).
    #[serde(default = "archive")]
    pub mode: String,
}

fn archive() -> String {
    "archive".to_owned()
}

/// `POST /v1/instances/{instance_id}:wipe`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct WipeRequest {
    /// Two in prod before `retention_until` (early deletion).
    #[serde(default)]
    pub approval_refs: Vec<String>,
}

/// `POST /v1/batches` (PS §7.10): a group's machines in one request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct BatchRequest {
    /// Ever Ops: the team engagement.
    pub group_id: String,
    /// `best_effort` (default, Q-NEW-P20) or `all_or_nothing`.
    #[serde(default = "best_effort")]
    pub mode: String,
    /// Every member on one target (default true).
    #[serde(default = "yes")]
    pub same_target: bool,
    /// The members.
    pub items: Vec<MachineSpec>,
}

impl BatchRequest {
    /// The PS §7.10 request rules that need no state: 1–50 members of one tenant, each valid
    /// ([`MachineSpec::validate`]), sharing one residency when `same_target`.
    ///
    /// # Errors
    /// What is wrong, for a `422 invalid_request`.
    pub fn validate(&self, required_labels: &[String]) -> Result<(), String> {
        if !valid_id(&self.group_id) {
            return Err("group_id must match [A-Za-z0-9._-]{1,64}".into());
        }
        if !matches!(self.mode.as_str(), "best_effort" | "all_or_nothing") {
            return Err("mode is best_effort or all_or_nothing".into());
        }
        let Some(first) = self.items.first() else {
            return Err("a batch has at least one item".into());
        };
        if self.items.len() > 50 {
            return Err("a batch has at most 50 items".into());
        }
        for item in &self.items {
            item.validate(required_labels)?;
            if item.tenant_id != first.tenant_id {
                return Err("a batch belongs to one tenant".into());
            }
            if self.same_target && item.residency != first.residency {
                return Err("same_target batches share one residency".into());
            }
        }
        Ok(())
    }
}

fn best_effort() -> String {
    "best_effort".to_owned()
}

const fn yes() -> bool {
    true
}

/// `202` for a batch.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct BatchAccepted {
    /// The batch.
    pub batch_id: String,
    /// Each member's machine.
    pub machines: Vec<MachineAccepted>,
}

/// One member of a batch.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct BatchMember {
    /// The instance.
    pub instance_id: String,
    /// Its machine.
    pub machine_id: String,
    /// Its state.
    pub state: MachineState,
    /// The step it is on.
    pub step: Option<String>,
    /// Why it failed.
    pub error: Option<String>,
}

/// `GET /v1/batches/{batch_id}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct BatchView {
    /// The batch.
    pub batch_id: String,
    /// The group.
    pub group_id: String,
    /// `provisioning`, `ready`, `partial` or `failed`.
    pub state: String,
    /// The members.
    pub members: Vec<BatchMember>,
}

/// One event (PS §2A.4); delivered at least once, ordered per machine; dedupe on `id`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct Event {
    /// The event id.
    pub id: String,
    /// `machine.running`, `export.verified`, `quota.warning`, …
    #[serde(rename = "type")]
    pub kind: String,
    /// When.
    #[serde(with = "time::serde::rfc3339")]
    pub at: OffsetDateTime,
    /// The machine.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub machine_id: Option<String>,
    /// The instance.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instance_id: Option<String>,
    /// The tenant.
    pub tenant_id: String,
    /// The client.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_id: Option<String>,
    /// The target.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_id: Option<String>,
    /// The job.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pjob_id: Option<String>,
    /// The batch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub batch_id: Option<String>,
    /// The machine's labels.
    #[serde(default)]
    pub labels: BTreeMap<String, Option<String>>,
    /// Type-specific data.
    #[serde(default)]
    pub data: serde_json::Value,
}

/// `GET /v1/events`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct EventPage {
    /// The events after the cursor.
    pub events: Vec<Event>,
    /// Pass back as `after`.
    pub cursor: String,
}

/// One step of a job.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct JobStep {
    /// The step (`P4`, `create`, …).
    pub step: String,
    /// `pending`, `running`, `succeeded` or `failed`.
    pub state: String,
    /// Attempts so far.
    pub attempts: u32,
    /// The last error.
    pub last_error: Option<String>,
}

/// `GET /v1/jobs/{pjob_id}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct JobView {
    /// The job.
    pub pjob_id: String,
    /// `machine.provision`, `machine.stop`, …
    pub kind: String,
    /// `running`, `succeeded` or `failed`.
    pub state: String,
    /// The machine.
    pub machine_id: Option<String>,
    /// Its steps.
    pub steps: Vec<JobStep>,
}

/// What a target can take (PS §3.1 `CapacityReport`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct CapacityReport {
    /// The locations with room for the size.
    pub location_ok: Vec<String>,
    /// Whether the size exists there.
    pub size_available: bool,
    /// Machines on the target now.
    pub project_used: u32,
    /// The target's limit.
    pub project_limit: u32,
}

/// One candidate of a placement, in PS §2C order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct Candidate {
    /// The target.
    pub target_id: String,
    /// Its backend.
    pub backend: String,
    /// `null` until the backend can report capacity (spec 014 decision 11).
    pub capacity: Option<CapacityReport>,
    /// `null` until the price is known (rate cards are known; provider pricing needs the backend).
    #[schema(value_type = Option<String>)]
    pub est_cost_eur_hour: Option<Decimal>,
    /// Whether it could take the machine now (limits, capacity, cost ceiling).
    pub eligible: bool,
    /// Why not.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// A quota's headroom.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct Headroom {
    /// The limit.
    pub limit: u32,
    /// In use.
    pub used: u32,
}

/// `GET /v1/capacity`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct CapacityResponse {
    /// The policy's candidates, in order.
    pub candidates: Vec<Candidate>,
    /// The target the policy would choose now.
    pub chosen_target_id: Option<String>,
    /// The tenant's machine quota.
    pub tenant_quota: Headroom,
}

/// `PUT /v1/tenants/{tenant_id}/quota` — every field optional; a missing one takes the
/// installation's default (PS §9.2, Q-NEW-P14).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct TenantQuota {
    /// All non-deleted machines.
    #[serde(default)]
    pub max_machines: Option<u32>,
    /// Running machines.
    #[serde(default)]
    pub max_running: Option<u32>,
    /// vCPU over running machines.
    #[serde(default)]
    pub max_vcpu: Option<u32>,
    /// Concurrent provisioning jobs.
    #[serde(default)]
    pub max_concurrent_provisioning: Option<u32>,
    /// Soft monthly machine-spend cap, EUR.
    #[serde(default)]
    #[schema(value_type = Option<String>)]
    pub max_machine_eur_month: Option<Decimal>,
    /// Direct Tailscale SSH for the tenant's operators.
    #[serde(default)]
    pub direct_ssh: Option<bool>,
    /// A compare-and-set precondition: the current version.
    #[serde(default)]
    pub version: Option<u64>,
}

/// The largest count a quota field holds (it is stored as a 32-bit signed integer).
pub const QUOTA_COUNT_MAX: u32 = 2_147_483_647;

impl TenantQuota {
    /// The rules that need no state: counts fit their column, and the spend cap is a
    /// non-negative amount of at most 10 integer digits and 2 decimals (`numeric(12,2)`).
    ///
    /// # Errors
    /// What is wrong, for a `422 invalid_request`.
    pub fn validate(&self) -> Result<(), String> {
        for (name, value) in [
            ("max_machines", self.max_machines),
            ("max_running", self.max_running),
            ("max_vcpu", self.max_vcpu),
            (
                "max_concurrent_provisioning",
                self.max_concurrent_provisioning,
            ),
        ] {
            if value.is_some_and(|v| v > QUOTA_COUNT_MAX) {
                return Err(format!("{name} is at most {QUOTA_COUNT_MAX}"));
            }
        }
        if let Some(cap) = self.max_machine_eur_month {
            if cap.is_sign_negative() {
                return Err("max_machine_eur_month cannot be negative".to_owned());
            }
            if cap.normalize().scale() > 2 {
                return Err("max_machine_eur_month has at most 2 decimals".to_owned());
            }
            if cap >= Decimal::from(10_000_000_000_u64) {
                return Err("max_machine_eur_month is below 10000000000".to_owned());
            }
        }
        Ok(())
    }
}

/// What a tenant uses now.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct QuotaUsage {
    /// Non-deleted machines.
    pub machines: u32,
    /// Running machines.
    pub running: u32,
    /// vCPU of running machines.
    pub vcpu: u32,
    /// Provisioning jobs in flight.
    pub provisioning: u32,
}

/// `GET/PUT /v1/tenants/{tenant_id}/quota`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct TenantQuotaView {
    /// The tenant (scoped to the caller).
    pub tenant_id: String,
    /// All non-deleted machines.
    pub max_machines: u32,
    /// Running machines.
    pub max_running: u32,
    /// vCPU over running machines.
    pub max_vcpu: u32,
    /// Concurrent provisioning jobs.
    pub max_concurrent_provisioning: u32,
    /// Soft monthly machine-spend cap, EUR.
    #[schema(value_type = Option<String>)]
    pub max_machine_eur_month: Option<Decimal>,
    /// Direct Tailscale SSH.
    pub direct_ssh: bool,
    /// Current use.
    pub used: QuotaUsage,
    /// Bumped on every write.
    pub version: u64,
    /// When it last changed.
    #[serde(with = "time::serde::rfc3339")]
    pub updated_at: OffsetDateTime,
}

/// A target policy's cost ceilings.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct CostCeiling {
    /// Highest estimated EUR per machine-hour.
    #[serde(default)]
    #[schema(value_type = Option<String>)]
    pub eur_per_machine_hour: Option<Decimal>,
    /// Highest month-to-date machine spend, EUR.
    #[serde(default)]
    #[schema(value_type = Option<String>)]
    pub eur_per_month: Option<Decimal>,
}

/// The narrowing fields of a target policy (also a mode override). `null` = no restriction from
/// this layer.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct PolicyLayer {
    /// Allowed backends (`k8s`, `hetzner`, `proxmox`, a cloud).
    #[serde(default)]
    pub allowed_backends: Option<Vec<String>>,
    /// Allowed target ids.
    #[serde(default)]
    pub allowed_targets: Option<Vec<String>>,
    /// Preferred backend.
    #[serde(default)]
    pub default_backend: Option<String>,
    /// Preferred target.
    #[serde(default)]
    pub default_target: Option<String>,
    /// Allowed regions (PS §8.6 location groups).
    #[serde(default)]
    pub regions: Option<Vec<String>>,
    /// Allowed residency codes.
    #[serde(default)]
    pub residency: Option<Vec<String>>,
    /// Cost ceilings.
    #[serde(default)]
    pub cost_ceiling: Option<CostCeiling>,
    /// `sandbox` or `vm` (Q-CP5); `vm` wins over `sandbox` across layers.
    #[serde(default)]
    pub k8s_isolation: Option<Isolation>,
}

/// `PUT /v1/tenants/{tenant_id}/target-policy` and the client variant (PS §2C).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct TargetPolicy {
    /// The narrowing fields.
    #[serde(flatten)]
    pub layer: PolicyLayer,
    /// Per mode: may change defaults, never widen an allowed set.
    #[serde(default)]
    pub mode_overrides: BTreeMap<Mode, PolicyLayer>,
    /// A compare-and-set precondition on write; the stored version on read.
    #[serde(default)]
    pub version: Option<u64>,
}

/// `GET/PUT …/target-policy`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct TargetPolicyView {
    /// The tenant.
    pub tenant_id: String,
    /// The client, for a client policy.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_id: Option<String>,
    /// The policy as stored.
    pub policy: TargetPolicy,
    /// Bumped on every write.
    pub version: u64,
    /// When it last changed.
    #[serde(with = "time::serde::rfc3339")]
    pub updated_at: OffsetDateTime,
}

/// A target's owner.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum TargetOwner {
    /// The installation's own account.
    Platform,
    /// A tenant's own account, cluster or hardware.
    Tenant,
}

/// A target's state.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum TargetState {
    /// Takes new machines.
    #[default]
    Active,
    /// No new machines.
    Draining,
    /// Off (refused while machines exist).
    Disabled,
}

/// A target's limits (PS §2C).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct TargetLimits {
    /// Machines.
    #[serde(default)]
    pub max_machines: Option<u32>,
    /// Running machines.
    #[serde(default)]
    pub max_running: Option<u32>,
    /// vCPU.
    #[serde(default)]
    pub max_vcpu: Option<u32>,
    /// Concurrent provisioning jobs.
    #[serde(default)]
    pub max_concurrent_provisioning: Option<u32>,
}

/// A rate card (Kubernetes, Proxmox, self-hosted hardware).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct RateCard {
    /// EUR per vCPU-hour.
    #[schema(value_type = String)]
    pub eur_per_vcpu_hour: Decimal,
    /// EUR per GB-hour of RAM.
    #[schema(value_type = String)]
    pub eur_per_gb_ram_hour: Decimal,
    /// EUR per GB-month of disk.
    #[schema(value_type = String)]
    pub eur_per_gb_disk_month: Decimal,
    /// EUR per month for an IPv4.
    #[serde(default)]
    #[schema(value_type = String)]
    pub eur_per_ipv4_month: Decimal,
}

/// How a target's cost is known (PS §2C `cost_model`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct CostModel {
    /// `provider_pricing`, `rate_card` or `tenant_paid`.
    pub kind: String,
    /// The card, for `rate_card`.
    #[serde(default)]
    pub rate_card: Option<RateCard>,
}

/// One target as a tenant sees it (PS §2C `TargetView`; credentials are never included).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct TargetView {
    /// `tgt_…` or a platform slug.
    pub target_id: String,
    /// The backend that drives it.
    pub backend: String,
    /// Platform or tenant.
    pub owner: TargetOwner,
    /// For display; never a customer name.
    pub display_name: String,
    /// Where it runs.
    pub locations: Vec<String>,
    /// The location groups it serves (spec 014 decision 15).
    pub regions: Vec<String>,
    /// The residency codes it serves.
    pub residency_codes: Vec<String>,
    /// Kubernetes: `sandbox` and/or `vm`; VM backends: `vm`.
    pub isolation_modes: Vec<Isolation>,
    /// Its limits.
    pub limits: TargetLimits,
    /// Its cost model.
    pub cost_model: CostModel,
    /// Its state.
    pub state: TargetState,
    /// Whether this installation's backend for it is registered.
    pub backend_available: bool,
    /// When `:verify` last ran.
    #[serde(default, with = "time::serde::rfc3339::option")]
    pub verified_at: Option<OffsetDateTime>,
}

/// `PUT /v1/tenants/{tenant_id}/targets/{target_id}`: a tenant-owned target (PS §2C `TargetSpec`).
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct TargetSpec {
    /// The backend.
    pub backend: String,
    /// For the tenant's admins.
    pub display_name: String,
    /// **Write-only**: stored in the secrets backend, never returned or logged.
    pub credentials: serde_json::Value,
    /// Backend settings.
    #[serde(default)]
    pub config: serde_json::Value,
    /// Declared locations.
    #[serde(default)]
    pub locations: Vec<String>,
    /// Declared regions.
    #[serde(default)]
    pub regions: Vec<String>,
    /// Declared residency codes.
    #[serde(default)]
    pub residency_codes: Vec<String>,
    /// Which of the tenant's clients it admits (`all` or a list).
    #[serde(default)]
    pub admits_clients: Option<Vec<String>>,
    /// Limits.
    #[serde(default)]
    pub limits: TargetLimits,
    /// Cost model (`tenant_paid` for a target the tenant pays directly).
    pub cost_model: CostModel,
}

impl std::fmt::Debug for TargetSpec {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TargetSpec")
            .field("backend", &self.backend)
            .field("display_name", &self.display_name)
            .field("credentials", &"<redacted>")
            .finish_non_exhaustive()
    }
}

/// One probe of a target verification.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct VerifyCheck {
    /// The probe.
    pub check: String,
    /// `reachability`, `permission_positive`, `permission_negative`, `capability`, `isolation`.
    pub class: String,
    /// Whether the report fails without it.
    pub required: bool,
    /// Passed.
    pub ok: bool,
    /// What was seen.
    pub detail: String,
    /// How long it took.
    pub duration_ms: u64,
}

/// `POST …/targets/{target_id}:verify` (PS §2C `VerifyReport`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct VerifyReport {
    /// The target.
    pub target_id: String,
    /// Its backend.
    pub backend: String,
    /// When.
    #[serde(with = "time::serde::rfc3339")]
    pub verified_at: OffsetDateTime,
    /// Every required check passed.
    pub ok: bool,
    /// The probes.
    pub checks: Vec<VerifyCheck>,
    /// The isolation modes found.
    pub isolation_modes: Vec<Isolation>,
    /// `minimal` or `too_broad` (which fails the report).
    pub credential_scope: String,
    /// Where the backend says it runs.
    pub locations_observed: Vec<String>,
    /// The declared residency codes hold.
    pub residency_ok: bool,
    /// The next scheduled run.
    #[serde(default, with = "time::serde::rfc3339::option")]
    pub next_verify_at: Option<OffsetDateTime>,
}

/// `GET /v1/images`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct ImageView {
    /// `2026.10`.
    pub version: String,
    /// The channel.
    pub channel: Channel,
    /// When it was built.
    #[serde(with = "time::serde::rfc3339")]
    pub created_at: OffsetDateTime,
    /// Supported until.
    #[serde(default, with = "time::serde::rfc3339::option")]
    pub supported_until: Option<OffsetDateTime>,
}

/// `GET /v1/runtime-releases` (IA §10.3).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct RuntimeRelease {
    /// The runtime binary's version.
    pub version: String,
    /// Presigned download URL.
    pub url: String,
    /// Its checksum.
    pub sha256: String,
    /// Its minisign signature.
    pub minisig: String,
    /// `canary`, `10%` or `100%`.
    pub stage: String,
    /// When the stage opened.
    #[serde(with = "time::serde::rfc3339")]
    pub open_since: OffsetDateTime,
}

/// One row of `GET /v1/cost-report` (PS §9.3 `CostReportRow`). Cost only, at cost.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct CostReportRow {
    /// Start of the period.
    #[serde(with = "time::serde::rfc3339")]
    pub period_start: OffsetDateTime,
    /// End of the period.
    #[serde(with = "time::serde::rfc3339")]
    pub period_end: OffsetDateTime,
    /// The caller.
    pub caller: String,
    /// The tenant.
    pub tenant_id: String,
    /// The client.
    pub client_id: Option<String>,
    /// The group.
    pub group_id: Option<String>,
    /// The caller's labels.
    pub labels: BTreeMap<String, Option<String>>,
    /// The instance.
    pub instance_id: Option<String>,
    /// Every machine it used.
    pub machine_ids: Vec<String>,
    /// Q-T1 flag.
    pub managed: bool,
    /// Mode.
    pub mode: Option<Mode>,
    /// Where (`multi` when it moved).
    pub target_id: Option<String>,
    /// Its backend.
    pub backend: Option<String>,
    /// Its location.
    pub location: Option<String>,
    /// Hours running.
    #[schema(value_type = String)]
    pub running_hours: Decimal,
    /// Hours stopped.
    #[schema(value_type = String)]
    pub stopped_hours: Decimal,
    /// Hours hibernated.
    #[schema(value_type = String)]
    pub hibernated_hours: Decimal,
    /// Compute.
    #[schema(value_type = String)]
    pub compute_eur: Decimal,
    /// Volumes.
    #[schema(value_type = String)]
    pub volume_eur: Decimal,
    /// IPv4.
    #[schema(value_type = String)]
    pub ipv4_eur: Decimal,
    /// Export storage.
    #[schema(value_type = String)]
    pub object_storage_eur: Decimal,
    /// Traffic.
    #[schema(value_type = String)]
    pub traffic_eur: Decimal,
    /// The five above.
    #[schema(value_type = String)]
    pub machine_eur: Decimal,
    /// ECB mean rate.
    #[schema(value_type = String)]
    pub fx_eur_usd: Decimal,
    /// Machine cost in USD.
    #[schema(value_type = String)]
    pub machine_usd: Decimal,
    /// Inference cost from the gateway's statement.
    #[schema(value_type = String)]
    pub inference_usd: Decimal,
    /// `machine_usd + inference_usd`: the at-cost pass-through amount.
    #[schema(value_type = String)]
    pub total_usd: Decimal,
    /// `provider_pricing`, `rate_card`, `tenant_paid` or `mixed`.
    pub cost_basis: String,
    /// `estimated` or `reconciled`.
    pub basis_state: String,
    /// Adjustment rows: the statement they correct.
    pub adjustment_of: Option<String>,
}

/// `GET /v1/tenants/{tenant_id}/cost-statements` (PS §9.3): the only Ever One document a caller
/// books (I7).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct CostStatement {
    /// The statement.
    pub statement_id: String,
    /// The caller.
    pub caller: String,
    /// The tenant.
    pub tenant_id: String,
    /// `YYYY-MM`.
    pub period: String,
    /// Revision while open.
    pub revision: u32,
    /// `open` or `closed`.
    pub status: String,
    /// Per instance.
    pub rows: Vec<CostReportRow>,
    /// Totals.
    #[serde(default)]
    pub totals: serde_json::Value,
    /// Corrections of earlier statements.
    #[serde(default)]
    pub adjustments: Vec<serde_json::Value>,
    /// Ed25519 over the canonical JSON, Ever One's statement key.
    pub signature: String,
}

#[cfg(test)]
mod tests {
    use super::{MachineSpec, Mode, SizeClass, TargetPolicy, TenantQuota};
    use serde_json::json;

    fn spec() -> serde_json::Value {
        json!({
            "instance_id": "0192f4a0-7c3e-7d2a-9b1e-3c5d8e2f4a61",
            "tenant_id": "01jb",
            "client_id": "01jc",
            "labels": { "engagement": "01jd", "team_engagement": null, "agent": "juno-caldris", "tier": "lead" },
            "managed": true,
            "mode": "production",
            "residency": "eu",
            "machine": { "egress_profile": ["browsers"], "isolation": "sandbox" },
            "enrollment": { "token": "etie_x", "expires_at": "2026-10-24T10:15:00Z" }
        })
    }

    #[test]
    fn the_ps_example_parses_and_validates() {
        let spec: MachineSpec = serde_json::from_value(spec()).expect("parses");
        assert_eq!(spec.backend, "auto", "auto by default");
        assert_eq!(
            spec.size_class(),
            SizeClass::Heavy,
            "lead → heavy (PS §9.1)"
        );
        assert!(spec.validate(&["engagement".to_owned()]).is_ok());
        assert!(
            !format!("{spec:?}").contains("etie_x"),
            "the token never reaches a log"
        );
    }

    #[test]
    fn ps_2b_rule_1_tenant_client_and_required_labels() {
        let mut no_client: MachineSpec = serde_json::from_value(spec()).expect("parses");
        no_client.client_id = None;
        assert!(
            no_client.validate(&[]).is_err(),
            "production needs a client"
        );
        no_client.mode = Mode::Eval;
        assert!(no_client.validate(&[]).is_ok(), "an eval does not");
        let mut no_engagement: MachineSpec = serde_json::from_value(spec()).expect("parses");
        no_engagement.labels.remove("engagement");
        assert!(no_engagement.validate(&["engagement".to_owned()]).is_err());
        assert!(no_engagement.validate(&[]).is_ok());
        let mut missing = spec();
        missing.as_object_mut().expect("object").remove("tenant_id");
        assert!(serde_json::from_value::<MachineSpec>(missing).is_err());
    }

    #[test]
    fn a_policy_reads_the_ps_2c_example() {
        let policy: TargetPolicy = serde_json::from_value(json!({
            "allowed_backends": ["hetzner", "k8s", "proxmox"],
            "allowed_targets": null,
            "default_backend": "hetzner",
            "default_target": null,
            "regions": ["eu-central", "eu-north"],
            "residency": ["eu", "eu-de", "eu-strict"],
            "cost_ceiling": { "eur_per_machine_hour": "0.10", "eur_per_month": "2000" },
            "k8s_isolation": "sandbox",
            "mode_overrides": {
                "trial": { "default_backend": "proxmox", "default_target": "pve-homelab" },
                "eval": { "allowed_backends": ["hetzner", "proxmox"] }
            },
            "version": 7
        }))
        .expect("parses");
        assert_eq!(policy.version, Some(7));
        assert_eq!(
            policy.mode_overrides[&Mode::Trial]
                .default_target
                .as_deref(),
            Some("pve-homelab")
        );
    }

    #[test]
    fn a_quota_fits_its_columns() {
        let quota =
            |v: serde_json::Value| -> TenantQuota { serde_json::from_value(v).expect("parses") };
        assert!(
            quota(json!({ "max_machines": 4, "max_machine_eur_month": "2000.50" }))
                .validate()
                .is_ok()
        );
        assert!(
            quota(json!({ "max_machines": 3_000_000_000_u64 }))
                .validate()
                .is_err()
        );
        assert!(
            quota(json!({ "max_vcpu": 2_147_483_647_u64 }))
                .validate()
                .is_ok()
        );
        assert!(
            quota(json!({ "max_machine_eur_month": "-1" }))
                .validate()
                .is_err()
        );
        assert!(
            quota(json!({ "max_machine_eur_month": "10000000000" }))
                .validate()
                .is_err()
        );
        assert!(
            quota(json!({ "max_machine_eur_month": "9999999999.99" }))
                .validate()
                .is_ok()
        );
        assert!(
            quota(json!({ "max_machine_eur_month": "1.005" }))
                .validate()
                .is_err()
        );
        assert!(
            quota(json!({ "max_machine_eur_month": "1.500" }))
                .validate()
                .is_ok()
        );
    }
}
