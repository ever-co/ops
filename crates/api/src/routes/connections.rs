// SPDX-License-Identifier: Apache-2.0
//! The customer's connections to its tools and their routes (api-spec §5.3; connector-gateway-spec §13), and the
//! staff's registry of the shared tool apps (connector-gateway-spec §0A.2, §14 `provider-apps`).
//!
//! - `GET /v1/client/orgs/{org}/connections` — any member (or key): the org's connections, never a credential.
//! - `POST /v1/client/orgs/{org}/connections/start` — an **owner in person**: `{tool, app_key}` → the tool's consent
//!   page with a single-use `state` (10 minutes, bound to this owner).
//! - `POST /v1/client/connections/complete` — the **same owner**: `{state, code}` → the connection (`201`), its
//!   credential sealed; a used, expired or another person's state is `422 state_invalid`; a workspace another
//!   organization already connected with this app is `409 workspace_connected`.
//! - `GET` / `PUT /v1/client/engagements/{id}/routes` — which instance may use which resource of which connection
//!   (`PUT` by an owner in person: the whole list; left out = deactivated).
//! - `GET` / `POST /v1/staff/gateway/apps` — `platform.settings.write`: register a shared app (`· Ever`) with its
//!   credentials (write-only).

use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use ever_ops_connector_api::tool::Tool;
use ever_ops_db::events::{ActorKind, Audit};
use ever_ops_domain_gateway::apps::{AppError, AppRegistration, AppView};
use ever_ops_domain_gateway::connections::{
    CompleteConnection, Connection, ConnectionError, ConnectionStarted, RouteSpec, Routes,
    StartConnection,
};
use serde_json::json;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;

use crate::ApiState;
use crate::caller::{ClientCaller, StaffCaller};
use crate::problem::Problem;
use crate::routes::{Body, Page};

impl From<ConnectionError> for Problem {
    fn from(e: ConnectionError) -> Self {
        match e {
            ConnectionError::NotFound => Self::not_found(),
            ConnectionError::Invalid(field, code, why) => Self::invalid(field, code, why),
            ConnectionError::StateInvalid => Self::new(
                StatusCode::UNPROCESSABLE_ENTITY,
                "state_invalid",
                "This connection was not started by you, was used already or has expired: start again",
            ),
            ConnectionError::ToolDisabled => Self::new(
                StatusCode::NOT_FOUND,
                "feature_disabled",
                "This tool is not enabled on this Ever Ops",
            ),
            ConnectionError::Refused(why) => Self::new(
                StatusCode::BAD_GATEWAY,
                "connection_failed",
                "The tool refused the connection",
            )
            .detail(why),
            ConnectionError::Unavailable(why) => Self::new(
                StatusCode::SERVICE_UNAVAILABLE,
                "upstream_unavailable",
                "The tool did not answer; try again",
            )
            .detail(why),
            ConnectionError::WorkspaceTaken => Self::new(
                StatusCode::CONFLICT,
                "workspace_connected",
                "This workspace is already connected to another organization on Ever Ops: it can belong to one \
                 organization at a time",
            ),
            ConnectionError::Db(e) => e.into(),
            ConnectionError::App(e) => e.into(),
        }
    }
}

impl From<AppError> for Problem {
    fn from(e: AppError) -> Self {
        match e {
            AppError::Invalid(field, why) => Self::invalid(field, "invalid", why),
            AppError::Secret(_) => Self::new(
                StatusCode::SERVICE_UNAVAILABLE,
                "not_configured",
                "The app's credentials do not open with this instance's connectors key",
            ),
            AppError::Db(e) => e.into(),
        }
    }
}

fn kek(state: &ApiState) -> Result<&ever_ops_auth::sealed::SealKey, Problem> {
    state.inner.cfg.connectors_kek.as_ref().ok_or_else(|| {
        Problem::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "not_configured",
            "This instance has no connectors key (EVER_OPS_CONNECTORS_KEK): tools cannot be connected",
        )
    })
}

