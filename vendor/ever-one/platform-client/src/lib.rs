//! `ever-one-platform-client` — the Rust client of the Ever platform API (spec 014 decision 18).
//!
//! One method per route of the Provisioner API v1 (provisioning spec §2A.3) and the Inference
//! control API v1 (inference-gateway spec §3.2), over the platform listener with **this consumer's
//! client certificate** (`ClientConfig::with_identity`) and Ever One's CA (`with_ca`). Every
//! mutating method takes an `Idempotency-Key` (`Some(key)`) or mints one (`None`); errors come back
//! as the contract's [`Problem`] in [`ClientError::Problem`]. Against `platform-fake`, use
//! `ClientConfig::fake_caller` instead of a certificate.
//!
//! Ever Ops's `platform-ever-one` plugin is the first consumer. Nothing is published before the owner's
//! launch decision (spec 001 D19): depend on a git tag of `ever-co/one`.
//!
//! ```no_run
//! # async fn demo() -> Result<(), ever_one_platform_client::ClientError> {
//! use ever_one_platform_client::{ClientConfig, PlatformClient};
//! use ever_one_platform_api::provisioner::TenantQuota;
//! let client = PlatformClient::new(
//!     ClientConfig::new("https://provisioner.example.ts.net:9443")
//!         .with_identity(b"<cert pem>", b"<key pem>")
//!         .with_ca(b"<Ever One caller-facing CA pem>"),
//! )?;
//! let quota = client.put_tenant_quota("tenant-1", &TenantQuota::default(), None).await?;
//! assert_eq!(quota.tenant_id, "tenant-1");
//! # Ok(()) }
//! ```

#![allow(
    clippy::result_large_err,
    clippy::missing_errors_doc,
    reason = "every method returns ClientError, documented once on the type"
)]
#![cfg_attr(
    test,
    allow(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        reason = "assertions in tests are the point; a failed expect IS the test failing"
    )
)]

use std::time::Duration;

use ever_one_platform_api::Problem;
use ever_one_platform_api::caller::{FAKE_CALLER_HEADER, IDEMPOTENCY_HEADER, SUBJECT_HEADER};
use ever_one_platform_api::inference::{
    ActivityBatch, BudgetOverride, CaptureCreated, CaptureRequest, InferenceClientPolicy,
    InferenceClientPolicyView, InferenceGroupPolicy, InferenceGroupPolicyView, InferenceHealth,
    InferenceTenantPolicy, InferenceTenantPolicyView, InstanceRegistration, KillCreated,
    KillRequest, RegistrationResult, UsageHourlyPage, UsageRow, UsageStatement,
};
use ever_one_platform_api::provisioner::{
    BatchAccepted, BatchRequest, BatchView, CapacityResponse, CertBundle, CostReportRow,
    CostStatement, DestroyRequest, EgressUpdate, EventPage, ExportComplete, ExportCreated,
    ExportRequest, ExportView, HandoverRequest, HandoverView, HibernateRequest, IdentityMaterial,
    ImageView, IssueIdentityRequest, JobAccepted, JobView, LegalHoldRequest, LegalHoldView,
    MachineAccepted, MachinePage, MachineSpec, MachineView, ReasonRequest, RejoinRequest,
    RenewIdentityRequest, ResizeRequest, ResumeRequest, RotateIdentityResponse, RuntimeRelease,
    SnapshotRequest, StopRequest, TargetPolicy, TargetPolicyView, TargetSpec, TargetView,
    TenantQuota, TenantQuotaView, UpgradeImageRequest, VerifyReport, WipeRequest,
};
use reqwest::Method;
use serde::Serialize;
use serde::de::DeserializeOwned;

/// What can go wrong.
#[derive(Debug, thiserror::Error)]
pub enum ClientError {
    /// The API answered with a problem (`application/problem+json`).
    #[error("{0}")]
    Problem(Problem),
    /// The request did not complete (connection, TLS, timeout).
    #[error("transport: {0}")]
    Transport(#[from] reqwest::Error),
    /// The API answered something that is not the contract's shape.
    #[error("unexpected answer {status}: {body}")]
    Unexpected {
        /// The status.
        status: u16,
        /// The body, as text.
        body: String,
    },
    /// The client configuration is unusable (a bad certificate or key).
    #[error("configuration: {0}")]
    Config(String),
}

impl ClientError {
    /// The problem, if the API answered with one.
    #[must_use]
    pub const fn problem(&self) -> Option<&Problem> {
        match self {
            Self::Problem(p) => Some(p),
            _ => None,
        }
    }

