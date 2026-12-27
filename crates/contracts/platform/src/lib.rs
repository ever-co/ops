// SPDX-License-Identifier: Apache-2.0
//! The Ever One contract as Ever Ops drives it (tier T1).
//!
//! Ever Ops never calls Hetzner, Proxmox, Kubernetes or a model vendor itself (architecture §12 P10): it
//! asks Ever One's Provisioner API for machines. The bodies are Ever One's — the vendored
//! `ever-one-platform-api` crate at tag `platform-api-v1.0.0` (`vendor/ever-one/VENDORED.md`) — and
//! are re-exported here unchanged. This seam only names the calls Ever Ops makes, so the domain drives
//! them without knowing the transport: `ever-ops-plugin-platform-ever-one` speaks the contract over HTTP
//! (mTLS in production, Ever One's own `platform-fake` in tests), `ever-ops-plugin-platform-fake`
//! answers in memory (local stack, self-host smoke).
//!
//! Every mutating call carries the caller's idempotency key (`<ops_job id>.<step>`, api-spec §8A):
//! a retried job step never creates a second machine.

use async_trait::async_trait;

pub use ever_one_platform_api::provisioner::{
    EnrollmentToken, Event, EventPage, IdentityView, ImageChoice, Isolation, MachineAccepted,
    MachineRequest, MachineSpec, MachineState, MachineView, Mode, SizeClass, TailnetView,
    VolumeView,
};

/// Which of Ever One's event streams (both carry the same envelope, PS §2A.4 / IG §3.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EventStream {
    /// The Provisioner's `GET /v1/events` (`machine.*`, `export.*`, `wipe.completed`, `batch.*`, …).
    Provisioner,
    /// The Inference API's `GET /control/v1/events` (`budget.*`, `spend_cap.*`, `kill.*`, …).
    Inference,
}

impl EventStream {
    /// Both streams.
    pub const ALL: [Self; 2] = [Self::Provisioner, Self::Inference];

    /// The stream's name (`ever_one_event_cursors.stream`).
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Provisioner => "provisioner",
            Self::Inference => "inference",
        }
    }
}

/// What an Ever One call can answer besides success.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PlatformError {
    /// Ever One refused the request (`code` is the contract's problem code); retrying the same
    /// request will not help.
    #[error("Ever One refused ({status} {code}): {detail}")]
    Refused {
        /// HTTP status.
        status: u16,
        /// The contract's problem code (`invalid_request`, `quota_exceeded`, `policy_denied` …).
        code: String,
        /// Ever One's explanation.
        detail: String,
    },
    /// The tenant (the provider) is not registered at Ever One for this caller.
    #[error("tenant {0} is not registered at Ever One")]
    UnknownTenant(String),
    /// Ever One refused **the caller**, not the request: no or an expired caller certificate, a
    /// caller registration that does not cover the route (`401` / `403`), or an idempotency key
    /// replayed with another body. Nothing about the instance is wrong: the job waits for staff
    /// (`retry-step`) and the instance stays as it was.
    #[error("Ever One refused the caller ({code}): {detail}")]
    Misconfigured {
        /// The contract's problem code (`unauthorized`, `forbidden`, `idempotency_mismatch`, …).
        code: String,
        /// Ever One's explanation.
        detail: String,
    },
    /// No answer, or an answer that says "later" (5xx, 429, a timeout): the job retries.
    #[error("Ever One unavailable: {0}")]
    Unavailable(String),
}

impl PlatformError {
    /// Whether the same call may succeed later (the job retries with backoff instead of parking).
    #[must_use]
    pub const fn retryable(&self) -> bool {
        matches!(self, Self::Unavailable(_))
    }
}

/// Ever One's Provisioner API as Ever Ops uses it (provisioning-spec §2A.3).
#[async_trait]
pub trait Provisioner: Send + Sync {
    /// The transport's name for logs and `/v1/meta` (`platform-ever-one`, `platform-fake`).
    fn name(&self) -> &'static str;

    /// Registers the tenant with Ever One's platform-default quota when Ever One does not know it
    /// yet (`GET` then `PUT /v1/tenants/{id}/quota`); a known tenant is left as it is.
    async fn ensure_tenant(&self, tenant: &str, key: &str) -> Result<(), PlatformError>;

    /// `POST /v1/machines` — the same `key` always answers the same machine.
    async fn create_machine(
        &self,
        spec: &MachineSpec,
        key: &str,
    ) -> Result<MachineAccepted, PlatformError>;

    /// `GET /v1/machines/{id}`.
    async fn machine(&self, machine_id: &str) -> Result<MachineView, PlatformError>;

    /// Whether Ever One answers this caller at all (the worker's `/readyz`, observability-spec §1). The
    /// in-memory transports are always reachable.
    async fn reachable(&self) -> Result<(), PlatformError> {
        Ok(())
    }

    /// The events of `stream` after the cursor `after` (none: from the start), without waiting — the pull
    /// half of Ever One's event delivery (api-spec §8A: pushed to `POST /internal/platform-events`, recovered
    /// by cursor). A transport without events answers an empty page.
    async fn events(
        &self,
        stream: EventStream,
        after: Option<&str>,
    ) -> Result<EventPage, PlatformError> {
        let _ = (stream, after);
        Ok(EventPage::default())
    }
}
