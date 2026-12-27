// SPDX-License-Identifier: Apache-2.0
//! Outbound webhook endpoints (api-spec §5.5 customer, §5A.1 provider): register, list, disable, send a test event,
//! read the delivery log. Registration checks the URL with the SSRF guard and seals the signing secret, shown once;
//! the worker delivers (`ever-ops-plugin-webhooks`). Nothing here sends a request.

use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use ever_ops_db::events::{ActorKind, Audit, WebhookOwner};
use ever_ops_plugin_webhooks::endpoints::{Delivery, Endpoint, EndpointError, NewEndpoint};
use serde::Serialize;
use serde_json::json;
use sha2::Digest as _;
use utoipa::ToSchema;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;

use crate::ApiState;
use crate::caller::{ClientCaller, ClientCred, ProviderCaller};
use crate::idempotency::{self, Claim, IdempotencyKey};
use crate::problem::Problem;
use crate::routes::{Body, Page};

impl From<EndpointError> for Problem {
    fn from(err: EndpointError) -> Self {
        match err {
            EndpointError::NotFound => Self::not_found(),
            EndpointError::Invalid(field, code, msg) => Self::invalid(field, code, msg),
            EndpointError::Limit => Self::new(
                StatusCode::CONFLICT,
                "limit_reached",
                "At most 10 active webhook endpoints; disable one first",
            ),
            EndpointError::Seal => Self::internal(&"cannot seal the signing secret"),
            EndpointError::Db(e) => Self::internal(&e),
        }
    }
}

/// A registered endpoint with its signing secret, shown once (absent on an idempotent replay).
#[derive(Debug, Serialize, ToSchema)]
pub(crate) struct CreatedEndpoint {
    /// `whsec_…`: verify each delivery's `webhook-signature` with it (Standard Webhooks).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) secret: Option<String>,
    /// The endpoint.
    #[serde(flatten)]
    pub(crate) endpoint: Endpoint,
}

/// `202` of a test: the event that was queued.
#[derive(Debug, Serialize, ToSchema)]
pub(crate) struct TestQueued {
    /// The event id (`webhook-id` of the delivery).
    pub(crate) event_id: String,
}

fn no_kek() -> Problem {
    Problem::new(
        StatusCode::SERVICE_UNAVAILABLE,
        "not_configured",
        "This instance has no connectors key (EVER_OPS_CONNECTORS_KEK): webhook endpoints cannot be registered",
    )
}

/// Who manages a customer's endpoints: an owner in person, or a key with `webhooks:manage` while its creator is
/// still an owner. Returns the user recorded as the endpoint's creator (a key's creator).
async fn customer_manager(
    state: &ApiState,
    caller: &ClientCaller,
    org: Uuid,
) -> Result<Uuid, Problem> {
    caller.require_key_scope("webhooks:manage")?;
    match (&caller.cred, caller.role_in(org)) {
        (_, None) => Err(Problem::not_found()),
        (ClientCred::Key(k), Some(_)) => {
            let owner: bool =
                sqlx::query_scalar("SELECT org_member_has_role($1, $2, ARRAY['owner']::role[])")
                    .bind(org)
                    .bind(k.created_by)
                    .fetch_one(&state.inner.sys)
                    .await?;
            if owner {
                Ok(k.created_by)
            } else {
                Err(Problem::forbidden(
                    "this key's creator is no longer an owner of the organization",
                ))
            }
        }
        (ClientCred::Session(ctx), Some("owner")) => Ok(ctx.principal.user_id),
        (ClientCred::Session(_), Some(_)) => Err(Problem::forbidden(
            "only an owner of the organization manages webhook endpoints",
        )),
    }
}

fn rate_limited() -> Problem {
    Problem::new(
        StatusCode::TOO_MANY_REQUESTS,
        "rate_limited",
        "One test event per endpoint every 30 seconds",
    )
}

/// The audit row of an endpoint change, naming the owner's tenant.
#[allow(clippy::too_many_arguments)]
async fn audit_endpoint(
    tx: &mut sqlx::PgConnection,
    owner: WebhookOwner,
    actor_kind: ActorKind,
    actor_id: String,
    scope: Option<&str>,
    action: &str,
    endpoint: &Endpoint,
    request_id: Option<&str>,
) -> Result<(), Problem> {
    let (org_id, provider_id) = match owner {
        WebhookOwner::Org(o) => (Some(o), None),
        WebhookOwner::Provider(p) => (None, Some(p)),
    };
    ever_ops_db::events::audit(
        tx,
        &Audit {
            org_id,
            provider_id,
            actor_kind,
            actor_id,
            scope,
            action,
            target_kind: "webhook_endpoint",
            target_id: endpoint.id.to_string(),
            before: None,
            after: Some(json!({ "host": url::Url::parse(&endpoint.url).ok().and_then(|u| u.host_str().map(str::to_owned)),
                "url_sha256": hex::encode(sha2::Sha256::digest(endpoint.url.as_bytes())),
                "events": endpoint.events, "status": endpoint.status })),
            request_id,
        },
    )
    .await?;
    Ok(())
}

