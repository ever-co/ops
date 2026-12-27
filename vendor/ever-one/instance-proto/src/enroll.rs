//! Enrollment — the one definition (instance-agent spec §3.3; reconciliation I1). PS §5.4, Ever Ops's
//! api-spec §7 and every controller refer to these bodies; nobody else defines them.
//!
//! `POST https://ops-instance.ever.co/v1/instance/enroll` (Ever Ops; each controller publishes its own
//! public enrollment base), public HTTPS, no client certificate, the token **in the body**, 10
//! requests per minute per source IP. The controller checks and consumes the token, gets the
//! identity material from Ever One (`:issue-identity`) and signs the combined response
//! (`Ever-Signature`, Ed25519 over the canonical JSON). Every failure is
//! `401 {"error":"enrollment_refused","reason":<code>}`.

use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use utoipa::ToSchema;

/// What the runtime reports about the machine it runs on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct HostFacts {
    /// The backend's id (server id, VMID, pod UID).
    pub provider_server_id: String,
    /// The kernel's boot id.
    pub boot_id: String,
    /// `k8s`, `hetzner`, `proxmox`, …
    pub backend: String,
    /// `sandbox` or `vm`.
    pub isolation: String,
    /// `x86_64`, `aarch64`.
    pub arch: String,
    /// vCPU.
    pub vcpu: u32,
    /// Memory, MB.
    pub mem_mb: u64,
    /// Disk, GB.
    pub disk_gb: u64,
    /// `ag-<short10>`.
    pub ts_hostname: String,
    /// The runtime binary's version.
    pub agent_version: String,
    /// The `instance-proto` version the runtime speaks.
    pub instance_proto_version: String,
}

/// `POST /v1/instance/enroll` request.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct EnrollRequest {
    /// From `enroll.toml`.
    pub instance_id: String,
    /// As recorded by Ever One.
    pub machine_id: String,
    /// The one-time `etie_…` token (never in a header or URL).
    pub token: String,
    /// PEM CSR for a key generated on tmpfs (Ed25519 or P-256), CN `ins_<id>`.
    pub csr: String,
    /// `/etc/ever-instance-agent/image-version`.
    pub image_version: String,
    /// The image tests' and `doctor`'s summary (PS §4.5).
    #[serde(default)]
    pub selftest: serde_json::Value,
    /// The machine.
    pub host_facts: HostFacts,
}

impl std::fmt::Debug for EnrollRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EnrollRequest")
            .field("instance_id", &self.instance_id)
            .field("machine_id", &self.machine_id)
            .field("token", &"<redacted>")
            .field("image_version", &self.image_version)
            .finish_non_exhaustive()
    }
}

/// Endpoints on the tailnet.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct TailnetEndpoints {
    /// The controller's link (`wss://…/v1/instance/link`).
    pub link_url: String,
    /// The controller's Runtime API base.
    pub api_url: String,
    /// Ever One's inference gateway.
    pub llm_url: String,
    /// Ever One's secrets edge.
    pub bao_url: String,
}

/// The data volume's encryption.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct VolumeEncryption {
    /// `luks` (VM guests: the root `unlock` step runs) or `csi` (`sandbox` pods: nothing to unlock).
    pub encryption: String,
    /// Where the guest sees the device.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device_hint: Option<String>,
}

/// The Ever Works Fleet node enrolment.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct FleetEnrollment {
    /// The enrolment code.
    pub code: String,
    /// The hub.
    pub hub: String,
}

/// The release the instance installs (IA §10.2).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct ReleasePin {
    /// `juno-caldris`.
    pub agent_slug: String,
    /// `1.4.0`.
    pub version: String,
    /// Where the bundle is.
    pub bundle_url: String,
    /// Its checksum.
    pub sha256: String,
    /// The registry's Ed25519 signature.
    pub signature: String,
}

/// A standing per-environment deploy consent (automated agents under `no_gate`, H1).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct DeployConsent {
    /// The environment.
    pub env: String,
    /// The consent artefact.
    pub consent_ref: String,
}

/// The `[gate]` table (IA §2.3, §7.4; names per reconciliation I2).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct GateSettings {
    /// `provider_decides` only; never `deploy.production`, `deploy.preview` or `pr.merge`.
    #[serde(default)]
    pub trusted_action_kinds: Vec<String>,
    /// The client enabled production deploys.
    #[serde(default)]
    pub production_deploy_approved: bool,
    /// The environments the client enabled.
    #[serde(default)]
    pub deploy_envs: Vec<String>,
    /// Standing consents (automated + `no_gate` only).
    #[serde(default)]
    pub deploy_consents: Vec<DeployConsent>,
    /// The waiver acceptance (audit tag).
    #[serde(default)]
    pub waiver_ref: String,
}

