//! `ever-one-platform-fake` — **`platform-fake`** (spec 014 decision 19): the Ever platform API
//! (Provisioner API v1 and Inference control API v1) served from memory, for consumers' tests.
//!
//! Ever Ops builds and tests against it (its `platform-fake` in CI, testing strategy §10): the same
//! routes, bodies and problem set as the real service, the same target-policy engine
//! (`ever_one_platform_api::policy`), and a full machine lifecycle the real service only gains
//! with CO-01: create (with an optional boot delay), identity issuance (a fake Instance CA signs the
//! CSR with the instance's SPIFFE SAN), stop/start, hibernate/resume, exports with an
//! always-passing verification (a manifest whose `sha256_tar` is `corrupt` fails it), the
//! export-before-destroy and two-approval rules, batches, events by cursor (optionally delivered
//! twice: at-least-once), cost reports, inference policies, registrations, usage (injected through
//! `POST /_fake/inference/usage`) and kill switches. The conformance suite
//! (`ever-one-platform-conformance`) passes against it with no skipped case.
//!
//! **A test double, never a service:** no TLS; the caller comes from the `X-Ever-Fake-Caller`
//! header; state lives in memory; [`serve`] refuses a non-loopback address unless told otherwise.
//!
//! ```no_run
//! # async fn demo() -> std::io::Result<()> {
//! let fake = ever_one_platform_fake::spawn(ever_one_platform_fake::FakeConfig::default()).await?;
//! println!("{}", fake.base_url());
//! # Ok(()) }
//! ```

#![allow(
    clippy::result_large_err,
    reason = "Problem is the platform API's one error body"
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

mod infer;
mod pki;
mod prov;

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use axum::Router;
use axum::extract::{Request, State};
use axum::http::StatusCode;
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use ever_one_platform_api::caller::{FAKE_CALLER_HEADER, valid_caller_name};
use ever_one_platform_api::policy::{PlatformTarget, platform_default};
use ever_one_platform_api::provisioner::{Event, ImageView, RuntimeRelease, TargetPolicy};
use ever_one_platform_api::server::{json, route_not_found};
use ever_one_platform_api::{CallerIdentity, Code, Problem};
use serde::Deserialize;
use serde_json::{Value, json};
use time::OffsetDateTime;

/// The fake's configuration.
#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct FakeConfig {
    /// Callers registered for the Provisioner API, with their required labels.
    pub callers: BTreeMap<String, Vec<String>>,
    /// Callers registered for the Inference API.
    pub inference_callers: Vec<String>,
    /// The installation's environment (`dev`, `stage`, `prod`; prod archive destroys need two
    /// approvals).
    pub env: String,
    /// Platform targets.
    pub platform_targets: Vec<PlatformTarget>,
    /// The platform default policy.
    pub default_policy: TargetPolicy,
    /// A new tenant's quota: machines, running, vCPU, concurrent provisioning.
    pub default_quota: [u32; 4],
    /// The installation-wide machine cap.
    pub global_max_machines: u32,
    /// How long a machine takes to reach `running`, in milliseconds.
    pub boot_delay_ms: u64,
    /// Deliver every event twice (at-least-once consumers must dedupe on `id`).
    pub duplicate_events: bool,
    /// `GET /v1/runtime-releases`.
    pub releases: Vec<RuntimeRelease>,
    /// `GET /v1/images`.
    pub images: Vec<ImageView>,
}