/// Registers the endpoint in the caller's transaction (claim → create → audit → store); the secret goes back once.
#[allow(clippy::too_many_arguments)]
async fn register(
    state: &ApiState,
    tx: &mut sqlx::PgConnection,
    owner: WebhookOwner,
    created_by: Uuid,
    principal: &str,
    actor_kind: ActorKind,
    scope: Option<&str>,
    key: &IdempotencyKey,
    op: &str,
    body: &NewEndpoint,
    request_id: Option<&str>,
) -> Result<Response, Problem> {
    let kek = state.inner.cfg.connectors_kek.clone().ok_or_else(no_kek)?;
    if let Claim::Replay(res) = idempotency::claim(tx, principal, key, op, body).await? {
        return Ok(res);
    }
    let (endpoint, secret) = ever_ops_plugin_webhooks::endpoints::create(
        tx,
        owner,
        created_by,
        body,
        &kek,
        &state.inner.cfg.webhooks_allow_hosts,
    )
    .await?;
    audit_endpoint(
        tx,
        owner,
        actor_kind,
        principal.to_owned(),
        scope,
        "webhook_endpoint.created",
        &endpoint,
        request_id,
    )
    .await?;
    let topic = match owner {
        WebhookOwner::Org(o) => format!("org:{o}"),
        WebhookOwner::Provider(p) => format!("provider:{p}"),
    };
    ever_ops_db::events::emit(
        tx,
        &topic,
        "webhook_endpoint.created",
        &json!({ "id": endpoint.id, "events": endpoint.events }),
    )
    .await?;
    let replay = CreatedEndpoint {
        secret: None,
        endpoint: endpoint.clone(),
    };
    idempotency::store(tx, principal, key, StatusCode::CREATED, &replay).await?;
    Ok((
        StatusCode::CREATED,
        Json(CreatedEndpoint {
            secret: Some(secret),
            endpoint,
        }),
    )
        .into_response())
}

/// Queues the test event for one endpoint (the worker delivers it like any other).
async fn queue_test(
    tx: &mut sqlx::PgConnection,
    owner: WebhookOwner,
    endpoint: &Endpoint,
) -> Result<String, Problem> {
    if endpoint.status != "active" {
        return Err(Problem::new(
            StatusCode::CONFLICT,
            "invalid_state",
            "A disabled endpoint receives no events",
        ));
    }
    if !ever_ops_plugin_webhooks::endpoints::claim_test(tx, owner, endpoint.id).await? {
        return Err(rate_limited());
    }
    let provider = match owner {
        WebhookOwner::Provider(p) => Some(p),
        WebhookOwner::Org(_) => None,
    };
    ever_ops_db::events::webhook(
        tx,
        owner,
        provider,
        ever_ops_plugin_webhooks::TEST_EVENT,
        &json!({ "endpoint_id": endpoint.id, "message": "A test event from Ever Ops" }),
    )
    .await?
    .ok_or_else(|| Problem::internal(&"the test event found no endpoint"))
}

// ── customer ─────────────────────────────────────────────────────────────────────────────────────

/// The organization's webhook endpoints (owner; key: `webhooks:manage`). The secrets are never shown again.
#[utoipa::path(get, path = "/v1/client/orgs/{org}/webhook-endpoints", tag = "client",
    security(("session" = []), ("customer_key" = [])), params(("org" = Uuid, Path)),
    responses((status = 200, body = Page<Endpoint>), (status = 401, body = Problem), (status = 403, body = Problem),
              (status = 404, body = Problem)))]
pub(crate) async fn client_list(
    State(state): State<ApiState>,
    caller: ClientCaller,
    Path(org): Path<Uuid>,
) -> Result<Json<Page<Endpoint>>, Problem> {
    customer_manager(&state, &caller, org).await?;
    let mut tx = ever_ops_db::tenant_tx(&state.inner.app, &caller.scope).await?;
    let items = ever_ops_plugin_webhooks::endpoints::list(&mut tx, WebhookOwner::Org(org)).await?;
    tx.commit().await?;
    Ok(Json(Page::all(items)))
}

