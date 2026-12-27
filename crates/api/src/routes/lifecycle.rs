// SPDX-License-Identifier: Apache-2.0
//! An engagement's lifecycle (api-spec §6.3 suspend / resume / end, §5A.4 end-request, §5.2 instance
//! pause / resume / rename). Staff hold the kill switch (`platform.engagements.suspend`; ending needs a factor
//! presented in the last 5 minutes); the provider asks staff to end; the customer pauses, resumes and renames
//! its instances. Every change records the instance's state transition, queues the runtime's
//! `instance.command` and writes the audit row both parties see.

use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use ever_ops_db::events::{ActorKind, Audit, WebhookOwner};
use ever_ops_domain_engagements::lifecycle::{
    self, ClientReason, EndRequest, InstanceState, LifecycleAnswer, Rename, ResumeRefusal,
    StaffReason,
};
use serde::Serialize;
use serde_json::json;
use utoipa::ToSchema;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;

use crate::ApiState;
use crate::caller::{ClientCaller, ClientCred, ProviderCaller, StaffCaller};
use crate::idempotency::{self, Claim, IdempotencyKey};
use crate::problem::Problem;
use crate::routes::Body;
use crate::routes::engagements::commit_refusal;

#[allow(clippy::too_many_arguments)]
async fn record(
    tx: &mut sqlx::PgConnection,
    org: Uuid,
    provider: Uuid,
    actor_kind: ActorKind,
    actor_id: String,
    scope: Option<&str>,
    action: &str,
    target_kind: &str,
    target: Uuid,
    after: &serde_json::Value,
    request_id: Option<&str>,
) -> Result<(), Problem> {
    ever_ops_db::events::audit(
        tx,
        &Audit {
            org_id: Some(org),
            provider_id: Some(provider),
            actor_kind,
            actor_id,
            scope,
            action,
            target_kind,
            target_id: target.to_string(),
            before: None,
            after: Some(after.clone()),
            request_id,
        },
    )
    .await?;
    ever_ops_db::events::emit(tx, &format!("org:{org}"), action, after).await?;
    ever_ops_db::events::emit(tx, &format!("provider:{provider}"), action, after).await?;
    Ok(())
}

// ── staff ────────────────────────────────────────────────────────────────────────────────────────

async fn staff_command(
    state: &ApiState,
    caller: &StaffCaller,
    id: Uuid,
    key: &IdempotencyKey,
    verb: &str,
    body: &StaffReason,
) -> Result<Response, Problem> {
    // The kill switch (suspend / resume) is also `platform.kill_switch`'s (§1.3.1); ending is
    // `platform.engagements.suspend`'s with a fresh factor.
    match verb {
        "end" => {
            caller.require("platform.engagements.suspend")?;
            caller.require_fresh_factor()?;
        }
        _ => caller
            .require("platform.engagements.suspend")
            .or_else(|_| caller.require("platform.kill_switch"))?,
    }
    let principal = caller.principal_id();
    let mut tx = state.inner.sys.begin().await?;
    let op = format!("POST /v1/staff/engagements/{id}/{verb}");
    if let Claim::Replay(res) = idempotency::claim(&mut tx, &principal, key, &op, body).await? {
        return Ok(res);
    }
    let (answer, org, provider) = match verb {
        "suspend" => lifecycle::suspend(&mut tx, id, &principal, &body.reason).await?,
        "resume" => lifecycle::resume(&mut tx, id, &principal, &body.reason).await?,
        _ => lifecycle::end(&mut tx, id, &principal, &body.reason).await?,
    };
    let action = match verb {
        "suspend" => "engagement.suspended",
        "resume" => "engagement.resumed",
        _ => "engagement.ended",
    };
    let after = json!({ "engagement_id": id, "state": answer.state, "reason": body.reason.trim(),
        "instances": answer.instances });
    record(
        &mut tx,
        org,
        provider,
        ActorKind::Staff,
        principal.clone(),
        Some("platform.engagements.suspend"),
        action,
        "engagement",
        id,
        &after,
        caller.request_id.as_deref(),
    )
    .await?;
    ever_ops_db::events::webhook(
        &mut tx,
        WebhookOwner::Provider(provider),
        Some(provider),
        "engagement.state_changed",
        &json!({ "engagement_id": id, "state": answer.state, "by": "staff" }),
    )
    .await?;
    // Each instance's new state for the customer's and the provider's live views (and the customer's webhook).
    for i in &answer.instances {
        ever_ops_db::events::webhook(
            &mut tx,
            WebhookOwner::Org(org),
            Some(provider),
            "instance.state_changed",
            &json!({ "instance_id": i.instance_id, "state": i.state, "by": "staff", "engagement_id": id }),
        )
        .await?;
        let data = json!({ "instance_id": i.instance_id, "state": i.state, "by": "staff", "engagement_id": id });
        ever_ops_db::events::emit(
            &mut tx,
            &format!("org:{org}:instances"),
            "instance.state",
            &data,
        )
        .await?;
        ever_ops_db::events::emit(
            &mut tx,
            &format!("provider:{provider}"),
            "instance.state",
            &data,
        )
        .await?;
    }
    idempotency::store(&mut tx, &principal, key, StatusCode::OK, &answer).await?;
    tx.commit().await.map_err(commit_refusal)?;
    Ok((StatusCode::OK, Json(answer)).into_response())
}