impl Default for FakeConfig {
    fn default() -> Self {
        Self {
            callers: BTreeMap::from([("ever-ops".to_owned(), vec!["engagement".to_owned()])]),
            inference_callers: vec!["ever-ops".to_owned()],
            env: "dev".to_owned(),
            platform_targets: [
                json!({ "target_id": "hetzner-eu", "backend": "hetzner", "locations": ["fsn1", "nbg1", "hel1"], "regions": ["eu-central", "eu-north"], "residency_codes": ["eu", "eu-de", "eu-strict"], "cost_model": { "kind": "rate_card", "rate_card": { "eur_per_vcpu_hour": "0.004", "eur_per_gb_ram_hour": "0.001", "eur_per_gb_disk_month": "0.05", "eur_per_ipv4_month": "0.6" } } }),
                json!({ "target_id": "hetzner-us", "backend": "hetzner", "locations": ["ash"], "regions": ["us-east"], "residency_codes": ["us-east"], "cost_model": { "kind": "provider_pricing" } }),
                json!({ "target_id": "k8s-agents", "backend": "k8s", "locations": ["homelab"], "regions": ["eu-central"], "residency_codes": ["eu", "eu-de"], "isolation_modes": ["sandbox"], "cost_model": { "kind": "rate_card", "rate_card": { "eur_per_vcpu_hour": "0.002", "eur_per_gb_ram_hour": "0.0005", "eur_per_gb_disk_month": "0.04" } } }),
            ]
            .into_iter()
            .filter_map(|v| serde_json::from_value::<PlatformTarget>(v).ok())
            .collect(),
            default_policy: platform_default(),
            default_quota: [10, 8, 40, 3],
            global_max_machines: 500,
            boot_delay_ms: 0,
            duplicate_events: false,
            releases: Vec::new(),
            images: vec![ImageView {
                version: "2026.10".to_owned(),
                channel: ever_one_platform_api::provisioner::Channel::Stable,
                created_at: OffsetDateTime::UNIX_EPOCH,
                supported_until: None,
            }],
        }
    }
}

impl FakeConfig {
    /// Checks the configuration.
    ///
    /// # Errors
    /// What is wrong.
    pub fn validate(&self) -> Result<(), String> {
        if let Some(bad) = self
            .callers
            .keys()
            .chain(self.inference_callers.iter())
            .find(|c| !valid_caller_name(c))
        {
            return Err(format!("caller `{bad}` must match [a-z][a-z0-9-]{{0,31}}"));
        }
        for target in &self.platform_targets {
            target.validate()?;
        }
        Ok(())
    }
}

/// What a write answers.
pub(crate) type Outcome = Result<(StatusCode, Value), Problem>;

/// Everything the fake holds.
pub(crate) struct Shared {
    pub(crate) config: FakeConfig,
    pub(crate) state: Mutex<prov::State>,
    pub(crate) inference: Mutex<infer::State>,
    pub(crate) events: tokio::sync::Notify,
    pub(crate) ca: pki::InstanceCa,
}

impl Shared {
    pub(crate) fn state(&self) -> MutexGuard<'_, prov::State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn inference(&self) -> MutexGuard<'_, infer::State> {
        self.inference
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }
}

pub(crate) type Fake = Arc<Shared>;

/// Idempotency (PS §2A.2) over an in-memory map: replay, mismatch, store non-retryable outcomes.
pub(crate) fn idempotent(
    store: &mut BTreeMap<(String, String), (String, u16, Value)>,
    caller: &str,
    key: &str,
    hash: &str,
    op: impl FnOnce() -> Outcome,
) -> Response {
    let slot = (caller.to_owned(), key.to_owned());
    if let Some((stored_hash, status, body)) = store.get(&slot) {
        if stored_hash != hash {
            return Problem::new(
                Code::IdempotencyMismatch,
                "this Idempotency-Key was used for another request",
            )
            .into_response();
        }
        return replay(*status, body);
    }
    let (status, body) = match op() {
        Ok((status, body)) => (status.as_u16(), body),
        Err(problem) if problem.retryable => return problem.into_response(),
        Err(problem) => (
            problem.status,
            serde_json::to_value(&problem).unwrap_or_default(),
        ),
    };
    store.insert(slot, (hash.to_owned(), status, body.clone()));
    replay(status, &body)
}

