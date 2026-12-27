// SPDX-License-Identifier: Apache-2.0
//! The `hooks` role (`ops-hooks.ever.co`): inbound webhooks, each behind its feature flag.
//!
//! A disabled route answers `404 feature_disabled` and is absent from `/v1/openapi.json`
//! (testing-strategy §6.6 step 5). Ever Now's deliveries are verified and stored here; the worker applies them:
//! `listing.updated` refreshes the price mirror, the five sale events become engagements and hours
//! (`docs/specs/now-sync-spec.md`). Stripe Connect payouts and the Ever Works bridge are not built yet.

use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::routing::get;
use ever_ops_plugin_api::{
    EVER_NOW_SELLER_WORKSPACE, EVERWORKS_DOOR, Flag, PAYOUTS_STRIPE_CONNECT,
};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use crate::ApiState;
use crate::problem::Problem;

/// An Ever Now delivery's answer.
#[derive(Debug, serde::Serialize, utoipa::ToSchema)]
pub(crate) struct DeliveryReceived {
    /// `false` when this event was stored before (a redelivery or a replay: nothing happens twice).
    stored: bool,
}

fn gated(state: &ApiState, flag: Flag, what: &str) -> Problem {
    if state.inner.host.enabled(flag) {
        Problem::new(
            StatusCode::NOT_IMPLEMENTED,
            "not_implemented",
            format!("{what} is not built yet"),
        )
    } else {
        Problem::feature_disabled(flag.name)
    }
}

/// Ever Now events of one seller workspace (Ever Now's event names; the envelope `{id, type, timestamp, data}`,
/// Standard Webhooks signature with the workspace's secret, 5-minute tolerance). A verified delivery is
/// stored once (`webhook_inbox`, keyed by the event's `id` — the same on every retry and on the replay) and
/// handled by the worker (`ever_now.handle_event`): `listing.updated` refreshes the read-only price mirror;
/// `time.slot_won`, `slot.contact_exchange_ready`, `time.slot_started`, `time.slot_ended` and
/// `time.slot_cancelled` create and move the buyer's engagement and its hours.
#[utoipa::path(post, path = "/v1/webhooks/ever-now/{workspace_id}", tag = "hooks",
    params(("workspace_id" = String, Path)),
    request_body(content = Object, content_type = "application/json",
                 description = "An Ever Now event envelope `{id, type, timestamp, data}`, Standard Webhooks headers"),
    responses((status = 202, body = DeliveryReceived), (status = 401, body = Problem),
              (status = 404, body = Problem), (status = 413, body = Problem), (status = 422, body = Problem),
              (status = 503, body = Problem)))]
