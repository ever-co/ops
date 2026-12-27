// SPDX-License-Identifier: Apache-2.0
//! Engagements and instances on the three surfaces (api-spec §5.2, §5.2B, §5.6, §5A.4, §6.3, §6.4).
//!
//! - **Customer**: its engagements (any provider), gate settings (read), instances; the **direct
//!   door** `POST /v1/client/orgs/{org}/engagements` creates a `draft` on the provider's desk — no
//!   money in Ever Ops; a profile sold on Ever Now answers `409 buy_on_ever_now {buy_more_url}`.
//! - **Provider**: the engagements of its customers, their gate settings and instances.
//! - **Staff**: every provider's engagements (create on a provider's behalf, edit the booking,
//!   start), instance requests through Ever One (`202`, job `instance.provision`) and the staff
//!   instance DTO with its machine mirror.
//!
//! Customer and provider handlers run in their tenant transaction (RLS + explicit tenant keys);
//! staff handlers run on the system pool with explicit filters, audited.

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use ever_ops_db::events::{ActorKind, Audit};
use ever_ops_domain_engagements::staff::{StaffDraft, StaffPatch};
use ever_ops_domain_engagements::{
    DirectRequest, DoorAnswer, Engagement, EngagementError, EngagementFilter, GateSettings, Side,
};
use ever_ops_domain_instances::Instance;
use ever_ops_domain_instances::staff::{
    InstanceError, InstanceRequest, InstanceRequested, StaffFilter, StaffInstance,
};
use serde::Deserialize;
use utoipa::IntoParams;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;

use crate::ApiState;
use crate::caller::{ClientCaller, ProviderCaller, StaffCaller};
use crate::idempotency::{self, Claim, IdempotencyKey};
use crate::problem::Problem;
use crate::revision::IfMatch;
use crate::routes::{Body, Page};

impl From<EngagementError> for Problem {
    fn from(err: EngagementError) -> Self {
        match err {
            EngagementError::NotFound => Self::not_found(),
            EngagementError::Stale(rev) => Self::stale(&rev),
            EngagementError::Invalid(field, code, msg) => Self::invalid(field, code, msg),
            EngagementError::ProviderMismatch(msg) => Self::new(
                StatusCode::UNPROCESSABLE_ENTITY,
                "provider_mismatch",
                "An object of another provider",
            )
            .detail(msg),
            EngagementError::BuyOnEverNow(url) => Self::new(
                StatusCode::CONFLICT,
                "buy_on_ever_now",
                "This profile is sold on Ever Now: buy hours there",
            )
            .with("buy_more_url", url),
            EngagementError::TeamAtCapacity => Self::new(
                StatusCode::CONFLICT,
                "team_at_capacity",
                "The team runs as many engagements as it can take at once",
            ),
            EngagementError::InvalidState(msg) => {
                Self::new(StatusCode::CONFLICT, "invalid_state", "Not in this state").detail(msg)
            }
            EngagementError::WaiverRequired(current) => Self::new(
                StatusCode::CONFLICT,
                "waiver_required",
                "Accept the current waiver text for this gate mode",
            )
            .with(
                "current_version",
                current.map_or(serde_json::Value::Null, Into::into),
            ),
            EngagementError::ConsentRequired(current) => Self::new(
                StatusCode::CONFLICT,
                "consent_required",
                "Accept the current production-deploy consent text",
            )
            .with(
                "current_version",
                current.map_or(serde_json::Value::Null, Into::into),
            ),
            EngagementError::DeployNotEnabled => Self::new(
                StatusCode::FORBIDDEN,
                "deploy_not_enabled",
                "Deploys to this environment are not enabled on the engagement",
            ),
            EngagementError::ReauthRequired => Self::reauth_required(),
            EngagementError::TrustedListChanged(current) => Self::new(
                StatusCode::CONFLICT,
                "trusted_list_changed",
                "The provider's trusted list changed: read it again before you accept",
            )
            .with("current", current),
            EngagementError::NameTaken => Self::new(
                StatusCode::CONFLICT,
                "name_taken",
                "Another instance of the organization has this name",
            ),
            EngagementError::RateLimited => Self::new(
                StatusCode::TOO_MANY_REQUESTS,
                "rate_limited",
                "Too many proposals for this engagement today",
            ),
            EngagementError::Db(e) => Self::internal(&e),
        }
    }
}