/// `200` for an enrollment, signed by the controller (`Ever-Signature`).
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct EnrollResponse {
    /// Ever One: the 7-day certificate, URI SAN `spiffe://one.ever.co/instance/<id>`.
    pub client_cert: String,
    /// Ever One: the chain.
    pub ca_chain: String,
    /// Ever One: `instance-<id>` (certificate login at the secrets edge).
    pub bao_role: String,
    /// Ever One: single-use, 15 min, tags `tag:agent-instance` + `tag:ai-p-<tenant>` (secret).
    pub tailscale_auth_key: String,
    /// Both: the endpoints.
    pub tailnet_endpoints: TailnetEndpoints,
    /// Ever One: the volume's encryption.
    pub volume: VolumeEncryption,
    /// Controller: the signed allowlist document (agent and client sets).
    pub egress_policy: serde_json::Value,
    /// Controller: the Fleet node.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fleet: Option<FleetEnrollment>,
    /// Controller: the release.
    pub release: ReleasePin,
    /// Controller: `production`, `trial` or `eval`.
    pub mode: String,
    /// Controller: Q-T1 flag.
    pub managed: bool,
    /// Controller: `buyer_approves`, `provider_decides` or `no_gate`.
    pub gate_mode: String,
    /// Controller: the `[gate]` table.
    pub gate: GateSettings,
    /// Controller: informational (Q8, 7–180).
    pub retention_days: u16,
    /// Controller: log and metric settings.
    #[serde(default)]
    pub telemetry: serde_json::Value,
    /// Controller: the runtime binary pin (IA §10.3).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_pin: Option<String>,
}

impl std::fmt::Debug for EnrollResponse {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EnrollResponse")
            .field("bao_role", &self.bao_role)
            .field("tailscale_auth_key", &"<redacted>")
            .field("mode", &self.mode)
            .field("gate_mode", &self.gate_mode)
            .finish_non_exhaustive()
    }
}

/// The reason codes of the one enrollment error (IA §3.3); the same set for `:rejoin`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum RefusalReason {
    /// Unknown, expired or consumed — one code, so a caller without a valid token learns nothing.
    TokenInvalid,
    /// Server id or, on Hetzner, source IPv4.
    BindingMismatch,
    /// The image version does not match.
    ImageMismatch,
    /// The instance is not enrollable.
    InstanceState,
    /// Ever One's `:issue-identity` failed; retry with a new token.
    IdentityUnavailable,
}

impl RefusalReason {
    /// Every reason.
    pub const ALL: [Self; 5] = [
        Self::TokenInvalid,
        Self::BindingMismatch,
        Self::ImageMismatch,
        Self::InstanceState,
        Self::IdentityUnavailable,
    ];
}

/// `401 {"error":"enrollment_refused","reason":<code>}` — the only error body of enrollment
/// (plus `429` with `Retry-After` for the rate limit).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct EnrollmentRefused {
    /// Always `enrollment_refused`.
    pub error: String,
    /// Why.
    pub reason: RefusalReason,
}

impl EnrollmentRefused {
    /// The refusal for `reason`.
    #[must_use]
    pub fn new(reason: RefusalReason) -> Self {
        Self {
            error: ENROLLMENT_REFUSED.to_owned(),
            reason,
        }
    }
}

/// The error string of every enrollment refusal.
pub const ENROLLMENT_REFUSED: &str = "enrollment_refused";

/// A one-time enrollment token's form (IA §3.1): `etie_` + 43 base64url characters.
#[must_use]
pub fn plausible_token(token: &str) -> bool {
    token.strip_prefix("etie_").is_some_and(|rest| {
        rest.len() == 43
            && rest
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    })
}

/// The default token lifetime and its bounds (IA §3.1): 15 min, floor 60 s, ceiling 3600 s.
pub const TOKEN_TTL_SECS: (u64, u64, u64) = (900, 60, 3600);

/// When a token expires, given when it was minted and the configured TTL (clamped to the bounds).
#[must_use]
pub fn token_expiry(minted_at: OffsetDateTime, ttl_secs: u64) -> OffsetDateTime {
    let (_, floor, ceiling) = TOKEN_TTL_SECS;
    let ttl = i64::try_from(ttl_secs.clamp(floor, ceiling)).unwrap_or(900);
    minted_at + time::Duration::seconds(ttl)
}

#[cfg(test)]
mod tests {
    use super::{EnrollmentRefused, RefusalReason, plausible_token, token_expiry};
    use serde_json::json;

    /// IA §3.3: one error shape, exactly five reason codes.
    #[test]
    fn enrollment_refusals_have_one_shape() {
        let refusal = serde_json::to_value(EnrollmentRefused::new(RefusalReason::TokenInvalid))
            .expect("json");
        assert_eq!(
            refusal,
            json!({ "error": "enrollment_refused", "reason": "token_invalid" })
        );
        let codes: Vec<String> = RefusalReason::ALL
            .iter()
            .map(|r| {
                serde_json::to_value(r)
                    .expect("json")
                    .as_str()
                    .expect("str")
                    .to_owned()
            })
            .collect();
        assert_eq!(
            codes,
            [
                "token_invalid",
                "binding_mismatch",
                "image_mismatch",
                "instance_state",
                "identity_unavailable"
            ]
        );
    }

    #[test]
    fn tokens_and_their_lifetime() {
        assert!(plausible_token(&format!("etie_{}", "a".repeat(43))));
        assert!(!plausible_token("eti_abc"));
        let now = time::OffsetDateTime::UNIX_EPOCH;
        assert_eq!((token_expiry(now, 5) - now).whole_seconds(), 60, "floor");
        assert_eq!(
            (token_expiry(now, 99_999) - now).whole_seconds(),
            3600,
            "ceiling"
        );
    }
}
