// SPDX-License-Identifier: Apache-2.0
//! Approvals (api-spec §5.2 approvals, §5A.4 `…/approvals` and `send-plan`, §5A.5 console queue): the
//! customer's inbox and decisions, the provider's reads and plan, the operator's queue decisions.
//!
//! The customer decides **buyer** approvals: an owner, a member where the engagement lets members
//! approve, a key with `approvals:decide` — and an **owner in person** for a production deploy or a
//! merge. The operator decides the approvals of operated agents from the console queue
//! (`provider.console.operate`, a person of the provider), and reviews an operated agent's deploy or
//! merge before the customer decides it. Every decision writes the audit row (both parties), the
//! outbox events and the runtime's `action.result` frame in the request's transaction.

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use ever_ops_db::events::{ActorKind, Audit, WebhookOwner};
use ever_ops_domain_approvals::{
    Approval, ApprovalDecision, ApprovalError, ApprovalFilter, BuyerDecider, BuyerRole,
    OperatorAction, Outcome, PlanRequest, Proposed, QueueFilter, QueueItem, Side,
};
use serde::Deserialize;
use serde_json::json;
use utoipa::ToSchema;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;

use crate::ApiState;
use crate::caller::{ClientCaller, ClientCred, ProviderCaller};
use crate::idempotency::{self, Claim, IdempotencyKey};
use crate::problem::Problem;
use crate::routes::engagements::commit_refusal;
use crate::routes::{Body, Page};

impl From<ApprovalError> for Problem {
    fn from(err: ApprovalError) -> Self {
        match err {
            ApprovalError::NotFound => Self::not_found(),
            ApprovalError::Invalid(field, code, msg) => Self::invalid(field, code, msg),
            ApprovalError::AlreadyDecided(state) => Self::new(
                StatusCode::CONFLICT,
                "already_decided",
                "This approval was already decided",
            )
            .with("state", state),
            ApprovalError::Expired => Self::new(
                StatusCode::GONE,
                "expired",
                "Nobody decided in time: the action was dropped",
            ),
            ApprovalError::Forbidden(msg) => Self::forbidden(msg),
            ApprovalError::InvalidState(msg) => {
                Self::new(StatusCode::CONFLICT, "invalid_state", "Not in this state").detail(msg)
            }
            ApprovalError::OperatorReviewPending => Self::new(
                StatusCode::CONFLICT,
                "operator_review_pending",
                "The operator reviews this deploy or merge first",
            ),
            ApprovalError::WaiverRequired => Self::new(
                StatusCode::CONFLICT,
                "waiver_required",
                "Accept trusted kinds with the provider_decides waiver (PUT …/gate)",
            ),
            ApprovalError::CommentRequired => {
                let mut p = Self::new(
                    StatusCode::UNPROCESSABLE_ENTITY,
                    "comment_required",
                    "Say why you reject it",
                );
                p.detail = Some("a rejection carries a comment for the agent".to_owned());
                p
            }
            ApprovalError::Db(e) => Self::internal(&e),
        }
    }
}

// ── customer ─────────────────────────────────────────────────────────────────────────────────────

fn require_read(caller: &ClientCaller) -> Result<(), Problem> {
    caller
        .require_key_scope("approvals:decide")
        .or_else(|_| caller.require_key_scope("instances:read"))
}

/// The org's approvals inbox (any member; key: `approvals:decide` or `instances:read`): buyer approvals to
/// decide and the operator's for the record; `?state=pending` (default) | `decided` | `all`.
#[utoipa::path(get, path = "/v1/client/orgs/{org}/approvals", tag = "client",
    security(("session" = []), ("customer_key" = [])), params(("org" = Uuid, Path), ApprovalFilter),
    responses((status = 200, body = Page<Approval>), (status = 401, body = Problem), (status = 403, body = Problem),
              (status = 404, body = Problem), (status = 422, body = Problem)))]