impl From<InstanceError> for Problem {
    fn from(err: InstanceError) -> Self {
        match err {
            InstanceError::NotFound => Self::not_found(),
            InstanceError::Invalid(field, code, msg) => Self::invalid(field, code, msg),
            InstanceError::ProviderMismatch(msg) => Self::new(
                StatusCode::UNPROCESSABLE_ENTITY,
                "provider_mismatch",
                "An object of another provider",
            )
            .detail(msg),
            InstanceError::InvalidState(msg) => {
                Self::new(StatusCode::CONFLICT, "invalid_state", "Not in this state").detail(msg)
            }
            InstanceError::Db(e) => Self::internal(&e),
        }
    }
}

// ── customer ─────────────────────────────────────────────────────────────────────────────────────

/// The org's engagements, with every provider (`any` role; key: `engagements:read`).
#[utoipa::path(get, path = "/v1/client/orgs/{org}/engagements", tag = "client",
    security(("session" = []), ("customer_key" = [])), params(("org" = Uuid, Path), EngagementFilter),
    responses((status = 200, body = Page<Engagement>), (status = 401, body = Problem), (status = 403, body = Problem),
              (status = 404, body = Problem), (status = 422, body = Problem)))]
pub(crate) async fn client_engagements(
    State(state): State<ApiState>,
    caller: ClientCaller,
    Path(org): Path<Uuid>,
    Query(f): Query<EngagementFilter>,
) -> Result<Json<Page<Engagement>>, Problem> {
    if caller.role_in(org).is_none() {
        return Err(Problem::not_found());
    }
    caller.require_key_scope("engagements:read")?;
    let mut tx = ever_ops_db::tenant_tx(&state.inner.app, &caller.scope).await?;
    let items = ever_ops_domain_engagements::list(&mut tx, Side::Customer(org), &f).await?;
    tx.commit().await?;
    Ok(Json(Page::all(items)))
}

/// The direct door (owner, session; 🔁): asks a provider that integrates with Ever Ops directly for an
/// agent, a team or a person. Creates a `draft` engagement on the provider's desk — **no money in
/// Ever Ops**; a profile sold on Ever Now answers `409 buy_on_ever_now {buy_more_url}`.
#[utoipa::path(post, path = "/v1/client/orgs/{org}/engagements", tag = "client", security(("session" = [])),
    params(("org" = Uuid, Path), ("Idempotency-Key" = String, Header, description = "16–64 url-safe characters")),
    request_body = DirectRequest,
    responses((status = 202, body = DoorAnswer), (status = 401, body = Problem), (status = 403, body = Problem),
              (status = 404, body = Problem), (status = 409, body = Problem), (status = 422, body = Problem)))]