/// Suspends an engagement — every live instance `suspended` (the per-customer kill switch;
/// `platform.engagements.suspend`; 🔁).
#[utoipa::path(post, path = "/v1/staff/engagements/{id}/suspend", tag = "staff", security(("staff_session" = [])),
    params(("id" = Uuid, Path), ("Idempotency-Key" = String, Header, description = "16–64 url-safe characters")),
    request_body = StaffReason,
    responses((status = 200, body = LifecycleAnswer), (status = 401, body = Problem), (status = 403, body = Problem),
              (status = 404, body = Problem), (status = 409, body = Problem), (status = 422, body = Problem)))]
pub(crate) async fn staff_suspend(
    State(state): State<ApiState>,
    caller: StaffCaller,
    Path(id): Path<Uuid>,
    key: IdempotencyKey,
    Body(body): Body<StaffReason>,
) -> Result<Response, Problem> {
    staff_command(&state, &caller, id, &key, "suspend", &body).await
}

/// Resumes an engagement staff suspended (`platform.engagements.suspend`; 🔁).
#[utoipa::path(post, path = "/v1/staff/engagements/{id}/resume", tag = "staff", security(("staff_session" = [])),
    params(("id" = Uuid, Path), ("Idempotency-Key" = String, Header, description = "16–64 url-safe characters")),
    request_body = StaffReason,
    responses((status = 200, body = LifecycleAnswer), (status = 401, body = Problem), (status = 403, body = Problem),
              (status = 404, body = Problem), (status = 409, body = Problem), (status = 422, body = Problem)))]
pub(crate) async fn staff_resume(
    State(state): State<ApiState>,
    caller: StaffCaller,
    Path(id): Path<Uuid>,
    key: IdempotencyKey,
    Body(body): Body<StaffReason>,
) -> Result<Response, Problem> {
    staff_command(&state, &caller, id, &key, "resume", &body).await
}

/// Ends an engagement (`platform.engagements.suspend` with a factor presented in the last 5 minutes; 🔁):
/// instances → `archiving`, the retention clock starts, the job `engagement.offboard` (export → verify →
/// destroy) is queued. Nothing is deleted.
#[utoipa::path(post, path = "/v1/staff/engagements/{id}/end", tag = "staff", security(("staff_session" = [])),
    params(("id" = Uuid, Path), ("Idempotency-Key" = String, Header, description = "16–64 url-safe characters")),
    request_body = StaffReason,
    responses((status = 200, body = LifecycleAnswer), (status = 401, body = Problem), (status = 403, body = Problem),
              (status = 404, body = Problem), (status = 409, body = Problem), (status = 422, body = Problem)))]
pub(crate) async fn staff_end(
    State(state): State<ApiState>,
    caller: StaffCaller,
    Path(id): Path<Uuid>,
    key: IdempotencyKey,
    Body(body): Body<StaffReason>,
) -> Result<Response, Problem> {
    staff_command(&state, &caller, id, &key, "end", &body).await
}

// ── provider ─────────────────────────────────────────────────────────────────────────────────────

/// `202` of an end request.
#[derive(Debug, Serialize, ToSchema)]
pub(crate) struct EndRequested {
    /// The engagement.
    engagement_id: Uuid,
    /// `requested` — staff decide (`POST /v1/staff/engagements/{id}/end`).
    state: &'static str,
}

/// Asks Ever Ops staff to end an engagement (`provider.engagements.write`); archiving starts only on the
/// staff's `end`.
#[utoipa::path(post, path = "/v1/provider/{provider}/engagements/{id}/end-request", tag = "provider",
    security(("session" = []), ("provider_key" = [])), params(("provider" = String, Path), ("id" = Uuid, Path)),
    request_body = EndRequest,
    responses((status = 202, body = EndRequested), (status = 403, body = Problem), (status = 404, body = Problem),
              (status = 409, body = Problem), (status = 422, body = Problem)))]