pub(crate) async fn client_approvals(
    State(state): State<ApiState>,
    caller: ClientCaller,
    Path(org): Path<Uuid>,
    Query(f): Query<ApprovalFilter>,
) -> Result<Json<Page<Approval>>, Problem> {
    if caller.role_in(org).is_none() {
        return Err(Problem::not_found());
    }
    require_read(&caller)?;
    let mut tx = ever_ops_db::tenant_tx(&state.inner.app, &caller.scope).await?;
    let items = ever_ops_domain_approvals::list(&mut tx, Side::Customer(org), &f).await?;
    tx.commit().await?;
    Ok(Json(Page::all(items)))
}

/// One approval of the caller's orgs.
#[utoipa::path(get, path = "/v1/client/approvals/{id}", tag = "client",
    security(("session" = []), ("customer_key" = [])), params(("id" = Uuid, Path)),
    responses((status = 200, body = Approval), (status = 401, body = Problem), (status = 403, body = Problem),
              (status = 404, body = Problem)))]
pub(crate) async fn client_approval(
    State(state): State<ApiState>,
    caller: ClientCaller,
    Path(id): Path<Uuid>,
) -> Result<Json<Approval>, Problem> {
    require_read(&caller)?;
    let mut tx = ever_ops_db::tenant_tx(&state.inner.app, &caller.scope).await?;
    let org = ever_ops_domain_approvals::org_of(&mut tx, id).await?;
    if caller.role_in(org).is_none() {
        return Err(Problem::not_found());
    }
    let a = ever_ops_domain_approvals::get(&mut tx, Side::Customer(org), id).await?;
    tx.commit().await?;
    Ok(Json(a))
}

/// Decides a buyer approval (🔁): `approve` (an edited message for message actions) or `reject` (with a
/// comment). `409 already_decided`, `410 expired` (the action is dropped), `409 operator_review_pending`
/// for an operated agent's deploy or merge the operator has not reviewed.
#[utoipa::path(post, path = "/v1/client/approvals/{id}/decision", tag = "client",
    security(("session" = []), ("customer_key" = [])),
    params(("id" = Uuid, Path), ("Idempotency-Key" = String, Header, description = "16–64 url-safe characters")),
    request_body = ApprovalDecision,
    responses((status = 200, body = Approval), (status = 401, body = Problem), (status = 403, body = Problem),
              (status = 404, body = Problem), (status = 409, body = Problem), (status = 410, body = Problem),
              (status = 422, body = Problem)))]
