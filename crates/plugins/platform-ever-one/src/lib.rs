// SPDX-License-Identifier: Apache-2.0
//! `platform-ever-one`: Ever One's Provisioner API over HTTP, through the vendored
//! `ever-one-platform-client` (tag `platform-api-v1.0.0`, `vendor/ever-one/VENDORED.md`).
//!
//! Ever Ops is caller **`ever-ops`** (registered with `required_labels: ["engagement"]`): mTLS with the
//! caller certificate `spiffe://one.ever.co/caller/ever-ops/<env>` in production; against Ever One's
//! own `platform-fake` (tests, local stack) the fake's caller header stands in for the certificate,
//! and that mode is refused on a hosted instance. Every mutating call carries the job step's
//! idempotency key. No cloud-backend or model-vendor key is ever held here (architecture §12 P10).
//!
//! Configuration (deployment-spec §2.3; all optional — without `EVER_OPS_EVER_ONE_URL` the worker leaves
//! instance jobs due): `EVER_OPS_EVER_ONE_URL`, `EVER_OPS_EVER_ONE_CLIENT_CERT` + `EVER_OPS_EVER_ONE_CLIENT_KEY`
//! (each the PEM itself or the path of a PEM file), `EVER_OPS_EVER_ONE_API_CA` (an extra trust root for Ever One's API certificate, only
//! when it is not publicly trusted — never the Instance CA, which `EVER_OPS_EVER_ONE_CA_BUNDLE` carries for the
//! instance listener), `EVER_OPS_EVER_ONE_FAKE_CALLER` (self-host / tests only). The former `EVER_OPS_PLATFORM_*`
//! names are read as fallbacks.

use async_trait::async_trait;
use ever_one_platform_api::Code;
use ever_one_platform_api::provisioner::TenantQuota;
use ever_one_platform_client::{ClientConfig, ClientError, PlatformClient};
use ever_ops_core::env::{ConfigError, Env, Source};
use ever_ops_core::roles::Mode;
use ever_ops_platform_api::{
    EventPage, EventStream, MachineAccepted, MachineSpec, MachineView, PlatformError, Provisioner,
};
use ever_ops_plugin_api::Plugin;

/// The caller name Ever Ops is registered under at Ever One.
pub const CALLER: &str = "ever-ops";

/// How to reach Ever One.
#[derive(Clone)]
pub struct PlatformConfig {
    base_url: String,
    identity: Option<(Vec<u8>, Vec<u8>)>,
    ca: Option<Vec<u8>>,
    fake_caller: Option<String>,
}

impl std::fmt::Debug for PlatformConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PlatformConfig")
            .field("base_url", &self.base_url)
            .field("identity", &self.identity.as_ref().map(|_| "<redacted>"))
            .field("fake_caller", &self.fake_caller)
            .finish_non_exhaustive()
    }
}

impl PlatformConfig {
    /// A config for Ever One's `platform-fake` (tests): no certificate, the fake's caller header.
    #[must_use]
    pub fn fake(base_url: impl Into<String>, caller: impl Into<String>) -> Self {
        Self {
            base_url: base_url.into(),
            identity: None,
            ca: None,
            fake_caller: Some(caller.into()),
        }
    }

    /// Reads the `EVER_OPS_EVER_ONE_*` variables; `None` when `EVER_OPS_EVER_ONE_URL` is not set.
    ///
    /// # Errors
    /// A certificate without its key (or the reverse), an unreadable PEM file, a hosted instance
    /// with the fake caller, or a hosted instance without a caller certificate.
    pub fn from_env<S: Source>(env: &Env<S>, mode: Mode) -> Result<Option<Self>, ConfigError> {
        let url_name = if env.optional("EVER_OPS_EVER_ONE_URL")?.is_some() {
            "EVER_OPS_EVER_ONE_URL"
        } else {
            "EVER_OPS_PLATFORM_URL"
        };
        let Some(base_url) = env.url(url_name)? else {
            return Ok(None);
        };
        let identity = match (
            env.pem(
                "EVER_OPS_EVER_ONE_CLIENT_CERT",
                &["EVER_OPS_PLATFORM_CERT_FILE"],
            )?,
            env.pem(
                "EVER_OPS_EVER_ONE_CLIENT_KEY",
                &["EVER_OPS_PLATFORM_KEY_FILE"],
            )?,
        ) {
            (Some(cert), Some(key)) => Some((cert, key)),
            (None, None) => None,
            _ => {
                return Err(ConfigError::Malformed {
                    name: "EVER_OPS_EVER_ONE_CLIENT_CERT".to_owned(),
                    reason: "the caller certificate and its key come together".to_owned(),
                });
            }
        };
        let fake_caller = env
            .renamed(
                "EVER_OPS_EVER_ONE_FAKE_CALLER",
                &["EVER_OPS_PLATFORM_FAKE_CALLER"],
            )?
            .map(|(v, _)| v);
        if mode == Mode::Hosted && fake_caller.is_some() {
            return Err(ConfigError::Malformed {
                name: "EVER_OPS_EVER_ONE_FAKE_CALLER".to_owned(),
                reason: "the platform-fake caller header is for tests and self-host only"
                    .to_owned(),
            });
        }
        if mode == Mode::Hosted && identity.is_none() {
            return Err(ConfigError::Malformed {
                name: "EVER_OPS_EVER_ONE_CLIENT_CERT".to_owned(),
                reason: "a hosted instance reaches Ever One with its caller certificate (mTLS)"
                    .to_owned(),
            });
        }
        Ok(Some(Self {
            base_url,
            identity,
            ca: env.pem("EVER_OPS_EVER_ONE_API_CA", &["EVER_OPS_PLATFORM_CA_FILE"])?,
            fake_caller,
        }))
    }
}