/// Where a tool sends the owner back (the customer app's callback page).
fn redirect_uri(state: &ApiState, tool: Tool) -> String {
    format!(
        "{}/connections/callback/{}",
        state.inner.cfg.public_url.trim_end_matches('/'),
        tool.as_str()
    )
}

/// The organization's connections (any member; key: `engagements:read`).
#[utoipa::path(get, path = "/v1/client/orgs/{org}/connections", tag = "client",
    security(("session" = []), ("customer_key" = [])), params(("org" = Uuid, Path)),
    responses((status = 200, body = Page<Connection>), (status = 401, body = Problem), (status = 403, body = Problem),
              (status = 404, body = Problem)))]
pub(crate) async fn list(
    State(state): State<ApiState>,
    caller: ClientCaller,
    Path(org): Path<Uuid>,
) -> Result<Json<Page<Connection>>, Problem> {
    caller.require_key_scope("engagements:read")?;
    if caller.role_in(org).is_none() {
        return Err(Problem::not_found());
    }
    let mut tx = ever_ops_db::tenant_tx(&state.inner.app, &caller.scope).await?;
    let items = ever_ops_domain_gateway::connections::list(&mut tx, org).await?;
    tx.commit().await?;
    Ok(Json(Page::all(items)))
}

/// Starts a connection to a tool app (an owner in person): the tool's consent page and the single-use `state`.
#[utoipa::path(post, path = "/v1/client/orgs/{org}/connections/start", tag = "client",
    security(("session" = [])), params(("org" = Uuid, Path)),
    request_body = StartConnection,
    responses((status = 200, body = ConnectionStarted), (status = 401, body = Problem), (status = 403, body = Problem),
              (status = 404, body = Problem), (status = 422, body = Problem), (status = 503, body = Problem)))]
pub(crate) async fn start(
    State(state): State<ApiState>,
    caller: ClientCaller,
    Path(org): Path<Uuid>,
    Body(body): Body<StartConnection>,
) -> Result<Json<ConnectionStarted>, Problem> {
    let user = caller.require_owner(org)?.user_id;
    let kek = kek(&state)?;
    let tool = Tool::parse(&body.tool)
        .ok_or_else(|| Problem::invalid("tool", "enum_invalid", "not a tool"))?;
    let plugin = state.connectors().get(tool).cloned();
    let mut tx = state.inner.sys.begin().await?;
    let started = ever_ops_domain_gateway::connections::start(
        &mut tx,
        kek,
        plugin.as_deref(),
        org,
        user,
        &body,
        &redirect_uri(&state, tool),
    )
    .await?;
    ever_ops_db::events::audit(
        &mut tx,
        &Audit {
            org_id: Some(org),
            provider_id: None,
            actor_kind: ActorKind::User,
            actor_id: caller.principal_id(),
            scope: None,
            action: "connection.started",
            target_kind: "connection",
            target_id: body.app_key.clone(),
            before: None,
            after: Some(json!({ "tool": tool.as_str(), "app_key": body.app_key })),
            request_id: caller.request_id.as_deref(),
        },
    )
    .await?;
    tx.commit().await?;
    Ok(Json(started))
}

/// Completes a connection (the owner who started it): exchanges the tool's code, seals the credential.
#[utoipa::path(post, path = "/v1/client/connections/complete", tag = "client",
    security(("session" = [])),
    request_body = CompleteConnection,
    responses((status = 201, body = Connection), (status = 401, body = Problem), (status = 403, body = Problem),
              (status = 404, body = Problem), (status = 409, body = Problem), (status = 422, body = Problem),
              (status = 502, body = Problem), (status = 503, body = Problem)))]