pub(crate) async fn request_engagement(
    State(state): State<ApiState>,
    caller: ClientCaller,
    Path(org): Path<Uuid>,
    key: IdempotencyKey,
    Body(body): Body<DirectRequest>,
) -> Result<Response, Problem> {
    caller.require_owner(org)?;
    let principal = caller.principal_id();
    let mut tx = ever_ops_db::tenant_tx(&state.inner.app, &caller.scope).await?;
    let op = format!("POST /v1/client/orgs/{org}/engagements");
    if let Claim::Replay(res) = idempotency::claim(&mut tx, &principal, &key, &op, &body).await? {
        return Ok(res);
    }
    let (answer, provider_id) =
        ever_ops_domain_engagements::request_direct(&mut tx, &state.inner.sys, org, &body).await?;
    let after = serde_json::json!({ "engagement_id": answer.engagement_id, "code": answer.code,
        "kind": answer.kind, "provider": body.provider, "requested": { "agent": body.agent, "team": body.team,
        "person": body.person, "hours": body.hours }, "via": "direct_door" });
    ever_ops_db::events::audit(
        &mut tx,
        &Audit {
            org_id: Some(org),
            provider_id: Some(provider_id),
            actor_kind: ActorKind::User,
            actor_id: principal.clone(),
            scope: None,
            action: "engagement.requested",
            target_kind: "engagement",
            target_id: answer.engagement_id.to_string(),
            before: None,
            after: Some(after.clone()),
            request_id: caller.request_id.as_deref(),
        },
    )
    .await?;
    ever_ops_db::events::emit(
        &mut tx,
        &format!("org:{org}"),
        "engagement.requested",
        &after,
    )
    .await?;
    // The draft lands on the provider's desk.
    ever_ops_db::events::emit(
        &mut tx,
        &format!("provider:{provider_id}"),
        "engagement.requested",
        &after,
    )
    .await?;
    ever_ops_db::events::webhook(
        &mut tx,
        ever_ops_db::events::WebhookOwner::Provider(provider_id),
        Some(provider_id),
        "engagement.created",
        &serde_json::json!({ "engagement_id": answer.engagement_id, "code": answer.code, "kind": answer.kind,
            "state": answer.state, "via": "direct_door" }),
    )
    .await?;
    idempotency::store(&mut tx, &principal, &key, StatusCode::ACCEPTED, &answer).await?;
    tx.commit().await?;
    Ok((StatusCode::ACCEPTED, Json(answer)).into_response())
}

/// One engagement of the caller's orgs, with its instances (`404` for any other).
#[utoipa::path(get, path = "/v1/client/engagements/{id}", tag = "client",
    security(("session" = []), ("customer_key" = [])), params(("id" = Uuid, Path)),
    responses((status = 200, body = Engagement), (status = 401, body = Problem), (status = 403, body = Problem),
              (status = 404, body = Problem)))]
pub(crate) async fn client_engagement(
    State(state): State<ApiState>,
    caller: ClientCaller,
    Path(id): Path<Uuid>,
) -> Result<Json<Engagement>, Problem> {
    caller.require_key_scope("engagements:read")?;
    let mut tx = ever_ops_db::tenant_tx(&state.inner.app, &caller.scope).await?;
    let org = ever_ops_domain_engagements::org_of(&mut tx, id).await?;
    if caller.role_in(org).is_none() {
        return Err(Problem::not_found());
    }
    let e = ever_ops_domain_engagements::get(&mut tx, Side::Customer(org), id).await?;
    tx.commit().await?;
    Ok(Json(e))
}

/// The engagement's gate settings (read; the owner changes them with `PUT …/gate`).
#[utoipa::path(get, path = "/v1/client/engagements/{id}/gate", tag = "client",
    security(("session" = []), ("customer_key" = [])), params(("id" = Uuid, Path)),
    responses((status = 200, body = GateSettings), (status = 401, body = Problem), (status = 403, body = Problem),
              (status = 404, body = Problem)))]
pub(crate) async fn client_gate(
    State(state): State<ApiState>,
    caller: ClientCaller,
    Path(id): Path<Uuid>,
) -> Result<Json<GateSettings>, Problem> {
    caller.require_key_scope("engagements:read")?;
    let mut tx = ever_ops_db::tenant_tx(&state.inner.app, &caller.scope).await?;
    let org = ever_ops_domain_engagements::org_of(&mut tx, id).await?;
    if caller.role_in(org).is_none() {
        return Err(Problem::not_found());
    }
    let g = ever_ops_domain_engagements::gate(&mut tx, Some(Side::Customer(org)), id).await?;
    tx.commit().await?;
    Ok(Json(g))
}

/// `?engagement=`.
#[derive(Debug, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub(crate) struct InstanceQuery {
    /// One engagement.
    engagement: Option<Uuid>,
}