pub(crate) async fn provider_end_request(
    State(state): State<ApiState>,
    caller: ProviderCaller,
    Path((_p, id)): Path<(String, Uuid)>,
    Body(body): Body<EndRequest>,
) -> Result<Response, Problem> {
    caller.require("provider.engagements.write")?;
    caller.require_writable()?;
    let mut tx = ever_ops_db::tenant_tx(&state.inner.app, &caller.scope).await?;
    let org = lifecycle::request_end(&mut tx, caller.provider_id, id, caller.acting_user(), &body)
        .await?;
    let after = json!({ "engagement_id": id, "message": body.message.trim() });
    record(
        &mut tx,
        org,
        caller.provider_id,
        ActorKind::ProviderMember,
        caller.principal_id(),
        Some("provider.engagements.write"),
        "engagement.end_requested",
        "engagement",
        id,
        &after,
        caller.request_id.as_deref(),
    )
    .await?;
    ever_ops_db::events::emit(
        &mut tx,
        "staff:engagements",
        "engagement.end_requested",
        &after,
    )
    .await?;
    tx.commit().await?;
    Ok((
        StatusCode::ACCEPTED,
        Json(EndRequested {
            engagement_id: id,
            state: "requested",
        }),
    )
        .into_response())
}

// ── customer ─────────────────────────────────────────────────────────────────────────────────────

/// The instance's org, the caller's right to control it, and the actor for the transition row.
async fn controller(
    tx: &mut sqlx::PgConnection,
    caller: &ClientCaller,
    id: Uuid,
) -> Result<(Uuid, String), Problem> {
    caller.require_key_scope("instances:control")?;
    let org: Uuid = sqlx::query_scalar(
        "SELECT org_id FROM agent_instances WHERE id = $1 AND org_id = ANY (app_org_ids())",
    )
    .bind(id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(Problem::not_found)?;
    let actor = match (&caller.cred, caller.role_in(org)) {
        (_, None) => return Err(Problem::not_found()),
        (ClientCred::Key(k), Some(_)) => format!("user:{}", k.created_by),
        (ClientCred::Session(ctx), Some("owner" | "member")) => {
            format!("user:{}", ctx.principal.user_id)
        }
        (ClientCred::Session(_), Some(_)) => {
            return Err(Problem::forbidden("a viewer never controls an instance"));
        }
    };
    Ok((org, actor))
}

async fn instance_event(
    tx: &mut sqlx::PgConnection,
    caller: &ClientCaller,
    org: Uuid,
    id: Uuid,
    action: &str,
    after: &serde_json::Value,
) -> Result<(), Problem> {
    let provider: Uuid =
        sqlx::query_scalar("SELECT provider_id FROM agent_instances WHERE id = $1 AND org_id = $2")
            .bind(id)
            .bind(org)
            .fetch_one(&mut *tx)
            .await?;
    record(
        tx,
        org,
        provider,
        ActorKind::User,
        caller.principal_id(),
        None,
        action,
        "instance",
        id,
        after,
        caller.request_id.as_deref(),
    )
    .await?;
    ever_ops_db::events::emit(tx, &format!("org:{org}:instances"), "instance.state", after).await?;
    if action != "instance.renamed" {
        ever_ops_db::events::webhook(
            tx,
            WebhookOwner::Org(org),
            Some(provider),
            "instance.state_changed",
            &json!({ "instance_id": id, "state": after["state"], "by": "client" }),
        )
        .await?;
    }
    Ok(())
}

/// Pauses an instance (owner, member / `instances:control`; 🔁): `202 {state: paused}`; the runtime stops at the
/// next task boundary.
#[utoipa::path(post, path = "/v1/client/instances/{id}/pause", tag = "client",
    security(("session" = []), ("customer_key" = [])),
    params(("id" = Uuid, Path), ("Idempotency-Key" = String, Header, description = "16–64 url-safe characters")),
    request_body = ClientReason,
    responses((status = 202, body = InstanceState), (status = 401, body = Problem), (status = 403, body = Problem),
              (status = 404, body = Problem), (status = 409, body = Problem)))]
pub(crate) async fn client_pause(
    State(state): State<ApiState>,
    caller: ClientCaller,
    Path(id): Path<Uuid>,
    key: IdempotencyKey,
    Body(body): Body<ClientReason>,
) -> Result<Response, Problem> {
    let mut tx = ever_ops_db::tenant_tx(&state.inner.app, &caller.scope).await?;
    let (org, actor) = controller(&mut tx, &caller, id).await?;
    let principal = caller.principal_id();
    let op = format!("POST /v1/client/instances/{id}/pause");
    if let Claim::Replay(res) = idempotency::claim(&mut tx, &principal, &key, &op, &body).await? {
        return Ok(res);
    }
    let s = lifecycle::pause_instance(&mut tx, org, id, &actor).await?;
    let after =
        json!({ "instance_id": id, "state": s.state, "reason": body.reason, "by": "client" });
    instance_event(
        &mut tx,
        &caller,
        org,
        id,
        "instance.pause_requested",
        &after,
    )
    .await?;
    idempotency::store(&mut tx, &principal, &key, StatusCode::ACCEPTED, &s).await?;
    tx.commit().await?;
    Ok((StatusCode::ACCEPTED, Json(s)).into_response())
}

