// SPDX-License-Identifier: Apache-2.0
//! Ever Ops HTTP surfaces (tier T6 role libs): `api`, `instance`, `hooks` (architecture §11).
//!
//! - **api** (`ever-ops-api:8080`): `/healthz`, `/v1/meta`, `/v1/openapi.json`, sign-in
//!   (`/v1/auth/*`), `/v1/me`, the customer surface `/v1/client/*`, the provider surface
//!   `/v1/provider/*` and the staff surface `/v1/staff/*`. Reached same-origin through the web
//!   servers' proxies (no public API host). Every operation is declared once with
//!   `#[utoipa::path]`: the router and `/v1/openapi.json` are built from the same declarations.
//! - **instance** (`ops-instance.ever.co`, Ever One mesh only): `/v1/instance/*` — Ever One's
//!   `instance-proto`.
//! - **hooks** (`ops-hooks.ever.co`): `/v1/webhooks/*`, every route behind its feature flag.
//!
//! Callers per surface: [`caller`] (sessions, API keys, the second factor, provider scopes).
//! The API never sets a cookie: the SolidStart servers own the session cookie and forward the
//! session as a bearer token (Ever Now's pattern, architecture §12 P2).

#![allow(
    clippy::result_large_err,
    reason = "Problem is the API's one error body (RFC 9457); every handler returns it"
)]

pub mod config;
pub mod metrics;
pub mod problem;
pub mod ratelimit;

mod caller;
mod hooks;
mod idempotency;
pub mod instance;
mod middleware;
mod oidc_http;
mod openapi;
mod revision;
mod routes;

use std::net::SocketAddr;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use axum::Router;
use axum::extract::{ConnectInfo, FromRequestParts};
use axum::http::HeaderMap;
use axum::http::request::Parts;
use ever_ops_auth::issuers::SignInMethods;
use ever_ops_core::roles::Role;
use ever_ops_notifier_api::MailSender;
use ever_ops_plugin_host::Host;
use sqlx::PgPool;

pub use config::ApiConfig;
pub use openapi::document as openapi_document;

use crate::problem::Problem;
use crate::ratelimit::RateLimiter;

/// Shared state of the HTTP roles.
#[derive(Clone)]
pub struct ApiState {
    inner: Arc<Inner>,
}

struct Inner {
    app: PgPool,
    sys: PgPool,
    mail: Arc<dyn MailSender>,
    host: Host,
    cfg: ApiConfig,
    sign_in: SignInMethods,
    /// The OIDC relying party for every issuer of `sign_in`.
    oidc: ever_ops_auth::oidc::RelyingParty<oidc_http::ReqwestOidc>,
    roles: Vec<Role>,
    ip_limiter: RateLimiter,
    /// OIDC start and finish calls per client address (each finish may call the issuer).
    oidc_limiter: RateLimiter,
    totp_failures: RateLimiter,
    mcp_limiter: RateLimiter,
    metrics: Arc<metrics::Metrics>,
    openapi: OnceLock<serde_json::Value>,
    /// The process's realtime hub (`GET /rt/sse`).
    realtime: ever_ops_realtime::Hub,
    /// The enabled connector plugins (`EVER_OPS_GW_<TOOL>_ENABLED`; set once at boot).
    connectors: OnceLock<ever_ops_connector_api::plugin::Connectors>,
}