    /// Whether the same request may be retried.
    #[must_use]
    pub fn retryable(&self) -> bool {
        match self {
            Self::Problem(p) => p.retryable,
            Self::Transport(e) => e.is_timeout() || e.is_connect(),
            _ => false,
        }
    }
}

/// How a client reaches the platform API.
#[derive(Clone)]
pub struct ClientConfig {
    base_url: String,
    identity: Option<Vec<u8>>,
    ca: Option<Vec<u8>>,
    fake_caller: Option<String>,
    subject: Option<String>,
    timeout: Duration,
}

impl std::fmt::Debug for ClientConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ClientConfig")
            .field("base_url", &self.base_url)
            .field("identity", &self.identity.as_ref().map(|_| "<redacted>"))
            .field("fake_caller", &self.fake_caller)
            .finish_non_exhaustive()
    }
}

impl ClientConfig {
    /// A client for the platform listener at `base_url` (`https://host:9443`).
    pub fn new(base_url: impl Into<String>) -> Self {
        Self {
            base_url: base_url.into().trim_end_matches('/').to_owned(),
            identity: None,
            ca: None,
            fake_caller: None,
            subject: None,
            timeout: Duration::from_secs(40),
        }
    }

    /// This consumer's client certificate (PEM chain) and private key (PEM).
    #[must_use]
    pub fn with_identity(mut self, cert_pem: &[u8], key_pem: &[u8]) -> Self {
        let mut identity = cert_pem.to_vec();
        identity.push(b'\n');
        identity.extend_from_slice(key_pem);
        self.identity = Some(identity);
        self
    }

    /// The CA that issued the platform listener's server certificate (instead of public roots).
    #[must_use]
    pub fn with_ca(mut self, ca_pem: &[u8]) -> Self {
        self.ca = Some(ca_pem.to_vec());
        self
    }

    /// `platform-fake` only: the caller this client acts as (no certificate).
    #[must_use]
    pub fn fake_caller(mut self, caller: impl Into<String>) -> Self {
        self.fake_caller = Some(caller.into());
        self
    }

    /// The human subject sent as `X-Caller-Subject` on every request (for the audit trail).
    #[must_use]
    pub fn subject(mut self, subject: impl Into<String>) -> Self {
        self.subject = Some(subject.into());
        self
    }

    /// The request timeout (default 40 s, above the events long-poll's 30 s).
    #[must_use]
    pub const fn timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }
}

/// Query of `GET /v1/capacity`.
#[derive(Debug, Clone, Default, Serialize)]
pub struct CapacityQuery {
    /// The tenant.
    pub tenant_id: String,
    /// The client.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub client_id: Option<String>,
    /// `production`, `trial` or `eval`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    /// The residency code.
    pub residency: String,
    /// A size class.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size_class: Option<String>,
    /// A backend.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub backend: Option<String>,
    /// A target.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target_id: Option<String>,
    /// `sandbox` or `vm`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub isolation: Option<String>,
}

/// Query of `GET /v1/machines`.
#[derive(Debug, Clone, Default, Serialize)]
pub struct MachineQuery {
    /// By instance.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub instance_id: Option<String>,
    /// By tenant.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tenant_id: Option<String>,
    /// By client.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub client_id: Option<String>,
    /// By group.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub group_id: Option<String>,
    /// `<key>:<value>`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// By state.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub state: Option<String>,
    /// The page cursor.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cursor: Option<String>,
}

/// Query of `GET /control/v1/usage`.
#[derive(Debug, Clone, Default, Serialize)]
pub struct UsageQuery {
    /// Mandatory unless `instance_id`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tenant_id: Option<String>,
    /// By client.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub client_id: Option<String>,
    /// By group.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub group_id: Option<String>,
    /// By instance.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub instance_id: Option<String>,
    /// `model`, `class`, `runtime`, `hour`, `instance`, `group`, `client`, `label:<key>`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub group_by: Option<String>,
}

/// A raw answer: status and JSON body (for edge cases the typed methods do not reach).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawResponse {
    /// The status.
    pub status: u16,
    /// The `Content-Type`.
    pub content_type: Option<String>,
    /// The body (`null` when empty).
    pub body: serde_json::Value,
}

/// A path segment, percent-encoded outside the unreserved set.
fn seg(value: &str) -> String {
    value
        .bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
                char::from(b).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect()
}

/// A fresh idempotency key (`cli-<ULID>`).
#[must_use]
pub fn new_key() -> String {
    format!("cli-{}", ulid::Ulid::new())
}

/// The platform API client.
#[derive(Debug, Clone)]
pub struct PlatformClient {
    http: reqwest::Client,
    base: String,
    fake_caller: Option<String>,
    subject: Option<String>,
}