/// The Provisioner over the vendored client.
pub struct PlatformEverOne {
    client: PlatformClient,
}

impl std::fmt::Debug for PlatformEverOne {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PlatformEverOne").finish_non_exhaustive()
    }
}

impl PlatformEverOne {
    /// Builds the client.
    ///
    /// # Errors
    /// An unusable certificate, key or CA.
    pub fn new(cfg: &PlatformConfig) -> Result<Self, PlatformError> {
        let mut c = ClientConfig::new(cfg.base_url.clone()).subject("ever-ops worker");
        if let Some((cert, key)) = &cfg.identity {
            c = c.with_identity(cert, key);
        }
        if let Some(ca) = &cfg.ca {
            c = c.with_ca(ca);
        }
        if let Some(caller) = &cfg.fake_caller {
            c = c.fake_caller(caller.clone());
        }
        Ok(Self {
            client: PlatformClient::new(c).map_err(|e| map(&e))?,
        })
    }
}

/// The contract's answer as Ever Ops's error: retryable answers (5xx, 429 with a retry, transport)
/// become `Unavailable`; a refusal of the caller itself (`401`, `403`, an idempotency key replayed
/// with another body, a bad client configuration) is `Misconfigured`; an unknown tenant is told
/// apart; anything else refuses the request.
fn map(e: &ClientError) -> PlatformError {
    if e.retryable() {
        return PlatformError::Unavailable(e.to_string());
    }
    match e.problem() {
        Some(p)
            if matches!(
                p.code,
                Code::Unauthorized | Code::Forbidden | Code::IdempotencyMismatch
            ) =>
        {
            PlatformError::Misconfigured {
                code: p.code.as_str().to_owned(),
                detail: p.detail.clone(),
            }
        }
        Some(p) => PlatformError::Refused {
            status: p.status,
            code: p.code.as_str().to_owned(),
            detail: p.detail.clone(),
        },
        None => match e {
            ClientError::Transport(_) | ClientError::Unexpected { .. } => {
                PlatformError::Unavailable(e.to_string())
            }
            _ => PlatformError::Misconfigured {
                code: "configuration".to_owned(),
                detail: e.to_string(),
            },
        },
    }
}

impl Plugin for PlatformEverOne {
    fn id(&self) -> &'static str {
        "platform-ever-one"
    }
}

#[async_trait]
impl Provisioner for PlatformEverOne {
    fn name(&self) -> &'static str {
        "platform-ever-one"
    }

    async fn ensure_tenant(&self, tenant: &str, key: &str) -> Result<(), PlatformError> {
        match self.client.tenant_quota(tenant).await {
            Ok(_) => Ok(()),
            Err(e) if e.problem().is_some_and(|p| p.code == Code::NotFound) => self
                .client
                .put_tenant_quota(tenant, &TenantQuota::default(), Some(key))
                .await
                .map(|_| ())
                .map_err(|e| map(&e)),
            Err(e) => Err(map(&e)),
        }
    }

    async fn create_machine(
        &self,
        spec: &MachineSpec,
        key: &str,
    ) -> Result<MachineAccepted, PlatformError> {
        self.client
            .create_machine(spec, Some(key))
            .await
            .map_err(|e| match e.problem() {
                Some(p) if p.code == Code::NotFound => {
                    PlatformError::UnknownTenant(spec.tenant_id.clone())
                }
                _ => map(&e),
            })
    }

    async fn machine(&self, machine_id: &str) -> Result<MachineView, PlatformError> {
        self.client.machine(machine_id).await.map_err(|e| map(&e))
    }

    /// A Provisioner read as this caller (`GET /v1/tenants/{probe}/quota`): transport, TLS and the caller
    /// certificate all have to work; any answer from the Provisioner — a quota or a `404` problem for the
    /// probe tenant — proves it reachable.
    async fn reachable(&self) -> Result<(), PlatformError> {
        match self.client.tenant_quota("ever-ops-readiness-probe").await {
            Ok(_) => Ok(()),
            Err(e) if e.problem().is_some_and(|p| p.code == Code::NotFound) => Ok(()),
            Err(e) => Err(map(&e)),
        }
    }

    /// `GET /v1/events?after=` (Provisioner) or `GET /control/v1/events?after=` (Inference), without waiting.
    async fn events(
        &self,
        stream: EventStream,
        after: Option<&str>,
    ) -> Result<EventPage, PlatformError> {
        match stream {
            EventStream::Provisioner => self.client.events(after, 0).await,
            EventStream::Inference => self.client.inference_events(after, 0).await,
        }
        .map_err(|e| map(&e))
    }
}