/// The org's instances (client DTO: no machine, runtime or model data; key: `instances:read`).
#[utoipa::path(get, path = "/v1/client/orgs/{org}/instances", tag = "client",
    security(("session" = []), ("customer_key" = [])), params(("org" = Uuid, Path), InstanceQuery),
    responses((status = 200, body = Page<Instance>), (status = 401, body = Problem), (status = 403, body = Problem),
              (status = 404, body = Problem)))]
pub(crate) async fn client_instances(
    State(state): State<ApiState>,
    caller: ClientCaller,
    Path(org): Path<Uuid>,
    Query(q): Query<InstanceQuery>,
) -> Result<Json<Page<Instance>>, Problem> {
    if caller.role_in(org).is_none() {
        return Err(Problem::not_found());
    }
    caller.require_key_scope("instances:read")?;
    let mut tx = ever_ops_db::tenant_tx(&state.inner.app, &caller.scope).await?;
    let items = ever_ops_domain_instances::list(&mut tx, Side::Customer(org), q.engagement).await?;
    tx.commit().await?;
    Ok(Json(Page::all(items)))
}

/// One instance of the caller's orgs (`404` for any other).
#[utoipa::path(get, path = "/v1/client/instances/{id}", tag = "client",
    security(("session" = []), ("customer_key" = [])), params(("id" = Uuid, Path)),
    responses((status = 200, body = Instance), (status = 401, body = Problem), (status = 403, body = Problem),
              (status = 404, body = Problem)))]
pub(crate) async fn client_instance(
    State(state): State<ApiState>,
    caller: ClientCaller,
    Path(id): Path<Uuid>,
) -> Result<Json<Instance>, Problem> {
    caller.require_key_scope("instances:read")?;
    let mut tx = ever_ops_db::tenant_tx(&state.inner.app, &caller.scope).await?;
    let found = ever_ops_domain_instances::get_for_customer(&mut tx, id).await?;
    tx.commit().await?;
    let i = found.ok_or_else(Problem::not_found)?;
    Ok(Json(i))
}

// ── provider ─────────────────────────────────────────────────────────────────────────────────────

/// The engagements of the provider's customers (`provider.engagements.read`).
#[utoipa::path(get, path = "/v1/provider/{provider}/engagements", tag = "provider",
    security(("session" = []), ("provider_key" = [])), params(("provider" = String, Path), EngagementFilter),
    responses((status = 200, body = Page<Engagement>), (status = 403, body = Problem), (status = 422, body = Problem)))]
pub(crate) async fn provider_engagements(
    State(state): State<ApiState>,
    caller: ProviderCaller,
    Query(f): Query<EngagementFilter>,
) -> Result<Json<Page<Engagement>>, Problem> {
    caller.require("provider.engagements.read")?;
    let mut tx = ever_ops_db::tenant_tx(&state.inner.app, &caller.scope).await?;
    let items =
        ever_ops_domain_engagements::list(&mut tx, Side::Provider(caller.provider_id), &f).await?;
    tx.commit().await?;
    Ok(Json(Page::all(items)))
}

/// One engagement of the provider's customers, with its instances.
#[utoipa::path(get, path = "/v1/provider/{provider}/engagements/{id}", tag = "provider",
    security(("session" = []), ("provider_key" = [])), params(("provider" = String, Path), ("id" = Uuid, Path)),
    responses((status = 200, body = Engagement), (status = 403, body = Problem), (status = 404, body = Problem)))]
pub(crate) async fn provider_engagement(
    State(state): State<ApiState>,
    caller: ProviderCaller,
    Path((_p, id)): Path<(String, Uuid)>,
) -> Result<Json<Engagement>, Problem> {
    caller.require("provider.engagements.read")?;
    let mut tx = ever_ops_db::tenant_tx(&state.inner.app, &caller.scope).await?;
    let e =
        ever_ops_domain_engagements::get(&mut tx, Side::Provider(caller.provider_id), id).await?;
    tx.commit().await?;
    Ok(Json(e))
}