pub(crate) async fn decide(
    State(state): State<ApiState>,
    caller: ClientCaller,
    Path(id): Path<Uuid>,
    key: IdempotencyKey,
    Body(body): Body<ApprovalDecision>,
) -> Result<Response, Problem> {
    caller.require_key_scope("approvals:decide")?;
    let mut tx = ever_ops_db::tenant_tx(&state.inner.app, &caller.scope).await?;
    let org = ever_ops_domain_approvals::org_of(&mut tx, id).await?;
    let who = match (&caller.cred, caller.role_in(org)) {
        (_, None) => return Err(Problem::not_found()),
        (ClientCred::Key(k), Some(_)) => {
            let owner: bool =
                sqlx::query_scalar("SELECT org_member_has_role($1, $2, ARRAY['owner']::role[])")
                    .bind(org)
                    .bind(k.created_by)
                    .fetch_one(&mut *tx)
                    .await?;
            if !owner {
                return Err(Problem::forbidden(
                    "this key's creator is no longer an owner of the organization",
                ));
            }
            BuyerDecider {
                user: k.created_by,
                role: BuyerRole::Key,
            }
        }
        (ClientCred::Session(ctx), Some("owner")) => BuyerDecider {
            user: ctx.principal.user_id,
            role: BuyerRole::Owner,
        },
        (ClientCred::Session(ctx), Some("member")) => BuyerDecider {
            user: ctx.principal.user_id,
            role: BuyerRole::Member,
        },
        (ClientCred::Session(_), Some(_)) => {
            return Err(Problem::forbidden("a viewer never decides an approval"));
        }
    };
    let principal = caller.principal_id();
    let op = format!("POST /v1/client/approvals/{id}/decision");
    if let Claim::Replay(res) = idempotency::claim(&mut tx, &principal, &key, &op, &body).await? {
        return Ok(res);
    }
    let decided =
        match ever_ops_domain_approvals::decide_buyer(&mut tx, org, id, who, &body).await? {
            Outcome::Expired => return expired(tx, &principal, &key).await,
            Outcome::Decided(d) => d,
        };
    let a = &decided.approval;
    let after = json!({ "approval_id": a.id, "subject": a.subject, "action": a.action, "state": a.state,
        "edited": a.edited, "engagement_id": a.engagement.id, "decided_by": "buyer" });
    ever_ops_db::events::audit(
        &mut tx,
        &Audit {
            org_id: Some(decided.org_id),
            provider_id: Some(decided.provider_id),
            actor_kind: ActorKind::User,
            actor_id: principal.clone(),
            scope: matches!(who.role, BuyerRole::Key).then_some("approvals:decide"),
            action: "approval.decided",
            target_kind: "approval",
            target_id: a.id.to_string(),
            before: Some(json!({ "state": "pending" })),
            after: Some(after.clone()),
            request_id: caller.request_id.as_deref(),
        },
    )
    .await?;
    ever_ops_db::events::emit(
        &mut tx,
        &format!("org:{org}:approvals"),
        "approval.decided",
        &after,
    )
    .await?;
    ever_ops_db::events::emit(
        &mut tx,
        &format!("provider:{}", decided.provider_id),
        "approval.decided",
        &after,
    )
    .await?;
    ever_ops_db::events::webhook(
        &mut tx,
        WebhookOwner::Org(org),
        Some(decided.provider_id),
        "approval.decided",
        &json!({ "approval_id": a.id, "engagement_id": a.engagement.id, "subject": a.subject,
            "action": a.action, "state": a.state, "decided_by": "buyer" }),
    )
    .await?;
    idempotency::store(&mut tx, &principal, &key, StatusCode::OK, a).await?;
    tx.commit().await.map_err(commit_refusal)?;
    Ok((StatusCode::OK, Json(decided.approval)).into_response())
}

// ── provider ─────────────────────────────────────────────────────────────────────────────────────

/// The approvals of one of the provider's engagements (`provider.engagements.read`); filters as the
/// customer's inbox.
#[utoipa::path(get, path = "/v1/provider/{provider}/engagements/{id}/approvals", tag = "provider",
    security(("session" = []), ("provider_key" = [])),
    params(("provider" = String, Path), ("id" = Uuid, Path), ApprovalFilter),
    responses((status = 200, body = Page<Approval>), (status = 403, body = Problem), (status = 404, body = Problem),
              (status = 422, body = Problem)))]
pub(crate) async fn provider_approvals(
    State(state): State<ApiState>,
    caller: ProviderCaller,
    Path((_p, id)): Path<(String, Uuid)>,
    Query(mut f): Query<ApprovalFilter>,
) -> Result<Json<Page<Approval>>, Problem> {
    caller.require("provider.engagements.read")?;
    let mut tx = ever_ops_db::tenant_tx(&state.inner.app, &caller.scope).await?;
    ever_ops_domain_engagements::gate::org_for_provider(&mut tx, caller.provider_id, id).await?;
    f.engagement = Some(id);
    let items =
        ever_ops_domain_approvals::list(&mut tx, Side::Provider(caller.provider_id), &f).await?;
    tx.commit().await?;
    Ok(Json(Page::all(items)))
}

/// Sends a plan for the customer's approval (`provider.engagements.write`; 🔁): an approval
/// `subject = plan` the customer decides within 7 days; an older pending plan is superseded. A plan is
/// scope only, never a commercial term.
#[utoipa::path(post, path = "/v1/provider/{provider}/engagements/{id}/send-plan", tag = "provider",
    security(("session" = []), ("provider_key" = [])),
    params(("provider" = String, Path), ("id" = Uuid, Path),
           ("Idempotency-Key" = String, Header, description = "16–64 url-safe characters")),
    request_body = PlanRequest,
    responses((status = 202, body = Proposed), (status = 403, body = Problem), (status = 404, body = Problem),
              (status = 409, body = Problem), (status = 422, body = Problem)))]