/// Registers a webhook endpoint (owner; key: `webhooks:manage`; 🔁): `{url, events[]}` → `201` with the signing
/// secret, once. The URL is `https` with a public host (`422 not_public` otherwise); at most 10 active endpoints
/// (`409 limit_reached`).
#[utoipa::path(post, path = "/v1/client/orgs/{org}/webhook-endpoints", tag = "client",
    security(("session" = []), ("customer_key" = [])),
    params(("org" = Uuid, Path), ("Idempotency-Key" = String, Header, description = "16–64 url-safe characters")),
    request_body = NewEndpoint,
    responses((status = 201, body = CreatedEndpoint), (status = 401, body = Problem), (status = 403, body = Problem),
              (status = 404, body = Problem), (status = 409, body = Problem), (status = 422, body = Problem),
              (status = 503, body = Problem)))]
pub(crate) async fn client_create(
    State(state): State<ApiState>,
    caller: ClientCaller,
    Path(org): Path<Uuid>,
    key: IdempotencyKey,
    Body(body): Body<NewEndpoint>,
) -> Result<Response, Problem> {
    let created_by = customer_manager(&state, &caller, org).await?;
    let principal = caller.principal_id();
    let scope = matches!(caller.cred, ClientCred::Key(_)).then_some("webhooks:manage");
    state.inner.cfg.connectors_kek.as_ref().ok_or_else(no_kek)?;
    ever_ops_plugin_webhooks::endpoints::check_target(
        WebhookOwner::Org(org),
        &body,
        &state.inner.cfg.webhooks_allow_hosts,
        &ever_ops_plugin_webhooks::HttpNet,
    )
    .await?;
    let mut tx = ever_ops_db::tenant_tx(&state.inner.app, &caller.scope).await?;
    let res = register(
        &state,
        &mut tx,
        WebhookOwner::Org(org),
        created_by,
        &principal,
        ActorKind::User,
        scope,
        &key,
        &format!("POST /v1/client/orgs/{org}/webhook-endpoints"),
        &body,
        caller.request_id.as_deref(),
    )
    .await?;
    tx.commit().await?;
    Ok(res)
}

/// Disables an endpoint (owner; key: `webhooks:manage`; idempotent). Its pending deliveries give up.
#[utoipa::path(delete, path = "/v1/client/orgs/{org}/webhook-endpoints/{id}", tag = "client",
    security(("session" = []), ("customer_key" = [])), params(("org" = Uuid, Path), ("id" = Uuid, Path)),
    responses((status = 204, description = "Disabled"), (status = 401, body = Problem), (status = 403, body = Problem),
              (status = 404, body = Problem)))]
pub(crate) async fn client_disable(
    State(state): State<ApiState>,
    caller: ClientCaller,
    Path((org, id)): Path<(Uuid, Uuid)>,
) -> Result<StatusCode, Problem> {
    customer_manager(&state, &caller, org).await?;
    let mut tx = ever_ops_db::tenant_tx(&state.inner.app, &caller.scope).await?;
    let owner = WebhookOwner::Org(org);
    let was = ever_ops_plugin_webhooks::endpoints::get(&mut tx, owner, id).await?;
    let endpoint = ever_ops_plugin_webhooks::endpoints::disable(&mut tx, owner, id).await?;
    if was.status == "active" {
        let scope = matches!(caller.cred, ClientCred::Key(_)).then_some("webhooks:manage");
        audit_endpoint(
            &mut tx,
            owner,
            ActorKind::User,
            caller.principal_id(),
            scope,
            "webhook_endpoint.disabled",
            &endpoint,
            caller.request_id.as_deref(),
        )
        .await?;
    }
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Sends the test event `webhook.test` to one endpoint (owner; key: `webhooks:manage`) → `202 {event_id}`; the
/// delivery shows in the endpoint's log.
#[utoipa::path(post, path = "/v1/client/orgs/{org}/webhook-endpoints/{id}/test", tag = "client",
    security(("session" = []), ("customer_key" = [])), params(("org" = Uuid, Path), ("id" = Uuid, Path)),
    responses((status = 202, body = TestQueued), (status = 401, body = Problem), (status = 403, body = Problem),
              (status = 404, body = Problem), (status = 409, body = Problem), (status = 429, body = Problem)))]