/// The engagement's gate settings (read; trusted kinds are proposed through the
/// `PUT …/trusted-actions`).
#[utoipa::path(get, path = "/v1/provider/{provider}/engagements/{id}/gate", tag = "provider",
    security(("session" = []), ("provider_key" = [])), params(("provider" = String, Path), ("id" = Uuid, Path)),
    responses((status = 200, body = GateSettings), (status = 403, body = Problem), (status = 404, body = Problem)))]
pub(crate) async fn provider_gate(
    State(state): State<ApiState>,
    caller: ProviderCaller,
    Path((_p, id)): Path<(String, Uuid)>,
) -> Result<Json<GateSettings>, Problem> {
    caller.require("provider.engagements.read")?;
    let mut tx = ever_ops_db::tenant_tx(&state.inner.app, &caller.scope).await?;
    let g =
        ever_ops_domain_engagements::gate(&mut tx, Some(Side::Provider(caller.provider_id)), id)
            .await?;
    tx.commit().await?;
    Ok(Json(g))
}

// ── staff ────────────────────────────────────────────────────────────────────────────────────────

/// Every provider's engagements (`platform.engagements.write`).
#[utoipa::path(get, path = "/v1/staff/engagements", tag = "staff", security(("staff_session" = [])),
    params(EngagementFilter),
    responses((status = 200, body = Page<Engagement>), (status = 401, body = Problem), (status = 403, body = Problem),
              (status = 422, body = Problem)))]
pub(crate) async fn staff_engagements(
    State(state): State<ApiState>,
    caller: StaffCaller,
    Query(f): Query<EngagementFilter>,
) -> Result<Json<Page<Engagement>>, Problem> {
    caller.require("platform.engagements.write")?;
    let mut sys = state.inner.sys.acquire().await?;
    let items = ever_ops_domain_engagements::staff::list(&mut sys, &f).await?;
    Ok(Json(Page::all(items)))
}

async fn staff_record(
    tx: &mut sqlx::PgConnection,
    caller: &StaffCaller,
    scope: &'static str,
    action: &'static str,
    e: &Engagement,
    before: Option<serde_json::Value>,
) -> Result<(), Problem> {
    let after = serde_json::json!({ "engagement_id": e.id, "code": e.code, "kind": e.kind, "state": e.state,
        "channel": e.channel, "provider": e.provider.slug, "starts_at": e.starts_at.map(|t| t.to_string()) });
    let (org, provider): (Uuid, Uuid) = sqlx::query_as(
        "/* tenancy: staff — the engagement's own keys for the audit row */ \
         SELECT org_id, provider_id FROM engagements WHERE id = $1",
    )
    .bind(e.id)
    .fetch_one(&mut *tx)
    .await?;
    ever_ops_db::events::audit(
        tx,
        &Audit {
            org_id: Some(org),
            provider_id: Some(provider),
            actor_kind: ActorKind::Staff,
            actor_id: caller.principal_id(),
            scope: Some(scope),
            action,
            target_kind: "engagement",
            target_id: e.id.to_string(),
            before,
            after: Some(after.clone()),
            request_id: caller.request_id.as_deref(),
        },
    )
    .await?;
    ever_ops_db::events::emit(tx, &format!("org:{org}"), action, &after).await?;
    ever_ops_db::events::emit(tx, &format!("provider:{provider}"), action, &after).await?;
    Ok(())
}

/// Creates an engagement on a provider's behalf (`platform.engagements.write`; 🔁). No money:
/// prices and purchases are Ever Now's.
#[utoipa::path(post, path = "/v1/staff/engagements", tag = "staff", security(("staff_session" = [])),
    params(("Idempotency-Key" = String, Header, description = "16–64 url-safe characters")),
    request_body = StaffDraft,
    responses((status = 201, body = Engagement), (status = 401, body = Problem), (status = 403, body = Problem),
              (status = 409, body = Problem), (status = 422, body = Problem)))]