pub(crate) async fn send_plan(
    State(state): State<ApiState>,
    caller: ProviderCaller,
    Path((_p, id)): Path<(String, Uuid)>,
    key: IdempotencyKey,
    Body(body): Body<PlanRequest>,
) -> Result<Response, Problem> {
    caller.require("provider.engagements.write")?;
    caller.require_writable()?;
    let (_, lifetime) = ever_ops_domain_engagements::gate::approval_expiry(&state.inner.sys).await;
    let mut tx = ever_ops_db::tenant_tx(&state.inner.app, &caller.scope).await?;
    let principal = caller.principal_id();
    let op = format!("POST /v1/provider/engagements/{id}/send-plan");
    if let Claim::Replay(res) = idempotency::claim(&mut tx, &principal, &key, &op, &body).await? {
        return Ok(res);
    }
    let (answer, org) =
        ever_ops_domain_approvals::send_plan(&mut tx, caller.provider_id, id, &body, lifetime)
            .await?;
    let after = json!({ "approval_id": answer.approval_id, "subject": "plan", "engagement_id": id,
        "title": body.title.trim(), "superseded": answer.superseded });
    ever_ops_db::events::audit(
        &mut tx,
        &Audit {
            org_id: Some(org),
            provider_id: Some(caller.provider_id),
            actor_kind: ActorKind::ProviderMember,
            actor_id: caller.principal_id(),
            scope: Some("provider.engagements.write"),
            action: "engagement.plan_sent",
            target_kind: "engagement",
            target_id: id.to_string(),
            before: None,
            after: Some(after.clone()),
            request_id: caller.request_id.as_deref(),
        },
    )
    .await?;
    ever_ops_db::events::emit(
        &mut tx,
        &format!("org:{org}:approvals"),
        "approval.created",
        &after,
    )
    .await?;
    ever_ops_db::events::webhook(
        &mut tx,
        WebhookOwner::Org(org),
        Some(caller.provider_id),
        "approval.requested",
        &json!({ "approval_id": answer.approval_id, "engagement_id": id, "subject": "plan",
            "title": body.title.trim() }),
    )
    .await?;
    if let Some(older) = answer.superseded {
        ever_ops_db::events::emit(
            &mut tx,
            &format!("org:{org}:approvals"),
            "approval.superseded",
            &json!({ "approval_id": older, "by": answer.approval_id, "engagement_id": id }),
        )
        .await?;
    }
    idempotency::store(&mut tx, &principal, &key, StatusCode::ACCEPTED, &answer).await?;
    tx.commit().await.map_err(commit_refusal)?;
    Ok((StatusCode::ACCEPTED, Json(answer)).into_response())
}

/// The operator console queue (`provider.console.operate`): open needs-a-look items by priority then
/// SLA (`?state=all` includes closed ones).
#[utoipa::path(get, path = "/v1/provider/{provider}/console/queue", tag = "provider",
    security(("session" = [])), params(("provider" = String, Path), QueueFilter),
    responses((status = 200, body = Page<QueueItem>), (status = 403, body = Problem), (status = 422, body = Problem)))]
pub(crate) async fn console_queue(
    State(state): State<ApiState>,
    caller: ProviderCaller,
    Query(f): Query<QueueFilter>,
) -> Result<Json<Page<QueueItem>>, Problem> {
    caller.require("provider.console.operate")?;
    let me = caller.person()?.user_id;
    let mut tx = ever_ops_db::tenant_tx(&state.inner.app, &caller.scope).await?;
    let items = ever_ops_domain_approvals::queue(&mut tx, caller.provider_id, me, &f).await?;
    tx.commit().await?;
    Ok(Json(Page::all(items)))
}

