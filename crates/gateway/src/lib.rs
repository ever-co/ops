// SPDX-License-Identifier: Apache-2.0
//! The `gateway` role (tier T6 role lib): the connector gateway — one door for every customer tool
//! (connector-gateway-spec). It serves the tools' webhooks on the hooks host, `/v1/webhooks/{tool}/{app_key}[/…]`
//! (gateway spec §1.3) and the same under `/hooks/{tool}/{app_key}[/…]` (deployment-spec §1.1, the prefix
//! the hosted Ingress sends to `ever-ops-gateway`), verifies and stores each delivery
//! (`ever_ops_domain_gateway::ingress`) and prompts the router through Valkey streams ([`bus`]).
//!
//! A tool whose plugin is not enabled (`EVER_OPS_GW_<TOOL>_ENABLED`) answers `404 feature_disabled`. Every answer to a
//! tool is a small JSON body; a database outage is `503` so the tool retries (§10.7).

pub mod bus;
pub mod metrics;

use std::collections::BTreeMap;
use std::sync::Arc;

use axum::Router;
use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, Path, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use ever_ops_auth::sealed::SealKey;
use ever_ops_connector_api::plugin::{Connectors, IngestError, IngressRequest};
use ever_ops_connector_api::tool::Tool;
use ever_ops_core::env::{ConfigError, Env, Source};
use ever_ops_core::roles::Mode;
use ever_ops_domain_gateway::ingress::{self, IngressError};
use ever_ops_domain_gateway::redact::Redactor;
use ever_ops_plugin_connector_linear::{Linear, LinearConfig};
use serde_json::json;
use sqlx::PgPool;

/// The largest delivery accepted (bytes; installs and file events stay well below).
pub const BODY_LIMIT: usize = 1 << 20;

/// The enabled connector plugins (`EVER_OPS_GW_<TOOL>_ENABLED`), each pointed at its tool — or, on a self-hosted test
/// stack, at a local double (`EVER_OPS_GW_LINEAR_API_URL`, `EVER_OPS_GW_LINEAR_OAUTH_URL`; hosted: `https://` only).
///
/// # Errors
/// A malformed switch or URL.
pub fn connectors_from_env<S: Source>(env: &Env<S>, mode: Mode) -> Result<Connectors, ConfigError> {
    let mut out = Connectors::new();
    if env.bool_or(&Tool::Linear.flag_variable(), false)? {
        let defaults = LinearConfig::default();
        let url = |name: &str, default: String| -> Result<String, ConfigError> {
            let v = env.optional(name)?.unwrap_or(default);
            let ok =
                v.starts_with("https://") || (mode == Mode::Selfhost && v.starts_with("http://"));
            if ok {
                Ok(v)
            } else {
                Err(ConfigError::Malformed {
                    name: name.to_owned(),
                    reason: "an https:// URL (http:// only on a self-hosted instance)".to_owned(),
                })
            }
        };
        let cfg = LinearConfig {
            api_url: url("EVER_OPS_GW_LINEAR_API_URL", defaults.api_url)?,
            oauth_url: url("EVER_OPS_GW_LINEAR_OAUTH_URL", defaults.oauth_url)?,
        };
        let linear = Linear::new(&cfg).map_err(|reason| ConfigError::Malformed {
            name: Tool::Linear.flag_variable(),
            reason,
        })?;
        out = out.with(Arc::new(linear));
    }
    Ok(out)
}

/// What the gateway role needs.
#[derive(Clone)]
pub struct GatewayState {
    inner: Arc<Inner>,
}

struct Inner {
    sys: PgPool,
    kek: Option<SealKey>,
    connectors: Connectors,
    bus: Option<Arc<bus::Bus>>,
    redactor: Redactor,
    metrics: Arc<metrics::GatewayMetrics>,
}