pub(crate) async fn staff_create_engagement(
    State(state): State<ApiState>,
    caller: StaffCaller,
    key: IdempotencyKey,
    Body(body): Body<StaffDraft>,
) -> Result<Response, Problem> {
    caller.require("platform.engagements.write")?;
    let principal = caller.principal_id();
    let mut tx = state.inner.sys.begin().await?;
    if let Claim::Replay(res) = idempotency::claim(
        &mut tx,
        &principal,
        &key,
        "POST /v1/staff/engagements",
        &body,
    )
    .await?
    {
        return Ok(res);
    }
    let e = ever_ops_domain_engagements::staff::create(&mut tx, &body).await?;
    staff_record(
        &mut tx,
        &caller,
        "platform.engagements.write",
        "engagement.created",
        &e,
        None,
    )
    .await?;
    idempotency::store(&mut tx, &principal, &key, StatusCode::CREATED, &e).await?;
    tx.commit().await?;
    Ok((StatusCode::CREATED, Json(e)).into_response())
}

/// One engagement with its instances (staff).
#[utoipa::path(get, path = "/v1/staff/engagements/{id}", tag = "staff", security(("staff_session" = [])),
    params(("id" = Uuid, Path)),
    responses((status = 200, body = Engagement), (status = 401, body = Problem), (status = 403, body = Problem),
              (status = 404, body = Problem)))]
pub(crate) async fn staff_engagement(
    State(state): State<ApiState>,
    caller: StaffCaller,
    Path(id): Path<Uuid>,
) -> Result<Json<Engagement>, Problem> {
    caller.require("platform.engagements.write")?;
    let mut sys = state.inner.sys.acquire().await?;
    let e = ever_ops_domain_engagements::staff::get(&mut sys, id).await?;
    Ok(Json(e))
}

/// Edits the booking, the lead operator, the outside contract, or starts the engagement
/// (`draft → trial | active`, `trial → active`); `If-Match` required.
#[utoipa::path(patch, path = "/v1/staff/engagements/{id}", tag = "staff", security(("staff_session" = [])),
    params(("id" = Uuid, Path), ("If-Match" = String, Header, description = "the engagement's `rev`")),
    request_body = StaffPatch,
    responses((status = 200, body = Engagement), (status = 401, body = Problem), (status = 403, body = Problem),
              (status = 404, body = Problem), (status = 409, body = Problem), (status = 422, body = Problem),
              (status = 428, body = Problem)))]
pub(crate) async fn staff_patch_engagement(
    State(state): State<ApiState>,
    caller: StaffCaller,
    Path(id): Path<Uuid>,
    if_match: IfMatch,
    Body(body): Body<StaffPatch>,
) -> Result<Json<Engagement>, Problem> {
    caller.require("platform.engagements.write")?;
    let mut tx = state.inner.sys.begin().await?;
    let (before, after) =
        ever_ops_domain_engagements::staff::patch(&mut tx, id, &if_match.0, &body).await?;
    let before = serde_json::json!({ "state": before.state, "starts_at": before.starts_at.map(|t| t.to_string()) });
    staff_record(
        &mut tx,
        &caller,
        "platform.engagements.write",
        "engagement.updated",
        &after,
        Some(before),
    )
    .await?;
    tx.commit().await.map_err(commit_refusal)?;
    Ok(Json(after))
}

/// A deferred guard (team concurrency, gate waiver) refuses at `COMMIT`: `409`, not `500`.
pub(crate) fn commit_refusal(e: sqlx::Error) -> Problem {
    if let sqlx::Error::Database(db) = &e
        && db.code().as_deref() == Some("P0001")
    {
        return Problem::new(StatusCode::CONFLICT, "invalid_state", "Not in this state")
            .detail(db.message().to_owned());
    }
    Problem::from(e)
}

/// The engagement's gate settings (read-only for staff: the customer owns them).
#[utoipa::path(get, path = "/v1/staff/engagements/{id}/gate", tag = "staff", security(("staff_session" = [])),
    params(("id" = Uuid, Path)),
    responses((status = 200, body = GateSettings), (status = 401, body = Problem), (status = 403, body = Problem),
              (status = 404, body = Problem)))]