impl PlatformClient {
    /// Builds a client.
    ///
    /// # Errors
    /// [`ClientError::Config`] for an unusable certificate, key or CA.
    pub fn new(config: ClientConfig) -> Result<Self, ClientError> {
        let mut builder = reqwest::Client::builder()
            .use_rustls_tls()
            .timeout(config.timeout)
            .user_agent(concat!(
                "ever-one-platform-client/",
                env!("CARGO_PKG_VERSION")
            ));
        if let Some(ca) = &config.ca {
            let certificate = reqwest::Certificate::from_pem(ca)
                .map_err(|e| ClientError::Config(format!("CA: {e}")))?;
            builder = builder
                .tls_built_in_root_certs(false)
                .add_root_certificate(certificate);
        }
        if let Some(identity) = &config.identity {
            let identity = reqwest::Identity::from_pem(identity)
                .map_err(|e| ClientError::Config(format!("client certificate: {e}")))?;
            builder = builder.identity(identity);
        }
        Ok(Self {
            http: builder
                .build()
                .map_err(|e| ClientError::Config(e.to_string()))?,
            base: config.base_url,
            fake_caller: config.fake_caller,
            subject: config.subject,
        })
    }

    fn request(&self, method: Method, path: &str) -> reqwest::RequestBuilder {
        let mut request = self.http.request(method, format!("{}{path}", self.base));
        if let Some(caller) = &self.fake_caller {
            request = request.header(FAKE_CALLER_HEADER, caller);
        }
        if let Some(subject) = &self.subject {
            request = request.header(SUBJECT_HEADER, subject);
        }
        request
    }