impl GatewayState {
    /// The gateway's state: the system pool, the connectors key (without it nothing is verified: every tool answers
    /// `503`), the enabled plugins and Valkey (none: the router polls Postgres).
    #[must_use]
    pub fn new(
        sys: PgPool,
        kek: Option<SealKey>,
        connectors: Connectors,
        bus: Option<Arc<bus::Bus>>,
    ) -> Self {
        let metrics = Arc::new(metrics::GatewayMetrics::default());
        metrics.set_valkey_degraded(bus.is_none());
        Self {
            inner: Arc::new(Inner {
                sys,
                kek,
                connectors,
                bus,
                redactor: Redactor::new(),
                metrics,
            }),
        }
    }

    /// The gateway's metrics (rendered on the metrics port).
    #[must_use]
    pub fn metrics(&self) -> Arc<metrics::GatewayMetrics> {
        Arc::clone(&self.inner.metrics)
    }

    /// The Valkey bus, when configured.
    #[must_use]
    pub fn bus(&self) -> Option<Arc<bus::Bus>> {
        self.inner.bus.clone()
    }
}

fn answer(status: StatusCode, code: &str) -> Response {
    (status, axum::Json(json!({ "code": code }))).into_response()
}

#[allow(
    clippy::too_many_lines,
    reason = "one delivery: refuse, store, prompt, answer — each outcome its counter"
)]
async fn webhook(
    State(state): State<GatewayState>,
    Path(path): Path<BTreeMap<String, String>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let tool_name = path.get("tool").cloned().unwrap_or_default();
    let app_key = path.get("app_key").cloned().unwrap_or_default();
    let Some(tool) = Tool::parse(&tool_name) else {
        return answer(StatusCode::NOT_FOUND, "not_found");
    };
    let Some(plugin) = state.inner.connectors.get(tool).cloned() else {
        return answer(StatusCode::NOT_FOUND, "feature_disabled");
    };
    let Some(kek) = state.inner.kek.clone() else {
        return answer(StatusCode::SERVICE_UNAVAILABLE, "not_configured");
    };
    let req = IngressRequest {
        subpath: path
            .get("rest")
            .map(|r| format!("/{r}"))
            .unwrap_or_default(),
        headers: headers
            .iter()
            .filter_map(|(k, v)| {
                Some((k.as_str().to_ascii_lowercase(), v.to_str().ok()?.to_owned()))
            })
            .collect(),
        body: body.to_vec(),
    };
    let received = async {
        let mut tx = state.inner.sys.begin().await?;
        let r = ingress::receive(
            &mut tx,
            &kek,
            &state.inner.redactor,
            plugin.as_ref(),
            tool,
            &app_key,
            &req,
            time::OffsetDateTime::now_utc(),
        )
        .await?;
        tx.commit().await?;
        Ok::<_, IngressError>(r)
    }
    .await;
    let m = &state.inner.metrics;
    match received {
        Ok(r) => {
            if let Some((status, body, content_type)) = r.challenge {
                m.inbound(tool.as_str(), "challenge");
                return (
                    StatusCode::from_u16(status).unwrap_or(StatusCode::OK),
                    [(header::CONTENT_TYPE, content_type)],
                    body,
                )
                    .into_response();
            }
            m.inbound(
                tool.as_str(),
                if r.stored.is_empty() {
                    "nothing_new"
                } else {
                    "stored"
                },
            );
            for s in &r.stored {
                m.event(tool.channel_kind().as_str(), s.kind);
            }
            if let Some(bus) = &state.inner.bus {
                for s in &r.stored {
                    let stream = format!("gw:norm:{}", bus::shard_of(&s.conversation_key));
                    if let Err(e) = bus.publish(&stream, &s.id.to_string()).await {
                        tracing::warn!(error = %e, "valkey unavailable: the router's Postgres poll picks the event up");
                        break;
                    }
                }
                m.set_valkey_degraded(bus.degraded());
            }
            (
                StatusCode::OK,
                axum::Json(
                    json!({ "ok": true, "stored": r.stored.len(), "duplicates": r.duplicates,
                                   "unconnected": r.unconnected, "ignored": r.ignored }),
                ),
            )
                .into_response()
        }
        Err(IngressError::UnknownApp) => {
            m.inbound(tool.as_str(), "unknown_app");
            answer(StatusCode::NOT_FOUND, "not_found")
        }
        Err(IngressError::Ingest(IngestError::Signature(why))) => {
            m.inbound(tool.as_str(), "signature_invalid");
            tracing::warn!(tool = tool.as_str(), app = %app_key, %why, "webhook refused");
            answer(StatusCode::UNAUTHORIZED, "signature_invalid")
        }
        Err(IngressError::Ingest(IngestError::Stale)) => {
            m.inbound(tool.as_str(), "stale");
            tracing::warn!(tool = tool.as_str(), app = %app_key, "webhook refused: outside its time window");
            answer(StatusCode::UNAUTHORIZED, "signature_invalid")
        }
        Err(IngressError::Ingest(IngestError::Malformed(why))) => {
            m.inbound(tool.as_str(), "malformed");
            tracing::warn!(tool = tool.as_str(), app = %app_key, %why, "webhook unreadable");
            answer(StatusCode::BAD_REQUEST, "bad_request")
        }
        Err(IngressError::Ingest(IngestError::NotConfigured) | IngressError::App(_)) => {
            m.inbound(tool.as_str(), "not_configured");
            answer(StatusCode::SERVICE_UNAVAILABLE, "not_configured")
        }
        Err(IngressError::Db(e)) => {
            m.inbound(tool.as_str(), "unavailable");
            tracing::error!(error = %e, "webhook not stored: the tool will retry");
            answer(StatusCode::SERVICE_UNAVAILABLE, "unavailable")
        }
    }
}