pub(crate) async fn client_test(
    State(state): State<ApiState>,
    caller: ClientCaller,
    Path((org, id)): Path<(Uuid, Uuid)>,
) -> Result<Response, Problem> {
    customer_manager(&state, &caller, org).await?;
    let mut tx = ever_ops_db::tenant_tx(&state.inner.app, &caller.scope).await?;
    let owner = WebhookOwner::Org(org);
    let endpoint = ever_ops_plugin_webhooks::endpoints::get(&mut tx, owner, id).await?;
    let event_id = queue_test(&mut tx, owner, &endpoint).await?;
    tx.commit().await?;
    Ok((StatusCode::ACCEPTED, Json(TestQueued { event_id })).into_response())
}

/// An endpoint's newest 100 deliveries (owner; key: `webhooks:manage`).
#[utoipa::path(get, path = "/v1/client/orgs/{org}/webhook-endpoints/{id}/deliveries", tag = "client",
    security(("session" = []), ("customer_key" = [])), params(("org" = Uuid, Path), ("id" = Uuid, Path)),
    responses((status = 200, body = Page<Delivery>), (status = 401, body = Problem), (status = 403, body = Problem),
              (status = 404, body = Problem)))]
pub(crate) async fn client_deliveries(
    State(state): State<ApiState>,
    caller: ClientCaller,
    Path((org, id)): Path<(Uuid, Uuid)>,
) -> Result<Json<Page<Delivery>>, Problem> {
    customer_manager(&state, &caller, org).await?;
    let mut tx = ever_ops_db::tenant_tx(&state.inner.app, &caller.scope).await?;
    let endpoint =
        ever_ops_plugin_webhooks::endpoints::get(&mut tx, WebhookOwner::Org(org), id).await?;
    tx.commit().await?;
    let mut sys = state.inner.sys.acquire().await?;
    let items = ever_ops_plugin_webhooks::endpoints::deliveries(&mut sys, endpoint.id).await?;
    Ok(Json(Page::all(items)))
}

// ── provider ─────────────────────────────────────────────────────────────────────────────────────

/// The provider's webhook endpoints (`provider.settings.write`).
#[utoipa::path(get, path = "/v1/provider/{provider}/webhook-endpoints", tag = "provider",
    security(("session" = []), ("provider_key" = [])), params(("provider" = String, Path)),
    responses((status = 200, body = Page<Endpoint>), (status = 403, body = Problem)))]
pub(crate) async fn provider_list(
    State(state): State<ApiState>,
    caller: ProviderCaller,
    Path(_p): Path<String>,
) -> Result<Json<Page<Endpoint>>, Problem> {
    caller.require("provider.settings.write")?;
    let mut tx = ever_ops_db::tenant_tx(&state.inner.app, &caller.scope).await?;
    let items = ever_ops_plugin_webhooks::endpoints::list(
        &mut tx,
        WebhookOwner::Provider(caller.provider_id),
    )
    .await?;
    tx.commit().await?;
    Ok(Json(Page::all(items)))
}

/// Registers a provider webhook endpoint (`provider.settings.write`; 🔁) for the provider events (`catalog.*`,
/// `engagement.*`, `lead.created`, `trial.submitted`, `payout.paid`, `incident.declared`).
#[utoipa::path(post, path = "/v1/provider/{provider}/webhook-endpoints", tag = "provider",
    security(("session" = []), ("provider_key" = [])),
    params(("provider" = String, Path), ("Idempotency-Key" = String, Header, description = "16–64 url-safe characters")),
    request_body = NewEndpoint,
    responses((status = 201, body = CreatedEndpoint), (status = 403, body = Problem), (status = 409, body = Problem),
              (status = 422, body = Problem), (status = 503, body = Problem)))]
pub(crate) async fn provider_create(
    State(state): State<ApiState>,
    caller: ProviderCaller,
    Path(_p): Path<String>,
    key: IdempotencyKey,
    Body(body): Body<NewEndpoint>,
) -> Result<Response, Problem> {
    caller.require("provider.settings.write")?;
    caller.require_writable()?;
    let principal = caller.principal_id();
    state.inner.cfg.connectors_kek.as_ref().ok_or_else(no_kek)?;
    ever_ops_plugin_webhooks::endpoints::check_target(
        WebhookOwner::Provider(caller.provider_id),
        &body,
        &state.inner.cfg.webhooks_allow_hosts,
        &ever_ops_plugin_webhooks::HttpNet,
    )
    .await?;
    let mut tx = ever_ops_db::tenant_tx(&state.inner.app, &caller.scope).await?;
    let res = register(
        &state,
        &mut tx,
        WebhookOwner::Provider(caller.provider_id),
        caller.acting_user(),
        &principal,
        ActorKind::ProviderMember,
        Some("provider.settings.write"),
        &key,
        &format!("POST /v1/provider/{}/webhook-endpoints", caller.provider_id),
        &body,
        caller.request_id.as_deref(),
    )
    .await?;
    tx.commit().await?;
    Ok(res)
}