pub(crate) async fn complete(
    State(state): State<ApiState>,
    caller: ClientCaller,
    Body(body): Body<CompleteConnection>,
) -> Result<(StatusCode, Json<Connection>), Problem> {
    let user = match &caller.cred {
        crate::caller::ClientCred::Session(ctx) => ctx.principal.user_id,
        crate::caller::ClientCred::Key(_) => return Err(Problem::key_not_allowed()),
    };
    if body.code.is_empty() || body.code.len() > 512 || body.state.len() > 128 {
        return Err(Problem::invalid("code", "invalid", "1–512 characters"));
    }
    let kek = kek(&state)?.clone();
    // the state is consumed before the tool is asked (single use, even if the exchange fails)
    let claimed = {
        let mut tx = state.inner.sys.begin().await?;
        let c =
            ever_ops_domain_gateway::connections::claim_state(&mut tx, user, &body.state).await?;
        tx.commit().await?;
        c
    };
    caller.require_owner(claimed.org)?;
    let plugin = state
        .connectors()
        .get(claimed.tool)
        .cloned()
        .ok_or(ConnectionError::ToolDisabled)?;
    let app = {
        let mut conn = state.inner.sys.acquire().await?;
        ever_ops_domain_gateway::apps::active(&mut conn, &kek, claimed.tool, &claimed.app_key)
            .await?
            .ok_or(ConnectionError::NotFound)?
    };
    let grant = plugin
        .exchange_code(&app.secrets, &body.code, &claimed.redirect_uri)
        .await
        .map_err(|e| match e {
            ever_ops_connector_api::plugin::ExecError::Retry { detail, .. } => {
                ConnectionError::Unavailable(detail)
            }
            other => ConnectionError::Refused(other.to_string()),
        })?;
    let mut tx = state.inner.sys.begin().await?;
    let connection =
        ever_ops_domain_gateway::connections::store_grant(&mut tx, &kek, &claimed, user, &grant)
            .await?;
    ever_ops_db::events::audit(
        &mut tx,
        &Audit {
            org_id: Some(claimed.org),
            provider_id: None,
            actor_kind: ActorKind::User,
            actor_id: caller.principal_id(),
            scope: None,
            action: "connection.created",
            target_kind: "connection",
            target_id: connection.id.to_string(),
            before: None,
            after: Some(json!({ "tool": connection.tool, "app_key": connection.app_key,
                                "workspace": connection.external_account_id, "scopes": connection.scopes })),
            request_id: caller.request_id.as_deref(),
        },
    )
    .await?;
    ever_ops_db::events::emit(
        &mut tx,
        &format!("org:{}", claimed.org),
        "connection.created",
        &json!({ "connection_id": connection.id, "tool": connection.tool }),
    )
    .await?;
    tx.commit().await?;
    Ok((StatusCode::CREATED, Json(connection)))
}

async fn engagement_org(
    state: &ApiState,
    caller: &ClientCaller,
    engagement: Uuid,
) -> Result<Uuid, Problem> {
    let mut tx = ever_ops_db::tenant_tx(&state.inner.app, &caller.scope).await?;
    let org: Option<Uuid> = sqlx::query_scalar(
        "SELECT org_id FROM engagements WHERE id = $1 AND org_id = ANY (app_org_ids())",
    )
    .bind(engagement)
    .fetch_optional(&mut *tx)
    .await?;
    tx.commit().await?;
    org.ok_or_else(Problem::not_found)
}

/// The engagement's routes (any member; key: `engagements:read`).
#[utoipa::path(get, path = "/v1/client/engagements/{id}/routes", tag = "client",
    security(("session" = []), ("customer_key" = [])), params(("id" = Uuid, Path)),
    responses((status = 200, body = Page<RouteSpec>), (status = 401, body = Problem), (status = 403, body = Problem),
              (status = 404, body = Problem)))]
pub(crate) async fn get_routes(
    State(state): State<ApiState>,
    caller: ClientCaller,
    Path(id): Path<Uuid>,
) -> Result<Json<Page<RouteSpec>>, Problem> {
    caller.require_key_scope("engagements:read")?;
    engagement_org(&state, &caller, id).await?;
    let mut tx = ever_ops_db::tenant_tx(&state.inner.app, &caller.scope).await?;
    let items = ever_ops_domain_gateway::connections::routes(&mut tx, id).await?;
    tx.commit().await?;
    Ok(Json(Page::all(items)))
}