    /// Any request, answered raw: for conformance edge cases (a missing key, a malformed body).
    pub async fn raw(
        &self,
        method: &str,
        path: &str,
        body: Option<&serde_json::Value>,
        idempotency_key: Option<&str>,
    ) -> Result<RawResponse, ClientError> {
        let method = Method::from_bytes(method.as_bytes())
            .map_err(|e| ClientError::Config(e.to_string()))?;
        let mut request = self.request(method, path);
        if let Some(key) = idempotency_key {
            request = request.header(IDEMPOTENCY_HEADER, key);
        }
        if let Some(body) = body {
            request = request.json(body);
        }
        let response = request.send().await?;
        let status = response.status().as_u16();
        let content_type = response
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned);
        let bytes = response.bytes().await?;
        let body = if bytes.is_empty() {
            serde_json::Value::Null
        } else {
            serde_json::from_slice(&bytes).unwrap_or_else(|_| {
                serde_json::Value::String(String::from_utf8_lossy(&bytes).into_owned())
            })
        };
        Ok(RawResponse {
            status,
            content_type,
            body,
        })
    }

    async fn call<T: DeserializeOwned, B: Serialize + ?Sized>(
        &self,
        method: Method,
        path: &str,
        query: Option<&(dyn erased::Query + Sync)>,
        body: Option<&B>,
        idempotency_key: Option<&str>,
    ) -> Result<T, ClientError> {
        let mutating = method != Method::GET;
        let mut request = self.request(method, path);
        if let Some(query) = query {
            request = query.apply(request);
        }
        if mutating {
            let key = idempotency_key.map_or_else(new_key, str::to_owned);
            request = request.header(IDEMPOTENCY_HEADER, key);
        }
        if let Some(body) = body {
            request = request.json(body);
        }
        let response = request.send().await?;
        let status = response.status();
        let bytes = response.bytes().await?;
        if status.is_success() {
            let bytes = if bytes.is_empty() {
                b"null".as_slice()
            } else {
                &bytes
            };
            return serde_json::from_slice(bytes).map_err(|_| ClientError::Unexpected {
                status: status.as_u16(),
                body: String::from_utf8_lossy(bytes).into_owned(),
            });
        }
        match serde_json::from_slice::<Problem>(&bytes) {
            Ok(problem) => Err(ClientError::Problem(problem)),
            Err(_) => Err(ClientError::Unexpected {
                status: status.as_u16(),
                body: String::from_utf8_lossy(&bytes).into_owned(),
            }),
        }
    }

    async fn get<T: DeserializeOwned>(&self, path: &str) -> Result<T, ClientError> {
        self.call::<T, ()>(Method::GET, path, None, None, None)
            .await
    }

    async fn get_q<T: DeserializeOwned>(
        &self,
        path: &str,
        query: &(dyn erased::Query + Sync),
    ) -> Result<T, ClientError> {
        self.call::<T, ()>(Method::GET, path, Some(query), None, None)
            .await
    }

    async fn send<T: DeserializeOwned, B: Serialize + ?Sized>(
        &self,
        method: Method,
        path: &str,
        body: &B,
        key: Option<&str>,
    ) -> Result<T, ClientError> {
        self.call(method, path, None, Some(body), key).await
    }

    // ── Provisioner API v1: tenants, quotas, policy, targets ──────────────────────────────

    /// `PUT /v1/tenants/{tenant_id}/quota` (creates the tenant).
    pub async fn put_tenant_quota(
        &self,
        tenant: &str,
        quota: &TenantQuota,
        key: Option<&str>,
    ) -> Result<TenantQuotaView, ClientError> {
        self.send(
            Method::PUT,
            &format!("/v1/tenants/{}/quota", seg(tenant)),
            quota,
            key,
        )
        .await
    }

    /// `GET /v1/tenants/{tenant_id}/quota`.
    pub async fn tenant_quota(&self, tenant: &str) -> Result<TenantQuotaView, ClientError> {
        self.get(&format!("/v1/tenants/{}/quota", seg(tenant)))
            .await
    }

    /// `PUT /v1/tenants/{tenant_id}/target-policy` (creates the tenant).
    pub async fn put_target_policy(
        &self,
        tenant: &str,
        policy: &TargetPolicy,
        key: Option<&str>,
    ) -> Result<TargetPolicyView, ClientError> {
        self.send(
            Method::PUT,
            &format!("/v1/tenants/{}/target-policy", seg(tenant)),
            policy,
            key,
        )
        .await
    }

    /// `GET /v1/tenants/{tenant_id}/target-policy`.
    pub async fn target_policy(&self, tenant: &str) -> Result<TargetPolicyView, ClientError> {
        self.get(&format!("/v1/tenants/{}/target-policy", seg(tenant)))
            .await
    }

    /// `PUT /v1/tenants/{tenant_id}/clients/{client_id}/target-policy`.
    pub async fn put_client_target_policy(
        &self,
        tenant: &str,
        client: &str,
        policy: &TargetPolicy,
        key: Option<&str>,
    ) -> Result<TargetPolicyView, ClientError> {
        self.send(
            Method::PUT,
            &format!(
                "/v1/tenants/{}/clients/{}/target-policy",
                seg(tenant),
                seg(client)
            ),
            policy,
            key,
        )
        .await
    }

    /// `GET /v1/tenants/{tenant_id}/clients/{client_id}/target-policy`.
    pub async fn client_target_policy(
        &self,
        tenant: &str,
        client: &str,
    ) -> Result<TargetPolicyView, ClientError> {
        self.get(&format!(
            "/v1/tenants/{}/clients/{}/target-policy",
            seg(tenant),
            seg(client)
        ))
        .await
    }

    /// `GET /v1/tenants/{tenant_id}/targets`.
    pub async fn targets(&self, tenant: &str) -> Result<Vec<TargetView>, ClientError> {
        self.get(&format!("/v1/tenants/{}/targets", seg(tenant)))
            .await
    }

    /// `PUT /v1/tenants/{tenant_id}/targets/{target_id}` (a tenant-owned target).
    pub async fn put_target(
        &self,
        tenant: &str,
        target: &str,
        spec: &TargetSpec,
        key: Option<&str>,
    ) -> Result<TargetView, ClientError> {
        self.send(
            Method::PUT,
            &format!("/v1/tenants/{}/targets/{}", seg(tenant), seg(target)),
            spec,
            key,
        )
        .await
    }

    /// `POST /v1/tenants/{tenant_id}/targets/{target_id}:verify`.
    pub async fn verify_target(
        &self,
        tenant: &str,
        target: &str,
        key: Option<&str>,
    ) -> Result<VerifyReport, ClientError> {
        self.send(
            Method::POST,
            &format!("/v1/tenants/{}/targets/{}:verify", seg(tenant), seg(target)),
            &serde_json::json!({}),
            key,
        )
        .await
    }

    /// `POST /v1/tenants/{tenant_id}/targets/{target_id}:drain` or `:disable`.
    pub async fn target_state(
        &self,
        tenant: &str,
        target: &str,
        verb: TargetVerb,
        key: Option<&str>,
    ) -> Result<TargetView, ClientError> {
        self.send(
            Method::POST,
            &format!(
                "/v1/tenants/{}/targets/{}:{}",
                seg(tenant),
                seg(target),
                verb.as_str()
            ),
            &serde_json::json!({}),
            key,
        )
        .await
    }

    /// `GET /v1/capacity`.
    pub async fn capacity(&self, query: &CapacityQuery) -> Result<CapacityResponse, ClientError> {
        self.get_q("/v1/capacity", query).await
    }

    // ── machines ──────────────────────────────────────────────────────────────────────────

    /// `POST /v1/machines`.
    pub async fn create_machine(
        &self,
        spec: &MachineSpec,
        key: Option<&str>,
    ) -> Result<MachineAccepted, ClientError> {
        self.send(Method::POST, "/v1/machines", spec, key).await
    }

    /// `GET /v1/machines/{machine_id}`.
    pub async fn machine(&self, machine: &str) -> Result<MachineView, ClientError> {
        self.get(&format!("/v1/machines/{}", seg(machine))).await
    }

    /// `GET /v1/machines`.
    pub async fn machines(&self, query: &MachineQuery) -> Result<MachinePage, ClientError> {
        self.get_q("/v1/machines", query).await
    }

    async fn verb<B: Serialize + ?Sized>(
        &self,
        machine: &str,
        verb: &str,
        body: &B,
        key: Option<&str>,
    ) -> Result<JobAccepted, ClientError> {
        self.send(
            Method::POST,
            &format!("/v1/machines/{}:{verb}", seg(machine)),
            body,
            key,
        )
        .await
    }

    /// `:start`.
    pub async fn start_machine(
        &self,
        machine: &str,
        key: Option<&str>,
    ) -> Result<JobAccepted, ClientError> {
        self.verb(machine, "start", &serde_json::json!({}), key)
            .await
    }

    /// `:stop`.
    pub async fn stop_machine(
        &self,
        machine: &str,
        request: &StopRequest,
        key: Option<&str>,
    ) -> Result<JobAccepted, ClientError> {
        self.verb(machine, "stop", request, key).await
    }

    /// `:hibernate`.
    pub async fn hibernate_machine(
        &self,
        machine: &str,
        request: &HibernateRequest,
        key: Option<&str>,
    ) -> Result<JobAccepted, ClientError> {
        self.verb(machine, "hibernate", request, key).await
    }

    /// `:resume`.
    pub async fn resume_machine(
        &self,
        machine: &str,
        request: &ResumeRequest,
        key: Option<&str>,
    ) -> Result<JobAccepted, ClientError> {
        self.verb(machine, "resume", request, key).await
    }

    /// `:snapshot`.
    pub async fn snapshot_machine(
        &self,
        machine: &str,
        request: &SnapshotRequest,
        key: Option<&str>,
    ) -> Result<JobAccepted, ClientError> {
        self.verb(machine, "snapshot", request, key).await
    }

    /// `:upgrade-image`.
    pub async fn upgrade_image(
        &self,
        machine: &str,
        request: &UpgradeImageRequest,
        key: Option<&str>,
    ) -> Result<JobAccepted, ClientError> {
        self.verb(machine, "upgrade-image", request, key).await
    }

    /// `:cutover`.
    pub async fn cutover(
        &self,
        machine: &str,
        key: Option<&str>,
    ) -> Result<JobAccepted, ClientError> {
        self.verb(machine, "cutover", &serde_json::json!({}), key)
            .await
    }

    /// `:resize`.
    pub async fn resize_machine(
        &self,
        machine: &str,
        request: &ResizeRequest,
        key: Option<&str>,
    ) -> Result<JobAccepted, ClientError> {
        self.verb(machine, "resize", request, key).await
    }

    /// `:quarantine`.
    pub async fn quarantine_machine(
        &self,
        machine: &str,
        request: &ReasonRequest,
        key: Option<&str>,
    ) -> Result<JobAccepted, ClientError> {
        self.verb(machine, "quarantine", request, key).await
    }

    /// `:revoke`.
    pub async fn revoke_machine(
        &self,
        machine: &str,
        request: &ReasonRequest,
        key: Option<&str>,
    ) -> Result<JobAccepted, ClientError> {
        self.verb(machine, "revoke", request, key).await
    }

    /// `:rejoin`.
    pub async fn rejoin_machine(
        &self,
        machine: &str,
        request: &RejoinRequest,
        key: Option<&str>,
    ) -> Result<JobAccepted, ClientError> {
        self.verb(machine, "rejoin", request, key).await
    }

    /// `:destroy`.
    pub async fn destroy_machine(
        &self,
        machine: &str,
        request: &DestroyRequest,
        key: Option<&str>,
    ) -> Result<JobAccepted, ClientError> {
        self.verb(machine, "destroy", request, key).await
    }

    /// `PUT /v1/machines/{id}/egress`.
    pub async fn put_egress(
        &self,
        machine: &str,
        update: &EgressUpdate,
        key: Option<&str>,
    ) -> Result<JobAccepted, ClientError> {
        self.send(
            Method::PUT,
            &format!("/v1/machines/{}/egress", seg(machine)),
            update,
            key,
        )
        .await
    }

    /// `:issue-identity` (the caller's enroll handler, after it consumed the token).
    pub async fn issue_identity(
        &self,
        machine: &str,
        request: &IssueIdentityRequest,
        key: Option<&str>,
    ) -> Result<IdentityMaterial, ClientError> {
        self.send(
            Method::POST,
            &format!("/v1/machines/{}:issue-identity", seg(machine)),
            request,
            key,
        )
        .await
    }

    /// `:renew-identity`.
    pub async fn renew_identity(
        &self,
        machine: &str,
        request: &RenewIdentityRequest,
        key: Option<&str>,
    ) -> Result<CertBundle, ClientError> {
        self.send(
            Method::POST,
            &format!("/v1/machines/{}:renew-identity", seg(machine)),
            request,
            key,
        )
        .await
    }

    /// `:rotate-identity`.
    pub async fn rotate_identity(
        &self,
        machine: &str,
        request: &ReasonRequest,
        key: Option<&str>,
    ) -> Result<RotateIdentityResponse, ClientError> {
        self.send(
            Method::POST,
            &format!("/v1/machines/{}:rotate-identity", seg(machine)),
            request,
            key,
        )
        .await
    }

    // ── exports ───────────────────────────────────────────────────────────────────────────

    /// `POST /v1/machines/{id}/exports`.
    pub async fn create_export(
        &self,
        machine: &str,
        request: &ExportRequest,
        key: Option<&str>,
    ) -> Result<ExportCreated, ClientError> {
        self.send(
            Method::POST,
            &format!("/v1/machines/{}/exports", seg(machine)),
            request,
            key,
        )
        .await
    }

    /// `POST /v1/exports/{export_id}:complete`.
    pub async fn complete_export(
        &self,
        export: &str,
        request: &ExportComplete,
        key: Option<&str>,
    ) -> Result<ExportView, ClientError> {
        self.send(
            Method::POST,
            &format!("/v1/exports/{}:complete", seg(export)),
            request,
            key,
        )
        .await
    }

    /// `GET /v1/exports/{export_id}`.
    pub async fn export(&self, export: &str) -> Result<ExportView, ClientError> {
        self.get(&format!("/v1/exports/{}", seg(export))).await
    }

    /// `POST /v1/exports/{export_id}:handover`.
    pub async fn handover_export(
        &self,
        export: &str,
        request: &HandoverRequest,
        key: Option<&str>,
    ) -> Result<HandoverView, ClientError> {
        self.send(
            Method::POST,
            &format!("/v1/exports/{}:handover", seg(export)),
            request,
            key,
        )
        .await
    }

    /// `GET /v1/instances/{instance_id}/exports`.
    pub async fn instance_exports(&self, instance: &str) -> Result<Vec<ExportView>, ClientError> {
        self.get(&format!("/v1/instances/{}/exports", seg(instance)))
            .await
    }

    /// `PUT /v1/instances/{instance_id}/legal-hold`.
    pub async fn legal_hold(
        &self,
        instance: &str,
        request: &LegalHoldRequest,
        key: Option<&str>,
    ) -> Result<LegalHoldView, ClientError> {
        self.send(
            Method::PUT,
            &format!("/v1/instances/{}/legal-hold", seg(instance)),
            request,
            key,
        )
        .await
    }

    /// `POST /v1/instances/{instance_id}:wipe`.
    pub async fn wipe_instance(
        &self,
        instance: &str,
        request: &WipeRequest,
        key: Option<&str>,
    ) -> Result<JobAccepted, ClientError> {
        self.send(
            Method::POST,
            &format!("/v1/instances/{}:wipe", seg(instance)),
            request,
            key,
        )
        .await
    }

    // ── batches, events, catalogue, costs ─────────────────────────────────────────────────

    /// `POST /v1/batches`.
    pub async fn create_batch(
        &self,
        request: &BatchRequest,
        key: Option<&str>,
    ) -> Result<BatchAccepted, ClientError> {
        self.send(Method::POST, "/v1/batches", request, key).await
    }

    /// `GET /v1/batches/{batch_id}`.
    pub async fn batch(&self, batch: &str) -> Result<BatchView, ClientError> {
        self.get(&format!("/v1/batches/{}", seg(batch))).await
    }

    /// `GET /v1/events` (long-poll up to `wait` seconds, at most 30).
    pub async fn events(&self, after: Option<&str>, wait: u32) -> Result<EventPage, ClientError> {
        let query = Pairs(vec![
            ("after", after.map(str::to_owned)),
            ("wait", Some(wait.min(30).to_string())),
        ]);
        self.get_q("/v1/events", &query).await
    }

    /// `GET /v1/jobs/{pjob_id}`.
    pub async fn job(&self, job: &str) -> Result<JobView, ClientError> {
        self.get(&format!("/v1/jobs/{}", seg(job))).await
    }

    /// `GET /v1/images`.
    pub async fn images(&self) -> Result<Vec<ImageView>, ClientError> {
        self.get("/v1/images").await
    }

    /// `GET /v1/runtime-releases`.
    pub async fn runtime_releases(&self) -> Result<Vec<RuntimeRelease>, ClientError> {
        self.get("/v1/runtime-releases").await
    }

    /// `GET /v1/cost-report`.
    pub async fn cost_report(
        &self,
        tenant: Option<&str>,
        from: &str,
        to: &str,
    ) -> Result<Vec<CostReportRow>, ClientError> {
        let query = Pairs(vec![
            ("tenant_id", tenant.map(str::to_owned)),
            ("from", Some(from.to_owned())),
            ("to", Some(to.to_owned())),
        ]);
        self.get_q("/v1/cost-report", &query).await
    }

    /// `GET /v1/tenants/{tenant_id}/cost-statements?period=YYYY-MM`.
    pub async fn cost_statement(
        &self,
        tenant: &str,
        period: &str,
    ) -> Result<CostStatement, ClientError> {
        let query = Pairs(vec![("period", Some(period.to_owned()))]);
        self.get_q(
            &format!("/v1/tenants/{}/cost-statements", seg(tenant)),
            &query,
        )
        .await
    }

    /// `GET /v1/openapi.json`.
    pub async fn provisioner_openapi(&self) -> Result<serde_json::Value, ClientError> {
        self.get("/v1/openapi.json").await
    }

    // ── Inference control API v1 ──────────────────────────────────────────────────────────

    /// `PUT /control/v1/tenants/{tenant_id}/policy` (creates the inference tenant).
    pub async fn put_inference_tenant_policy(
        &self,
        tenant: &str,
        policy: &InferenceTenantPolicy,
        key: Option<&str>,
    ) -> Result<InferenceTenantPolicyView, ClientError> {
        self.send(
            Method::PUT,
            &format!("/control/v1/tenants/{}/policy", seg(tenant)),
            policy,
            key,
        )
        .await
    }

    /// `GET /control/v1/tenants/{tenant_id}/policy`.
    pub async fn inference_tenant_policy(
        &self,
        tenant: &str,
    ) -> Result<InferenceTenantPolicyView, ClientError> {
        self.get(&format!("/control/v1/tenants/{}/policy", seg(tenant)))
            .await
    }

    /// `PUT /control/v1/tenants/{tenant_id}/clients/{client_id}/policy`.
    pub async fn put_inference_client_policy(
        &self,
        tenant: &str,
        client: &str,
        policy: &InferenceClientPolicy,
        key: Option<&str>,
    ) -> Result<InferenceClientPolicyView, ClientError> {
        self.send(
            Method::PUT,
            &format!(
                "/control/v1/tenants/{}/clients/{}/policy",
                seg(tenant),
                seg(client)
            ),
            policy,
            key,
        )
        .await
    }

    /// `GET /control/v1/tenants/{tenant_id}/clients/{client_id}/policy`.
    pub async fn inference_client_policy(
        &self,
        tenant: &str,
        client: &str,
    ) -> Result<InferenceClientPolicyView, ClientError> {
        self.get(&format!(
            "/control/v1/tenants/{}/clients/{}/policy",
            seg(tenant),
            seg(client)
        ))
        .await
    }

    /// `PUT /control/v1/tenants/{tenant_id}/groups/{group_id}/policy`.
    pub async fn put_inference_group_policy(
        &self,
        tenant: &str,
        group: &str,
        policy: &InferenceGroupPolicy,
        key: Option<&str>,
    ) -> Result<InferenceGroupPolicyView, ClientError> {
        self.send(
            Method::PUT,
            &format!(
                "/control/v1/tenants/{}/groups/{}/policy",
                seg(tenant),
                seg(group)
            ),
            policy,
            key,
        )
        .await
    }

    /// `GET /control/v1/tenants/{tenant_id}/groups/{group_id}/policy`.
    pub async fn inference_group_policy(
        &self,
        tenant: &str,
        group: &str,
    ) -> Result<InferenceGroupPolicyView, ClientError> {
        self.get(&format!(
            "/control/v1/tenants/{}/groups/{}/policy",
            seg(tenant),
            seg(group)
        ))
        .await
    }

    /// `PUT /control/v1/instances/{instance_id}`.
    pub async fn register_instance(
        &self,
        instance: &str,
        registration: &InstanceRegistration,
        key: Option<&str>,
    ) -> Result<RegistrationResult, ClientError> {
        self.send(
            Method::PUT,
            &format!("/control/v1/instances/{}", seg(instance)),
            registration,
            key,
        )
        .await
    }

    /// `DELETE /control/v1/instances/{instance_id}`.
    pub async fn deregister_instance(
        &self,
        instance: &str,
        key: Option<&str>,
    ) -> Result<(), ClientError> {
        self.call::<serde_json::Value, ()>(
            Method::DELETE,
            &format!("/control/v1/instances/{}", seg(instance)),
            None,
            None,
            key,
        )
        .await
        .map(|_| ())
    }

    /// `POST /control/v1/activity`.
    pub async fn post_activity(
        &self,
        batch: &ActivityBatch,
        key: Option<&str>,
    ) -> Result<(), ClientError> {
        self.send::<serde_json::Value, _>(Method::POST, "/control/v1/activity", batch, key)
            .await
            .map(|_| ())
    }

    /// `POST /control/v1/instances/{instance_id}/budget-override`.
    pub async fn budget_override(
        &self,
        instance: &str,
        request: &BudgetOverride,
        key: Option<&str>,
    ) -> Result<BudgetOverride, ClientError> {
        self.send(
            Method::POST,
            &format!("/control/v1/instances/{}/budget-override", seg(instance)),
            request,
            key,
        )
        .await
    }

    /// `GET /control/v1/usage`.
    pub async fn usage(&self, query: &UsageQuery) -> Result<Vec<UsageRow>, ClientError> {
        self.get_q("/control/v1/usage", query).await
    }

    /// `GET /control/v1/usage/hourly`.
    pub async fn usage_hourly(
        &self,
        tenant: &str,
        after: Option<&str>,
    ) -> Result<UsageHourlyPage, ClientError> {
        let query = Pairs(vec![
            ("tenant_id", Some(tenant.to_owned())),
            ("after", after.map(str::to_owned)),
        ]);
        self.get_q("/control/v1/usage/hourly", &query).await
    }

    /// `GET /control/v1/tenants/{tenant_id}/statements?period=YYYY-MM`.
    pub async fn usage_statement(
        &self,
        tenant: &str,
        period: &str,
    ) -> Result<UsageStatement, ClientError> {
        let query = Pairs(vec![("period", Some(period.to_owned()))]);
        self.get_q(
            &format!("/control/v1/tenants/{}/statements", seg(tenant)),
            &query,
        )
        .await
    }

    /// `POST /control/v1/kill`.
    pub async fn kill(
        &self,
        request: &KillRequest,
        key: Option<&str>,
    ) -> Result<KillCreated, ClientError> {
        self.send(Method::POST, "/control/v1/kill", request, key)
            .await
    }

    /// `DELETE /control/v1/kill/{kill_id}`.
    pub async fn lift_kill(&self, kill: &str, key: Option<&str>) -> Result<(), ClientError> {
        self.call::<serde_json::Value, ()>(
            Method::DELETE,
            &format!("/control/v1/kill/{}", seg(kill)),
            None,
            None,
            key,
        )
        .await
        .map(|_| ())
    }

    /// `POST /control/v1/instances/{instance_id}/capture`.
    pub async fn capture(
        &self,
        instance: &str,
        request: &CaptureRequest,
        key: Option<&str>,
    ) -> Result<CaptureCreated, ClientError> {
        self.send(
            Method::POST,
            &format!("/control/v1/instances/{}/capture", seg(instance)),
            request,
            key,
        )
        .await
    }

    /// `GET /control/v1/health`.
    pub async fn inference_health(&self) -> Result<InferenceHealth, ClientError> {
        self.get("/control/v1/health").await
    }

    /// `GET /control/v1/events`.
    pub async fn inference_events(
        &self,
        after: Option<&str>,
        wait: u32,
    ) -> Result<EventPage, ClientError> {
        let query = Pairs(vec![
            ("after", after.map(str::to_owned)),
            ("wait", Some(wait.min(30).to_string())),
        ]);
        self.get_q("/control/v1/events", &query).await
    }
}