impl ApiState {
    /// Builds the state. `app` = `ever_ops_app` pool (RLS), `sys` = `ever_ops_worker` pool (auth,
    /// staff routes, tenant creation).
    #[must_use]
    pub fn new(
        app: PgPool,
        sys: PgPool,
        mail: Arc<dyn MailSender>,
        host: Host,
        cfg: ApiConfig,
        sign_in: SignInMethods,
        roles: Vec<Role>,
    ) -> Self {
        let oidc = ever_ops_auth::oidc::RelyingParty::new(
            oidc_http::ReqwestOidc::new(),
            sign_in.clone(),
            &cfg.public_url,
            &cfg.admin_url,
        );
        Self {
            inner: Arc::new(Inner {
                realtime: ever_ops_realtime::Hub::new(sys.clone()),
                app,
                sys,
                mail,
                host,
                cfg,
                sign_in,
                oidc,
                roles,
                ip_limiter: RateLimiter::new(20, Duration::from_mins(10)),
                oidc_limiter: RateLimiter::new(60, Duration::from_mins(10)),
                totp_failures: RateLimiter::new(5, Duration::from_mins(15)),
                mcp_limiter: RateLimiter::new(120, Duration::from_mins(1)),
                metrics: Arc::new(metrics::Metrics::default()),
                openapi: OnceLock::new(),
                connectors: OnceLock::new(),
            }),
        }
    }

    /// Enables the connector plugins (once, at boot; a second call is ignored).
    #[must_use]
    pub fn with_connectors(self, connectors: ever_ops_connector_api::plugin::Connectors) -> Self {
        let _ = self.inner.connectors.set(connectors);
        self
    }

    /// The enabled connector plugins (none until [`Self::with_connectors`]).
    pub(crate) fn connectors(&self) -> ever_ops_connector_api::plugin::Connectors {
        self.inner.connectors.get().cloned().unwrap_or_default()
    }

    /// The shared counters (rendered on the metrics port).
    #[must_use]
    pub fn metrics(&self) -> Arc<metrics::Metrics> {
        Arc::clone(&self.inner.metrics)
    }

    /// This instance's OpenAPI document (built once).
    fn openapi(&self) -> serde_json::Value {
        self.inner
            .openapi
            .get_or_init(|| openapi::document(&self.inner.host))
            .clone()
    }

    fn client_ip(&self, headers: &HeaderMap, peer: Option<SocketAddr>) -> String {
        let hops = self.inner.cfg.trusted_proxy_hops;
        if hops > 0
            && let Some(xff) = headers.get("x-forwarded-for").and_then(|v| v.to_str().ok())
        {
            let chain: Vec<&str> = xff
                .split(',')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .collect();
            if chain.len() >= hops {
                return chain[chain.len() - hops].to_owned();
            }
        }
        peer.map_or_else(|| "unknown".to_owned(), |p| p.ip().to_string())
    }
}

/// Peer address when the server was started with connect info (tests run without it).
pub(crate) struct Peer(pub(crate) Option<SocketAddr>);

impl<S: Send + Sync> FromRequestParts<S> for Peer {
    type Rejection = std::convert::Infallible;

    fn from_request_parts(
        parts: &mut Parts,
        _: &S,
    ) -> impl std::future::Future<Output = Result<Self, Self::Rejection>> + Send {
        std::future::ready(Ok(Self(
            parts
                .extensions
                .get::<ConnectInfo<SocketAddr>>()
                .map(|c| c.0),
        )))
    }
}

/// The `api` role's router. `POST /mcp` dispatches its tools through a second copy of it, built once here and
/// handed over as an extension — that copy carries no extension, so a tool can never reach `/mcp` again.
pub fn api_router(state: ApiState) -> Router {
    let rest = served_router(state.clone());
    served_router(state).layer(axum::Extension(routes::mcp::Rest(rest)))
}

fn served_router(state: ApiState) -> Router {
    let (router, _) = routes::api().split_for_parts();
    router
        .route_layer(axum::middleware::from_fn_with_state(
            state.metrics(),
            metrics::count,
        ))
        .fallback(|| async { Problem::not_found() })
        .layer(axum::middleware::from_fn(middleware::responses))
        .with_state(state)
}

/// The `hooks` role's router (`ops-hooks.ever.co`).
pub fn hooks_router(state: ApiState) -> Router {
    hooks::router(state)
}

/// The `instance` role's router (`ops-instance.ever.co`, mesh only).
pub fn instance_router(state: ApiState) -> Router {
    instance::router(state)
}