/// Replaces the engagement's routes (an owner in person): which instance may use which resource of which connection.
#[utoipa::path(put, path = "/v1/client/engagements/{id}/routes", tag = "client",
    security(("session" = [])), params(("id" = Uuid, Path)),
    request_body = Routes,
    responses((status = 200, body = Page<RouteSpec>), (status = 401, body = Problem), (status = 403, body = Problem),
              (status = 404, body = Problem), (status = 422, body = Problem)))]
pub(crate) async fn put_routes(
    State(state): State<ApiState>,
    caller: ClientCaller,
    Path(id): Path<Uuid>,
    Body(body): Body<Routes>,
) -> Result<Json<Page<RouteSpec>>, Problem> {
    let org = engagement_org(&state, &caller, id).await?;
    caller.require_owner(org)?;
    let mut tx = state.inner.sys.begin().await?;
    let items = ever_ops_domain_gateway::connections::set_routes(&mut tx, org, id, &body).await?;
    ever_ops_db::events::audit(
        &mut tx,
        &Audit {
            org_id: Some(org),
            provider_id: None,
            actor_kind: ActorKind::User,
            actor_id: caller.principal_id(),
            scope: None,
            action: "engagement.routes",
            target_kind: "engagement",
            target_id: id.to_string(),
            before: None,
            after: Some(json!({ "routes": items.len() })),
            request_id: caller.request_id.as_deref(),
        },
    )
    .await?;
    tx.commit().await?;
    Ok(Json(Page::all(items)))
}

/// The tool apps (staff, `platform.settings.write`): never a credential, only whether one is held.
#[utoipa::path(get, path = "/v1/staff/gateway/apps", tag = "staff", security(("staff_session" = [])),
    responses((status = 200, body = Page<AppView>), (status = 401, body = Problem), (status = 403, body = Problem)))]
pub(crate) async fn staff_apps(
    State(state): State<ApiState>,
    caller: StaffCaller,
) -> Result<Json<Page<AppView>>, Problem> {
    caller.require("platform.settings.write")?;
    let mut sys = state.inner.sys.acquire().await?;
    Ok(Json(Page::all(
        ever_ops_domain_gateway::apps::list(&mut sys).await?,
    )))
}

/// Registers or updates a shared tool app (staff, `platform.settings.write`): its key, the agent it speaks for, the
/// name buyers see ("· Ever", never "Ever Ops") and its credentials (write-only, sealed).
#[utoipa::path(post, path = "/v1/staff/gateway/apps", tag = "staff", security(("staff_session" = [])),
    request_body = AppRegistration,
    responses((status = 200, body = AppView), (status = 401, body = Problem), (status = 403, body = Problem),
              (status = 422, body = Problem), (status = 503, body = Problem)))]
pub(crate) async fn staff_register_app(
    State(state): State<ApiState>,
    caller: StaffCaller,
    Body(body): Body<AppRegistration>,
) -> Result<Json<AppView>, Problem> {
    caller.require("platform.settings.write")?;
    let kek = kek(&state)?;
    let mut tx = state.inner.sys.begin().await?;
    let view = ever_ops_domain_gateway::apps::register(&mut tx, kek, &body).await?;
    ever_ops_db::events::audit(
        &mut tx,
        &Audit {
            org_id: None,
            provider_id: None,
            actor_kind: ActorKind::Staff,
            actor_id: caller.principal_id(),
            scope: Some("platform.settings.write"),
            action: "gateway.app.registered",
            target_kind: "provider_app",
            target_id: view.id.to_string(),
            before: None,
            after: Some(
                json!({ "tool": view.tool, "app_key": view.app_key, "agent": view.agent_slug,
                                "secrets_replaced": body.secrets.is_some() }),
            ),
            request_id: caller.request_id.as_deref(),
        },
    )
    .await?;
    tx.commit().await?;
    Ok(Json(view))
}

/// The operations of this module.
pub(crate) fn routes() -> OpenApiRouter<ApiState> {
    OpenApiRouter::new()
        .routes(routes!(list))
        .routes(routes!(start))
        .routes(routes!(complete))
        .routes(routes!(get_routes, put_routes))
        .routes(routes!(staff_apps, staff_register_app))
}