pub(crate) fn replay(status: u16, body: &Value) -> Response {
    let status = StatusCode::from_u16(status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    if (status.is_client_error() || status.is_server_error())
        && let Ok(problem) = serde_json::from_value::<Problem>(body.clone())
    {
        return problem.into_response();
    }
    if status == StatusCode::NO_CONTENT {
        return status.into_response();
    }
    json(status, body)
}

/// Appends an event for a caller (twice with `duplicate_events`) and wakes long polls.
pub(crate) fn emit(fake: &Shared, events: &mut Vec<(String, Event)>, caller: &str, event: Event) {
    if fake.config.duplicate_events {
        events.push((caller.to_owned(), event.clone()));
    }
    events.push((caller.to_owned(), event));
    fake.events.notify_waiters();
}

/// The caller from `X-Ever-Fake-Caller` (`401` without it).
async fn caller(State(fake): State<Fake>, mut request: Request, next: Next) -> Response {
    let name = request
        .headers()
        .get(FAKE_CALLER_HEADER)
        .and_then(|v| v.to_str().ok())
        .filter(|c| valid_caller_name(c))
        .map(str::to_owned);
    let Some(name) = name else {
        return Problem::unauthorized("platform-fake: send the caller in X-Ever-Fake-Caller (the real service reads a client certificate)").into_response();
    };
    request.extensions_mut().insert(CallerIdentity {
        caller: name,
        env: fake.config.env.clone(),
    });
    next.run(request).await
}

/// The fake's router: both APIs, plus the `/_fake/*` controls (no caller needed).
///
/// # Errors
/// An invalid configuration, or a CA that cannot be generated.
pub fn router(config: FakeConfig) -> Result<Router, String> {
    config.validate()?;
    let fake: Fake = Arc::new(Shared {
        config,
        state: Mutex::new(prov::State::default()),
        inference: Mutex::new(infer::State::default()),
        events: tokio::sync::Notify::new(),
        ca: pki::InstanceCa::new().map_err(|e| format!("the fake Instance CA: {e}"))?,
    });
    // The fallback sits behind the caller check, as on the real listener: no caller → 401 first.
    let apis = prov::router(fake.clone())
        .merge(infer::router(fake.clone()))
        .fallback(|| async { route_not_found() })
        .layer(middleware::from_fn_with_state(fake.clone(), caller));
    Ok(Router::new()
        .route("/_fake/reset", post(reset))
        .route("/_fake/inference/usage", post(infer::inject_usage))
        .route("/_fake/health", get(|| async { "ok" }))
        .with_state(fake)
        .merge(apis))
}

async fn reset(State(fake): State<Fake>) -> StatusCode {
    *fake.state() = prov::State::default();
    *fake.inference() = infer::State::default();
    StatusCode::NO_CONTENT
}

/// A running fake on `127.0.0.1:<port>`; stops when dropped.
#[derive(Debug)]
pub struct FakeHandle {
    addr: SocketAddr,
    task: tokio::task::JoinHandle<()>,
}

impl FakeHandle {
    /// `http://127.0.0.1:<port>`.
    #[must_use]
    pub fn base_url(&self) -> String {
        format!("http://{}", self.addr)
    }

    /// The bound address.
    #[must_use]
    pub const fn addr(&self) -> SocketAddr {
        self.addr
    }
}

impl Drop for FakeHandle {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// Starts a fake on a free loopback port.
///
/// # Errors
/// The configuration is invalid, or the port cannot be bound.
pub async fn spawn(config: FakeConfig) -> std::io::Result<FakeHandle> {
    let app = router(config).map_err(std::io::Error::other)?;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let addr = listener.local_addr()?;
    let task = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    Ok(FakeHandle { addr, task })
}

/// Serves a fake until the process ends (the `ever-one-platform-fake` binary).
///
/// # Errors
/// A non-loopback address without `allow_remote`, an invalid configuration, or a bind failure.
pub async fn serve(
    config: FakeConfig,
    addr: SocketAddr,
    allow_remote: bool,
) -> std::io::Result<()> {
    if !addr.ip().is_loopback() && !allow_remote {
        return Err(std::io::Error::other(
            "platform-fake is a test double: it binds loopback only unless --allow-remote",
        ));
    }
    let app = router(config).map_err(std::io::Error::other)?;
    let listener = tokio::net::TcpListener::bind(addr).await?;
    tracing::info!(%addr, "platform-fake: serving (test double; caller from X-Ever-Fake-Caller)");
    axum::serve(listener, app).await
}

/// Waits up to `wait` for new events (a long poll).
pub(crate) async fn wait_for_events(fake: &Shared, wait: Duration) {
    if wait.is_zero() {
        return;
    }
    let _ = tokio::time::timeout(wait, fake.events.notified()).await;
}

#[cfg(test)]
mod tests {
    use super::FakeConfig;

    #[test]
    fn the_default_configuration_is_valid() {
        let config = FakeConfig::default();
        assert!(config.validate().is_ok());
        assert_eq!(
            config.platform_targets.len(),
            3,
            "every default target parses"
        );
        assert!(super::router(config).is_ok());
    }

    #[tokio::test]
    async fn a_remote_bind_needs_the_flag() {
        let refused = super::serve(
            FakeConfig::default(),
            "0.0.0.0:0".parse().expect("addr"),
            false,
        )
        .await;
        assert!(refused.is_err());
    }
}