pub(crate) async fn staff_gate(
    State(state): State<ApiState>,
    caller: StaffCaller,
    Path(id): Path<Uuid>,
) -> Result<Json<GateSettings>, Problem> {
    caller.require("platform.engagements.write")?;
    let mut sys = state.inner.sys.acquire().await?;
    let g = ever_ops_domain_engagements::gate(&mut sys, None, id).await?;
    Ok(Json(g))
}

fn require_provisioning_read(caller: &StaffCaller) -> Result<(), Problem> {
    caller
        .require("platform.provisioning.run")
        .or_else(|_| caller.require("platform.console.operate"))
}

/// Every provider's instances with their machine mirror and provisioning job
/// (`platform.provisioning.run` or `platform.console.operate`).
#[utoipa::path(get, path = "/v1/staff/instances", tag = "staff", security(("staff_session" = [])),
    params(StaffFilter),
    responses((status = 200, body = Page<StaffInstance>), (status = 401, body = Problem), (status = 403, body = Problem)))]
pub(crate) async fn staff_instances(
    State(state): State<ApiState>,
    caller: StaffCaller,
    Query(f): Query<StaffFilter>,
) -> Result<Json<Page<StaffInstance>>, Problem> {
    require_provisioning_read(&caller)?;
    let mut sys = state.inner.sys.acquire().await?;
    let items = ever_ops_domain_instances::staff::list(&mut sys, &f).await?;
    Ok(Json(Page::all(items)))
}

/// Requests an instance for an engagement (`platform.provisioning.run`; 🔁): `202 requested`; the
/// job `instance.provision` asks Ever One for the machine (api-spec §8A).
#[utoipa::path(post, path = "/v1/staff/instances", tag = "staff", security(("staff_session" = [])),
    params(("Idempotency-Key" = String, Header, description = "16–64 url-safe characters")),
    request_body = InstanceRequest,
    responses((status = 202, body = InstanceRequested), (status = 401, body = Problem), (status = 403, body = Problem),
              (status = 404, body = Problem), (status = 409, body = Problem), (status = 422, body = Problem)))]
pub(crate) async fn staff_request_instance(
    State(state): State<ApiState>,
    caller: StaffCaller,
    key: IdempotencyKey,
    Body(body): Body<InstanceRequest>,
) -> Result<Response, Problem> {
    caller.require("platform.provisioning.run")?;
    let principal = caller.principal_id();
    let staff_user = caller.ctx.principal.user_id;
    let mut tx = state.inner.sys.begin().await?;
    if let Claim::Replay(res) =
        idempotency::claim(&mut tx, &principal, &key, "POST /v1/staff/instances", &body).await?
    {
        return Ok(res);
    }
    let r = ever_ops_domain_instances::staff::request(&mut tx, staff_user, &body).await?;
    let after = serde_json::json!({ "instance_id": r.requested.instance_id, "engagement_id": body.engagement_id,
        "agent": body.agent_slug, "state": "requested", "job_id": r.requested.job_id });
    ever_ops_db::events::audit(
        &mut tx,
        &Audit {
            org_id: Some(r.org_id),
            provider_id: Some(r.provider_id),
            actor_kind: ActorKind::Staff,
            actor_id: principal.clone(),
            scope: Some("platform.provisioning.run"),
            action: "instance.requested",
            target_kind: "instance",
            target_id: r.requested.instance_id.to_string(),
            before: None,
            after: Some(after.clone()),
            request_id: caller.request_id.as_deref(),
        },
    )
    .await?;
    ever_ops_db::events::emit(
        &mut tx,
        &format!("org:{}", r.org_id),
        "instance.requested",
        &after,
    )
    .await?;
    ever_ops_db::events::emit(
        &mut tx,
        &format!("provider:{}", r.provider_id),
        "instance.requested",
        &after,
    )
    .await?;
    idempotency::store(
        &mut tx,
        &principal,
        &key,
        StatusCode::ACCEPTED,
        &r.requested,
    )
    .await?;
    tx.commit().await?;
    Ok((StatusCode::ACCEPTED, Json(r.requested)).into_response())
}