pub(crate) async fn ever_now(
    State(state): State<ApiState>,
    Path(workspace_id): Path<String>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Result<(StatusCode, axum::Json<DeliveryReceived>), Problem> {
    if !state.inner.host.enabled(EVER_NOW_SELLER_WORKSPACE) {
        return Err(Problem::feature_disabled(EVER_NOW_SELLER_WORKSPACE.name));
    }
    let Some(kek) = state.inner.cfg.connectors_kek.clone() else {
        return Err(Problem::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "not_configured",
            "No connectors key on this instance",
        ));
    };
    let refused = || {
        Problem::new(
            StatusCode::UNAUTHORIZED,
            "signature_invalid",
            "The delivery's signature does not verify",
        )
    };
    // the connection goes back to the pool before any verification work
    let found = {
        let mut sys = state.inner.sys.acquire().await?;
        ever_ops_domain_catalog::evernow::webhook_secret(&mut sys, &workspace_id, &kek).await?
    };
    // an unknown workspace is answered like a bad signature: which workspaces are linked does not leak
    let Some((provider, secret)) = found else {
        state
            .inner
            .metrics
            .form("ever_now_webhook", "signature_invalid");
        return Err(refused());
    };
    let h = |n: &str| headers.get(n).and_then(|v| v.to_str().ok());
    let now = time::OffsetDateTime::now_utc().unix_timestamp();
    if let Err(e) = ever_ops_evernow_api::webhook::verify(
        &secret,
        h("webhook-id"),
        h("webhook-timestamp"),
        h("webhook-signature"),
        &body,
        now,
    ) {
        state
            .inner
            .metrics
            .form("ever_now_webhook", "signature_invalid");
        tracing::warn!(workspace = %workspace_id, error = %e, "Ever Now delivery refused");
        return Err(refused());
    }
    let envelope: ever_ops_evernow_api::Envelope = serde_json::from_slice(&body).map_err(|e| {
        Problem::invalid(
            "body",
            "enum_invalid",
            format!("not an Ever Now event envelope: {e}"),
        )
    })?;
    let delivery = h("webhook-id").unwrap_or_default().to_owned();
    let raw: serde_json::Value = serde_json::from_slice(&body).unwrap_or_default();
    let mut tx = state.inner.sys.begin().await?;
    let inbox: Option<i64> = sqlx::query_scalar(
        "INSERT INTO webhook_inbox (source, provider_id, source_event, event_type, reference, occurred_at, signature_ok, raw) \
         VALUES ('ever_now', $1, 'ever_now:' || $6 || ':' || $2, $3, $4, to_timestamp($7::bigint::double precision),                  true, $5) \
         ON CONFLICT (source_event) DO NOTHING RETURNING id",
    )
    .bind(provider)
    .bind(&envelope.id)
    .bind(&envelope.kind)
    .bind(&delivery)
    .bind(&raw)
    .bind(&workspace_id)
    .bind(envelope.timestamp)
    .fetch_optional(&mut *tx)
    .await?;
    if let Some(id) = inbox {
        sqlx::query("INSERT INTO ops_job (kind, payload) VALUES ($1, jsonb_build_object('inbox', $2::bigint))")
            .bind(ever_ops_domain_catalog::evernow::JOB_EVENT)
            .bind(id)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    state.inner.metrics.form(
        "ever_now_webhook",
        if inbox.is_some() {
            "stored"
        } else {
            "duplicate"
        },
    );
    Ok((
        StatusCode::ACCEPTED,
        axum::Json(DeliveryReceived {
            stored: inbox.is_some(),
        }),
    ))
}

/// The largest Ever Now delivery accepted (bytes).
const EVER_NOW_BODY_LIMIT: usize = 256 * 1024;

/// Stripe Connect payout events.
#[utoipa::path(post, path = "/v1/webhooks/stripe/connect", tag = "hooks",
    responses((status = 404, body = Problem), (status = 501, body = Problem)))]
pub(crate) async fn stripe_connect(State(state): State<ApiState>) -> Problem {
    gated(&state, PAYOUTS_STRIPE_CONNECT, "Stripe Connect payouts")
}

/// Ever Works events (the Ever Works bridge, not built yet).
#[utoipa::path(post, path = "/v1/webhooks/everworks", tag = "hooks",
    responses((status = 404, body = Problem), (status = 501, body = Problem)))]
pub(crate) async fn everworks(State(state): State<ApiState>) -> Problem {
    gated(&state, EVERWORKS_DOOR, "The Ever Works bridge")
}

/// The hooks operations (documented; flagged ones are dropped from the document when off).
pub(crate) fn routes() -> OpenApiRouter<ApiState> {
    OpenApiRouter::new()
        // an event envelope is small: a big body is refused before it is read (and before any hashing)
        .merge(
            OpenApiRouter::new()
                .routes(routes!(ever_now))
                .layer(axum::extract::DefaultBodyLimit::max(EVER_NOW_BODY_LIMIT)),
        )
        .routes(routes!(stripe_connect))
        .routes(routes!(everworks))
}

pub(crate) fn router(state: ApiState) -> axum::Router {
    let (router, _) = routes().split_for_parts();
    router
        .route("/healthz", get(|| async { "ok" }))
        .fallback(|| async { Problem::not_found() })
        .layer(axum::middleware::from_fn(crate::middleware::responses))
        .with_state(state)
}