/// Disables a provider endpoint (`provider.settings.write`; idempotent).
#[utoipa::path(delete, path = "/v1/provider/{provider}/webhook-endpoints/{id}", tag = "provider",
    security(("session" = []), ("provider_key" = [])), params(("provider" = String, Path), ("id" = Uuid, Path)),
    responses((status = 204, description = "Disabled"), (status = 403, body = Problem), (status = 404, body = Problem)))]
pub(crate) async fn provider_disable(
    State(state): State<ApiState>,
    caller: ProviderCaller,
    Path((_p, id)): Path<(String, Uuid)>,
) -> Result<StatusCode, Problem> {
    caller.require("provider.settings.write")?;
    let mut tx = ever_ops_db::tenant_tx(&state.inner.app, &caller.scope).await?;
    let owner = WebhookOwner::Provider(caller.provider_id);
    let was = ever_ops_plugin_webhooks::endpoints::get(&mut tx, owner, id).await?;
    let endpoint = ever_ops_plugin_webhooks::endpoints::disable(&mut tx, owner, id).await?;
    if was.status == "active" {
        audit_endpoint(
            &mut tx,
            owner,
            ActorKind::ProviderMember,
            caller.principal_id(),
            Some("provider.settings.write"),
            "webhook_endpoint.disabled",
            &endpoint,
            caller.request_id.as_deref(),
        )
        .await?;
    }
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Sends the test event to one provider endpoint (`provider.settings.write`) → `202 {event_id}`.
#[utoipa::path(post, path = "/v1/provider/{provider}/webhook-endpoints/{id}/test", tag = "provider",
    security(("session" = []), ("provider_key" = [])), params(("provider" = String, Path), ("id" = Uuid, Path)),
    responses((status = 202, body = TestQueued), (status = 403, body = Problem), (status = 404, body = Problem),
              (status = 409, body = Problem), (status = 429, body = Problem)))]
pub(crate) async fn provider_test(
    State(state): State<ApiState>,
    caller: ProviderCaller,
    Path((_p, id)): Path<(String, Uuid)>,
) -> Result<Response, Problem> {
    caller.require("provider.settings.write")?;
    caller.require_writable()?;
    let mut tx = ever_ops_db::tenant_tx(&state.inner.app, &caller.scope).await?;
    let owner = WebhookOwner::Provider(caller.provider_id);
    let endpoint = ever_ops_plugin_webhooks::endpoints::get(&mut tx, owner, id).await?;
    let event_id = queue_test(&mut tx, owner, &endpoint).await?;
    tx.commit().await?;
    Ok((StatusCode::ACCEPTED, Json(TestQueued { event_id })).into_response())
}

/// A provider endpoint's newest 100 deliveries (`provider.settings.write`).
#[utoipa::path(get, path = "/v1/provider/{provider}/webhook-endpoints/{id}/deliveries", tag = "provider",
    security(("session" = []), ("provider_key" = [])), params(("provider" = String, Path), ("id" = Uuid, Path)),
    responses((status = 200, body = Page<Delivery>), (status = 403, body = Problem), (status = 404, body = Problem)))]
pub(crate) async fn provider_deliveries(
    State(state): State<ApiState>,
    caller: ProviderCaller,
    Path((_p, id)): Path<(String, Uuid)>,
) -> Result<Json<Page<Delivery>>, Problem> {
    caller.require("provider.settings.write")?;
    let mut tx = ever_ops_db::tenant_tx(&state.inner.app, &caller.scope).await?;
    let endpoint = ever_ops_plugin_webhooks::endpoints::get(
        &mut tx,
        WebhookOwner::Provider(caller.provider_id),
        id,
    )
    .await?;
    tx.commit().await?;
    let mut sys = state.inner.sys.acquire().await?;
    let items = ever_ops_plugin_webhooks::endpoints::deliveries(&mut sys, endpoint.id).await?;
    Ok(Json(Page::all(items)))
}

/// The operations of this module.
pub(crate) fn routes() -> OpenApiRouter<ApiState> {
    OpenApiRouter::new()
        .routes(routes!(client_list, client_create))
        .routes(routes!(client_disable))
        .routes(routes!(client_test))
        .routes(routes!(client_deliveries))
        .routes(routes!(provider_list, provider_create))
        .routes(routes!(provider_disable))
        .routes(routes!(provider_test))
        .routes(routes!(provider_deliveries))
}