/// One queue item with its approval.
#[utoipa::path(get, path = "/v1/provider/{provider}/console/queue/{id}", tag = "provider",
    security(("session" = [])), params(("provider" = String, Path), ("id" = Uuid, Path)),
    responses((status = 200, body = QueueItem), (status = 403, body = Problem), (status = 404, body = Problem)))]
pub(crate) async fn console_item(
    State(state): State<ApiState>,
    caller: ProviderCaller,
    Path((_p, id)): Path<(String, Uuid)>,
) -> Result<Json<QueueItem>, Problem> {
    caller.require("provider.console.operate")?;
    let me = caller.person()?.user_id;
    let mut tx = ever_ops_db::tenant_tx(&state.inner.app, &caller.scope).await?;
    let item = ever_ops_domain_approvals::queue_item(&mut tx, caller.provider_id, me, id).await?;
    tx.commit().await?;
    Ok(Json(item))
}

/// Claims a queue item (`409` when another operator holds it).
#[utoipa::path(post, path = "/v1/provider/{provider}/console/queue/{id}/claim", tag = "provider",
    security(("session" = [])), params(("provider" = String, Path), ("id" = Uuid, Path)),
    responses((status = 200, body = QueueItem), (status = 403, body = Problem), (status = 404, body = Problem),
              (status = 409, body = Problem)))]
pub(crate) async fn console_claim(
    State(state): State<ApiState>,
    caller: ProviderCaller,
    Path((_p, id)): Path<(String, Uuid)>,
) -> Result<Json<QueueItem>, Problem> {
    caller.require("provider.console.operate")?;
    caller.require_writable()?;
    let me = caller.person()?.user_id;
    let mut tx = ever_ops_db::tenant_tx(&state.inner.app, &caller.scope).await?;
    let item = ever_ops_domain_approvals::claim(&mut tx, caller.provider_id, me, id).await?;
    ever_ops_db::events::emit(
        &mut tx,
        &format!("provider:{}:queue:all", caller.provider_id),
        "queue.claimed",
        &json!({ "id": id, "by": me }),
    )
    .await?;
    tx.commit().await?;
    Ok(Json(item))
}

/// `{comment?}`.
#[derive(Debug, Clone, Deserialize, serde::Serialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct ApproveBody {
    /// A note for the agent and the audit.
    #[serde(default)]
    comment: Option<String>,
}

/// `{body}`.
#[derive(Debug, Clone, Deserialize, serde::Serialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct EditBody {
    /// The edited message (an object, as the action's payload).
    body: serde_json::Value,
}

/// `{reason, instruct_agent?}`.
#[derive(Debug, Clone, Deserialize, serde::Serialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct RejectBody {
    /// Why (the agent and the audit read it).
    reason: String,
    /// What the agent should do instead.
    #[serde(default)]
    instruct_agent: Option<String>,
}