/// Resumes an instance the customer paused (owner, member / `instances:control`; 🔁). `409 paused_by_staff`
/// while staff hold the engagement, `409 payment_overdue` while its pool is disputed.
#[utoipa::path(post, path = "/v1/client/instances/{id}/resume", tag = "client",
    security(("session" = []), ("customer_key" = [])),
    params(("id" = Uuid, Path), ("Idempotency-Key" = String, Header, description = "16–64 url-safe characters")),
    request_body = ClientReason,
    responses((status = 202, body = InstanceState), (status = 401, body = Problem), (status = 403, body = Problem),
              (status = 404, body = Problem), (status = 409, body = Problem)))]
pub(crate) async fn client_resume(
    State(state): State<ApiState>,
    caller: ClientCaller,
    Path(id): Path<Uuid>,
    key: IdempotencyKey,
    Body(body): Body<ClientReason>,
) -> Result<Response, Problem> {
    let mut tx = ever_ops_db::tenant_tx(&state.inner.app, &caller.scope).await?;
    let (org, actor) = controller(&mut tx, &caller, id).await?;
    let principal = caller.principal_id();
    let op = format!("POST /v1/client/instances/{id}/resume");
    if let Claim::Replay(res) = idempotency::claim(&mut tx, &principal, &key, &op, &body).await? {
        return Ok(res);
    }
    let s = match lifecycle::resume_instance(&mut tx, org, id, &actor).await? {
        Ok(s) => s,
        Err(refusal) => {
            let (code, title) = match refusal {
                ResumeRefusal::PausedByStaff => {
                    ("paused_by_staff", "Ever Ops staff hold this engagement")
                }
                ResumeRefusal::PaymentOverdue => (
                    "payment_overdue",
                    "The hours this instance draws on are disputed",
                ),
                ResumeRefusal::NoHours => ("no_hours", "No hours left: buy more on Ever Now"),
                ResumeRefusal::CapReached => ("cap_reached", "A cap was reached"),
            };
            return Err(Problem::new(StatusCode::CONFLICT, code, title));
        }
    };
    let after =
        json!({ "instance_id": id, "state": s.state, "reason": body.reason, "by": "client" });
    instance_event(
        &mut tx,
        &caller,
        org,
        id,
        "instance.resume_requested",
        &after,
    )
    .await?;
    idempotency::store(&mut tx, &principal, &key, StatusCode::ACCEPTED, &s).await?;
    tx.commit().await?;
    Ok((StatusCode::ACCEPTED, Json(s)).into_response())
}

/// `{display_name}` after a rename.
#[derive(Debug, Serialize, ToSchema)]
pub(crate) struct Renamed {
    /// The instance.
    id: Uuid,
    /// Its name (absent when cleared).
    #[serde(skip_serializing_if = "Option::is_none")]
    display_name: Option<String>,
}

/// Renames an instance (owner, member; `null` clears the name). `409 name_taken` within the org.
#[utoipa::path(patch, path = "/v1/client/instances/{id}", tag = "client", security(("session" = [])),
    params(("id" = Uuid, Path)), request_body = Rename,
    responses((status = 200, body = Renamed), (status = 401, body = Problem), (status = 403, body = Problem),
              (status = 404, body = Problem), (status = 409, body = Problem), (status = 422, body = Problem)))]
pub(crate) async fn client_rename(
    State(state): State<ApiState>,
    caller: ClientCaller,
    Path(id): Path<Uuid>,
    Body(body): Body<Rename>,
) -> Result<Json<Renamed>, Problem> {
    caller.person()?;
    let mut tx = ever_ops_db::tenant_tx(&state.inner.app, &caller.scope).await?;
    let (org, _) = controller(&mut tx, &caller, id).await?;
    let name = lifecycle::rename_instance(&mut tx, org, id, &body).await?;
    let after = json!({ "instance_id": id, "display_name": name });
    instance_event(&mut tx, &caller, org, id, "instance.renamed", &after).await?;
    tx.commit().await?;
    Ok(Json(Renamed {
        id,
        display_name: name,
    }))
}

/// The operations of this module.
pub(crate) fn routes() -> OpenApiRouter<ApiState> {
    OpenApiRouter::new()
        .routes(routes!(staff_suspend))
        .routes(routes!(staff_resume))
        .routes(routes!(staff_end))
        .routes(routes!(provider_end_request))
        .routes(routes!(client_pause))
        .routes(routes!(client_resume))
        .routes(routes!(super::engagements::client_instance, client_rename))
}
