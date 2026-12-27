// SPDX-License-Identifier: Apache-2.0
//! Ever One's events pushed in (api-spec §8A; provisioning-spec §2A.4, inference-gateway-spec §3.2):
//! `POST /internal/platform-events` on the `api` role.
//!
//! The route is **cluster only**: it sits outside `/v1`, which is all the web servers proxy, so no public origin
//! reaches it. Ever One presents its service token as a bearer (`EVER_OPS_EVER_ONE_EVENTS_TOKEN`, or the previous one
//! during a rotation; constant time) **and** signs the body with one of its event keys (`EVER_OPS_EVER_ONE_EVENTS_KEYS`):
//! `Ever-One-Timestamp: <unix seconds>` (± 300 s) and `Ever-One-Signature: ed25519=<base64>` over
//! `"<timestamp>.<raw body>"`, checked before the body is parsed — a leaked token alone forges nothing. Without both
//! variables the route does not exist. Each push carries one event of the contract's envelope; it is checked against
//! its tenant and stored once ([`ever_ops_domain_instances::platform_events::store`]) — the worker applies it in order
//! per instance. The same events are also pulled by cursor over Ever Ops's caller mTLS, so a missed push loses
//! nothing.

use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use ever_ops_domain_instances::platform_events::{self, Refusal, StoreError};
use ever_ops_platform_api::Event;
use serde::Serialize;
use utoipa::ToSchema;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use crate::ApiState;
use crate::problem::Problem;

/// What a push did.
#[derive(Debug, Serialize, ToSchema)]
pub(crate) struct EventReceived {
    /// `false` when this event was stored before (a redelivery, or pulled already): nothing happens twice.
    stored: bool,
}

/// One Ever One event (the envelope of provisioning-spec §2A.4, the vendored contract's `Event`), pushed by Ever One
/// with its service token and signed with its event key (`Ever-One-Timestamp`, `Ever-One-Signature`). Stored once and
/// applied by the worker in order per instance.
#[utoipa::path(post, path = "/internal/platform-events", tag = "internal",
    security(("ever_one_service_token" = [])),
    params(("Ever-One-Timestamp" = String, Header, description = "Unix seconds of the signature (± 300 s)"),
           ("Ever-One-Signature" = String, Header, description = "`ed25519=<base64>` over `\"<timestamp>.<raw body>\"`")),
    request_body = Event,
    responses((status = 202, body = EventReceived), (status = 400, body = Problem), (status = 401, body = Problem),
              (status = 404, body = Problem), (status = 413, body = Problem), (status = 415, body = Problem),
              (status = 422, body = Problem)))]
pub(crate) async fn platform_events(
    State(state): State<ApiState>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Result<(StatusCode, axum::Json<EventReceived>), Problem> {
    let Some(auth) = state.inner.cfg.ever_one_events.as_ref() else {
        return Err(Problem::not_found());
    };
    let presented = headers
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .unwrap_or_default();
    if !auth.token_ok(presented) {
        state.inner.metrics.form("ever_one_event", "token_invalid");
        return Err(Problem::new(
            StatusCode::UNAUTHORIZED,
            "service_token_invalid",
            "Present Ever One's service token",
        ));
    }
    let h = |n: &str| headers.get(n).and_then(|v| v.to_str().ok());
    let now = time::OffsetDateTime::now_utc().unix_timestamp();
    if let Err(why) =
        auth.signature_ok(h("ever-one-timestamp"), h("ever-one-signature"), &body, now)
    {
        state
            .inner
            .metrics
            .form("ever_one_event", "signature_invalid");
        tracing::warn!(%why, "Ever One event push refused");
        return Err(Problem::new(
            StatusCode::UNAUTHORIZED,
            "signature_invalid",
            "The event's signature does not verify",
        ));
    }
    let is_json = headers
        .get(axum::http::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.starts_with("application/json"));
    if !is_json {
        return Err(Problem::new(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "unsupported_media_type",
            "Send application/json",
        ));
    }
    let event: Event = serde_json::from_slice(&body).map_err(|e| {
        Problem::invalid(
            "body",
            "enum_invalid",
            format!("not an Ever One event envelope: {e}"),
        )
    })?;
    let mut tx = state.inner.sys.begin().await?;
    let stored = match platform_events::store(&mut tx, &event).await {
        Ok(stored) => stored,
        Err(StoreError::Refused(Refusal::Invalid(field, why))) => {
            state.inner.metrics.form("ever_one_event", "invalid");
            return Err(Problem::invalid(field, "invalid", why));
        }
        Err(StoreError::Refused(Refusal::TenantMismatch(why))) => {
            state
                .inner
                .metrics
                .form("ever_one_event", "tenant_mismatch");
            tracing::warn!(event = %event.id, kind = %event.kind, %why, "Ever One event refused");
            return Err(Problem::new(
                StatusCode::UNPROCESSABLE_ENTITY,
                "tenant_mismatch",
                "The event's tenant, instance, machine and client do not belong together",
            ));
        }
        Err(StoreError::Db(e)) => return Err(e.into()),
    };
    tx.commit().await?;
    state.inner.metrics.form(
        "ever_one_event",
        if stored { "stored" } else { "duplicate" },
    );
    Ok((StatusCode::ACCEPTED, axum::Json(EventReceived { stored })))
}

/// The internal operations of the `api` role.
pub(crate) fn routes() -> OpenApiRouter<ApiState> {
    OpenApiRouter::new().merge(OpenApiRouter::new().routes(routes!(platform_events)).layer(
        axum::extract::DefaultBodyLimit::max(platform_events::MAX_EVENT_BYTES),
    ))
}