/// The operator's decision on a queue item's approval; returns the item after it.
#[allow(
    clippy::too_many_lines,
    reason = "one transaction: who may decide, the decision, the item, the audit and the events"
)]
async fn operate(
    state: &ApiState,
    caller: &ProviderCaller,
    id: Uuid,
    key: Option<(&IdempotencyKey, &str, serde_json::Value)>,
    act: OperatorAction,
) -> Result<Response, Problem> {
    caller.require("provider.console.operate")?;
    caller.require_writable()?;
    let me = caller.person()?.user_id;
    let mut tx = ever_ops_db::tenant_tx(&state.inner.app, &caller.scope).await?;
    let principal = caller.principal_id();
    if let Some((k, op, body)) = &key
        && let Claim::Replay(res) = idempotency::claim(&mut tx, &principal, k, op, body).await?
    {
        return Ok(res);
    }
    let approval =
        ever_ops_domain_approvals::item_approval(&mut tx, caller.provider_id, me, id).await?;
    let Some((person, admin)) =
        ever_ops_domain_approvals::person_of(&mut tx, caller.provider_id, me).await?
    else {
        return Err(Problem::new(
            StatusCode::FORBIDDEN,
            "not_an_operator",
            "Only an operator of this provider decides the console's approvals",
        ));
    };
    if !admin
        && !ever_ops_domain_approvals::may_decide(&mut tx, caller.provider_id, id, person).await?
    {
        return Err(Problem::new(
            StatusCode::FORBIDDEN,
            "not_assigned",
            "Only the instance's operator, the engagement's lead or an admin decides this item",
        ));
    }
    let decided = match ever_ops_domain_approvals::decide_operator(
        &mut tx,
        caller.provider_id,
        approval,
        person,
        &act,
    )
    .await?
    {
        Outcome::Expired => {
            if let Some((k, _, _)) = key {
                return expired(tx, &principal, k).await;
            }
            tx.commit().await?;
            return Err(ApprovalError::Expired.into());
        }
        Outcome::Decided(d) => d,
    };
    let (reason, note) = match &act {
        OperatorAction::Reject(r, _) => (Some(r.as_str()), None),
        OperatorAction::Approve(c) => (None, c.as_deref()),
        OperatorAction::Edit(_) => (None, None),
    };
    ever_ops_domain_approvals::settle_item(
        &mut tx,
        caller.provider_id,
        id,
        me,
        decided.resolution,
        reason,
    )
    .await?;
    let a = &decided.approval;
    let event = if decided.resolution == "forwarded_to_client" {
        "approval.forwarded_to_client"
    } else {
        "approval.decided"
    };
    // The provider's audit and queue see the item and the operator's note; the customer sees the approval.
    let provider_view = json!({ "approval_id": a.id, "queue_item_id": id, "action": a.action, "state": a.state,
        "resolution": decided.resolution, "engagement_id": a.engagement.id, "decided_by": "operator",
        "operator_note": note });
    let customer_view = json!({ "approval_id": a.id, "action": a.action, "state": a.state,
        "engagement_id": a.engagement.id, "decided_by": "operator" });
    ever_ops_db::events::audit(
        &mut tx,
        &Audit {
            org_id: Some(decided.org_id),
            provider_id: Some(caller.provider_id),
            actor_kind: ActorKind::ProviderMember,
            actor_id: principal.clone(),
            scope: Some("provider.console.operate"),
            action: event,
            target_kind: "approval",
            target_id: a.id.to_string(),
            before: Some(json!({ "state": "pending" })),
            after: Some(provider_view.clone()),
            request_id: caller.request_id.as_deref(),
        },
    )
    .await?;
    ever_ops_db::events::emit(
        &mut tx,
        &format!("org:{}:approvals", decided.org_id),
        event,
        &customer_view,
    )
    .await?;
    // the customer's webhook: a forwarded deploy or merge now waits for the buyer; anything else is decided
    ever_ops_db::events::webhook(
        &mut tx,
        WebhookOwner::Org(decided.org_id),
        Some(caller.provider_id),
        if decided.resolution == "forwarded_to_client" {
            "approval.requested"
        } else {
            "approval.decided"
        },
        &if decided.resolution == "forwarded_to_client" {
            json!({ "approval_id": a.id, "action": a.action, "state": a.state,
                "engagement_id": a.engagement.id, "forwarded_by": "operator" })
        } else {
            customer_view.clone()
        },
    )
    .await?;
    ever_ops_db::events::emit(
        &mut tx,
        &format!("provider:{}:queue:all", caller.provider_id),
        "queue.resolved",
        &provider_view,
    )
    .await?;
    let item = ever_ops_domain_approvals::queue_item(&mut tx, caller.provider_id, me, id).await?;
    if let Some((k, _, _)) = &key {
        idempotency::store(&mut tx, &principal, k, StatusCode::OK, &item).await?;
    }
    tx.commit().await.map_err(commit_refusal)?;
    Ok((StatusCode::OK, Json(item)).into_response())
}

/// A lapsed approval: the expiry is committed and the `410` stored under the request's key, so a retry
/// replays the same answer.
async fn expired(
    mut tx: sqlx::Transaction<'static, sqlx::Postgres>,
    principal: &str,
    key: &IdempotencyKey,
) -> Result<Response, Problem> {
    let problem = Problem::from(ApprovalError::Expired);
    idempotency::store(&mut tx, principal, key, StatusCode::GONE, &problem).await?;
    tx.commit().await?;
    Err(problem)
}