/// Resumes the provisioning of a `requested` instance (`platform.provisioning.run`; 🔁): a parked
/// `instance.provision` (Ever One refused the caller — certificate, registration — now fixed) is
/// due again; a queued one is left as it is.
#[utoipa::path(post, path = "/v1/staff/instances/{id}/retry-step", tag = "staff", security(("staff_session" = [])),
    params(("id" = Uuid, Path), ("Idempotency-Key" = String, Header, description = "16–64 url-safe characters")),
    responses((status = 202, body = InstanceRequested), (status = 401, body = Problem), (status = 403, body = Problem),
              (status = 404, body = Problem), (status = 409, body = Problem)))]
pub(crate) async fn staff_retry_instance(
    State(state): State<ApiState>,
    caller: StaffCaller,
    Path(id): Path<Uuid>,
    key: IdempotencyKey,
) -> Result<Response, Problem> {
    caller.require("platform.provisioning.run")?;
    let principal = caller.principal_id();
    let mut tx = state.inner.sys.begin().await?;
    let op = format!("POST /v1/staff/instances/{id}/retry-step");
    if let Claim::Replay(res) =
        idempotency::claim(&mut tx, &principal, &key, &op, &serde_json::json!({})).await?
    {
        return Ok(res);
    }
    let r = ever_ops_domain_instances::staff::retry_step(&mut tx, id).await?;
    let after = serde_json::json!({ "instance_id": id, "job_id": r.requested.job_id });
    ever_ops_db::events::audit(
        &mut tx,
        &Audit {
            org_id: Some(r.org_id),
            provider_id: Some(r.provider_id),
            actor_kind: ActorKind::Staff,
            actor_id: principal.clone(),
            scope: Some("platform.provisioning.run"),
            action: "instance.retry_step",
            target_kind: "instance",
            target_id: id.to_string(),
            before: None,
            after: Some(after),
            request_id: caller.request_id.as_deref(),
        },
    )
    .await?;
    idempotency::store(
        &mut tx,
        &principal,
        &key,
        StatusCode::ACCEPTED,
        &r.requested,
    )
    .await?;
    tx.commit().await?;
    Ok((StatusCode::ACCEPTED, Json(r.requested)).into_response())
}

/// One instance (staff DTO: provider, machine mirror, provisioning job).
#[utoipa::path(get, path = "/v1/staff/instances/{id}", tag = "staff", security(("staff_session" = [])),
    params(("id" = Uuid, Path)),
    responses((status = 200, body = StaffInstance), (status = 401, body = Problem), (status = 403, body = Problem),
              (status = 404, body = Problem)))]
pub(crate) async fn staff_instance(
    State(state): State<ApiState>,
    caller: StaffCaller,
    Path(id): Path<Uuid>,
) -> Result<Json<StaffInstance>, Problem> {
    require_provisioning_read(&caller)?;
    let mut sys = state.inner.sys.acquire().await?;
    let i = ever_ops_domain_instances::staff::get(&mut sys, id)
        .await?
        .ok_or_else(Problem::not_found)?;
    Ok(Json(i))
}

/// The operations of this module.
pub(crate) fn routes() -> OpenApiRouter<ApiState> {
    OpenApiRouter::new()
        .routes(routes!(client_engagements, request_engagement))
        .routes(routes!(client_engagement))
        // `GET …/gate` is routed with its `PUT` in `routes::gate`.
        .routes(routes!(client_instances))
        // `GET /v1/client/instances/{id}` is routed with its `PATCH` in `routes::lifecycle`.
        .routes(routes!(provider_engagements))
        .routes(routes!(provider_engagement))
        .routes(routes!(provider_gate))
        .routes(routes!(staff_engagements, staff_create_engagement))
        .routes(routes!(staff_engagement, staff_patch_engagement))
        .routes(routes!(staff_gate))
        .routes(routes!(staff_instances, staff_request_instance))
        .routes(routes!(staff_instance))
        .routes(routes!(staff_retry_instance))
}