/// The gateway's router (`ever-ops-gateway:8081`).
pub fn router(state: GatewayState) -> Router {
    Router::new()
        .route("/healthz", get(|| async { "ok" }))
        .route("/v1/webhooks/{tool}/{app_key}", post(webhook))
        .route("/v1/webhooks/{tool}/{app_key}/{*rest}", post(webhook))
        .route("/hooks/{tool}/{app_key}", post(webhook))
        .route("/hooks/{tool}/{app_key}/{*rest}", post(webhook))
        .fallback(|| async { answer(StatusCode::NOT_FOUND, "not_found") })
        .layer(DefaultBodyLimit::max(BODY_LIMIT))
        .with_state(state)
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;

    fn env(pairs: &[(&str, &str)]) -> Env<HashMap<String, String>> {
        Env::from_source(
            pairs
                .iter()
                .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
                .collect(),
        )
    }

    #[test]
    fn connectors_follow_their_switches_and_doubles_stay_on_self_hosted_stacks() {
        let none = connectors_from_env(&env(&[]), Mode::Hosted).map(|c| c.tools());
        assert_eq!(none, Ok(vec![]));
        let on = connectors_from_env(
            &env(&[("EVER_OPS_GW_LINEAR_ENABLED", "true")]),
            Mode::Hosted,
        )
        .map(|c| c.tools());
        assert_eq!(on, Ok(vec![Tool::Linear]));
        let double = [
            ("EVER_OPS_GW_LINEAR_ENABLED", "true"),
            (
                "EVER_OPS_GW_LINEAR_API_URL",
                "http://127.0.0.1:18091/linear",
            ),
        ];
        assert!(connectors_from_env(&env(&double), Mode::Selfhost).is_ok());
        // control: a plain-http tool URL on the hosted service
        assert!(matches!(
            connectors_from_env(&env(&double), Mode::Hosted),
            Err(ConfigError::Malformed { ref name, .. }) if name == "EVER_OPS_GW_LINEAR_API_URL"
        ));
    }
}