/// Approves the item's approval (🔁): the operator gate passes — an operated agent's deploy or merge
/// goes to the customer (`approval.forwarded_to_client`).
#[utoipa::path(post, path = "/v1/provider/{provider}/console/queue/{id}/approve", tag = "provider",
    security(("session" = [])),
    params(("provider" = String, Path), ("id" = Uuid, Path),
           ("Idempotency-Key" = String, Header, description = "16–64 url-safe characters")),
    request_body = ApproveBody,
    responses((status = 200, body = QueueItem), (status = 403, body = Problem), (status = 404, body = Problem),
              (status = 409, body = Problem), (status = 410, body = Problem), (status = 422, body = Problem)))]
pub(crate) async fn console_approve(
    State(state): State<ApiState>,
    caller: ProviderCaller,
    Path((_p, id)): Path<(String, Uuid)>,
    key: IdempotencyKey,
    Body(body): Body<ApproveBody>,
) -> Result<Response, Problem> {
    let op = format!("POST /v1/provider/console/queue/{id}/approve");
    let v = serde_json::to_value(&body).unwrap_or_default();
    operate(
        &state,
        &caller,
        id,
        Some((&key, &op, v)),
        OperatorAction::Approve(body.comment),
    )
    .await
}

/// Approves the item's message with an edited body (🔁).
#[utoipa::path(post, path = "/v1/provider/{provider}/console/queue/{id}/edit", tag = "provider",
    security(("session" = [])),
    params(("provider" = String, Path), ("id" = Uuid, Path),
           ("Idempotency-Key" = String, Header, description = "16–64 url-safe characters")),
    request_body = EditBody,
    responses((status = 200, body = QueueItem), (status = 403, body = Problem), (status = 404, body = Problem),
              (status = 409, body = Problem), (status = 410, body = Problem), (status = 422, body = Problem)))]
pub(crate) async fn console_edit(
    State(state): State<ApiState>,
    caller: ProviderCaller,
    Path((_p, id)): Path<(String, Uuid)>,
    key: IdempotencyKey,
    Body(body): Body<EditBody>,
) -> Result<Response, Problem> {
    let op = format!("POST /v1/provider/console/queue/{id}/edit");
    let v = serde_json::to_value(&body).unwrap_or_default();
    operate(
        &state,
        &caller,
        id,
        Some((&key, &op, v)),
        OperatorAction::Edit(body.body),
    )
    .await
}

/// Rejects the item's approval with a reason (and an instruction for the agent).
#[utoipa::path(post, path = "/v1/provider/{provider}/console/queue/{id}/reject", tag = "provider",
    security(("session" = [])), params(("provider" = String, Path), ("id" = Uuid, Path)),
    request_body = RejectBody,
    responses((status = 200, body = QueueItem), (status = 403, body = Problem), (status = 404, body = Problem),
              (status = 409, body = Problem), (status = 410, body = Problem), (status = 422, body = Problem)))]
pub(crate) async fn console_reject(
    State(state): State<ApiState>,
    caller: ProviderCaller,
    Path((_p, id)): Path<(String, Uuid)>,
    Body(body): Body<RejectBody>,
) -> Result<Response, Problem> {
    operate(
        &state,
        &caller,
        id,
        None,
        OperatorAction::Reject(body.reason, body.instruct_agent),
    )
    .await
}

/// The operations of this module.
pub(crate) fn routes() -> OpenApiRouter<ApiState> {
    OpenApiRouter::new()
        .routes(routes!(client_approvals))
        .routes(routes!(client_approval))
        .routes(routes!(decide))
        .routes(routes!(provider_approvals))
        .routes(routes!(send_plan))
        .routes(routes!(console_queue))
        .routes(routes!(console_item))
        .routes(routes!(console_claim))
        .routes(routes!(console_approve))
        .routes(routes!(console_edit))
        .routes(routes!(console_reject))
}