/// `:drain` or `:disable`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TargetVerb {
    /// No new machines.
    Drain,
    /// Off (refused while machines exist).
    Disable,
}

impl TargetVerb {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Drain => "drain",
            Self::Disable => "disable",
        }
    }
}

/// Query pairs; `None` values are left out.
struct Pairs(Vec<(&'static str, Option<String>)>);

mod erased {
    //! Lets the request helper take any serialisable query without a generic parameter.

    /// A query string.
    pub(crate) trait Query {
        /// Adds the query to a request.
        fn apply(&self, request: reqwest::RequestBuilder) -> reqwest::RequestBuilder;
    }

    impl<T: serde::Serialize> Query for T {
        fn apply(&self, request: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
            request.query(self)
        }
    }

    impl serde::Serialize for super::Pairs {
        fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
            use serde::ser::SerializeSeq as _;
            let present: Vec<(&str, &String)> = self
                .0
                .iter()
                .filter_map(|(k, v)| v.as_ref().map(|v| (*k, v)))
                .collect();
            let mut seq = serializer.serialize_seq(Some(present.len()))?;
            for pair in present {
                seq.serialize_element(&pair)?;
            }
            seq.end()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{ClientConfig, PlatformClient, new_key, seg};

    #[test]
    fn segments_are_encoded_and_keys_are_valid() {
        assert_eq!(seg("tenant-1"), "tenant-1");
        assert_eq!(seg("a/b c"), "a%2Fb%20c");
        let key = new_key();
        assert!(
            ever_one_platform_api::ids::valid_idempotency_key(&key),
            "{key}"
        );
    }

    #[test]
    fn a_bad_identity_is_a_configuration_error() {
        let refused = PlatformClient::new(
            ClientConfig::new("https://localhost:9443").with_identity(b"not a cert", b"not a key"),
        );
        assert!(refused.is_err());
        let fake =
            PlatformClient::new(ClientConfig::new("http://127.0.0.1:1").fake_caller("ever-ops"));
        assert!(fake.is_ok());
        let debug = format!(
            "{:?}",
            ClientConfig::new("x").with_identity(b"c", b"SECRET-KEY")
        );
        assert!(!debug.contains("SECRET-KEY"), "{debug}");
    }
}
