// SPDX-License-Identifier: Apache-2.0
//! Human time logs (api-spec §5.2A, §5A.4): the provider's people log time on an engagement, the buyer
//! approves it (or the worker's 72 h auto-approval does) or disputes it within 14 days. Operations only — no
//! invoice in Ever Ops: approved minutes go into the usage report or stay a record.

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use ever_ops_db::events::{ActorKind, Audit};
use ever_ops_domain_time_logs::{
    Decider, Dispute, HumanSummary, LogFilter, LogPatch, NewLog, Side, TimeLog, TimeLogError,
};
use serde_json::json;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;

use crate::ApiState;
use crate::caller::{ClientCaller, ClientCred, ProviderCaller};
use crate::idempotency::{self, Claim, IdempotencyKey};
use crate::problem::Problem;
use crate::routes::{Body, Page};

impl From<TimeLogError> for Problem {
    fn from(err: TimeLogError) -> Self {
        match err {
            TimeLogError::NotFound => Self::not_found(),
            TimeLogError::Invalid(field, code, msg) => Self::invalid(field, code, msg),
            TimeLogError::AlreadyDecided(status) => Self::new(
                StatusCode::CONFLICT,
                "already_decided",
                "This time log was already decided",
            )
            .with("state", status),
            TimeLogError::Expired => Self::new(
                StatusCode::GONE,
                "expired",
                "The dispute window (14 days after the log) has passed",
            ),
            TimeLogError::Forbidden(msg) => Self::forbidden(msg),
            TimeLogError::InvalidState(msg) => {
                Self::new(StatusCode::CONFLICT, "invalid_state", "Not in this state").detail(msg)
            }
            TimeLogError::NotAssigned => Self::new(
                StatusCode::FORBIDDEN,
                "not_assigned",
                "This person is not on this engagement",
            ),
            TimeLogError::Db(e) => Self::internal(&e),
        }
    }
}

// ── customer ─────────────────────────────────────────────────────────────────────────────────────

/// An engagement's time logs (any member; key: `billing:read`).
#[utoipa::path(get, path = "/v1/client/engagements/{id}/time-logs", tag = "client",
    security(("session" = []), ("customer_key" = [])), params(("id" = Uuid, Path), LogFilter),
    responses((status = 200, body = Page<TimeLog>), (status = 401, body = Problem), (status = 403, body = Problem),
              (status = 404, body = Problem), (status = 422, body = Problem)))]
pub(crate) async fn client_logs(
    State(state): State<ApiState>,
    caller: ClientCaller,
    Path(id): Path<Uuid>,
    Query(f): Query<LogFilter>,
) -> Result<Json<Page<TimeLog>>, Problem> {
    caller.require_key_scope("billing:read")?;
    let mut tx = ever_ops_db::tenant_tx(&state.inner.app, &caller.scope).await?;
    let org = ever_ops_domain_engagements::org_of(&mut tx, id).await?;
    if caller.role_in(org).is_none() {
        return Err(Problem::not_found());
    }
    let items = ever_ops_domain_time_logs::list(&mut tx, Side::Customer(org), id, &f).await?;
    tx.commit().await?;
    Ok(Json(Page::all(items)))
}

/// The week's human summary of an engagement (any member; key: `billing:read`).
#[utoipa::path(get, path = "/v1/client/engagements/{id}/human-summary", tag = "client",
    security(("session" = []), ("customer_key" = [])), params(("id" = Uuid, Path)),
    responses((status = 200, body = HumanSummary), (status = 401, body = Problem), (status = 403, body = Problem),
              (status = 404, body = Problem)))]
pub(crate) async fn client_summary(
    State(state): State<ApiState>,
    caller: ClientCaller,
    Path(id): Path<Uuid>,
) -> Result<Json<HumanSummary>, Problem> {
    caller.require_key_scope("billing:read")?;
    let mut tx = ever_ops_db::tenant_tx(&state.inner.app, &caller.scope).await?;
    let org = ever_ops_domain_engagements::org_of(&mut tx, id).await?;
    if caller.role_in(org).is_none() {
        return Err(Problem::not_found());
    }
    let s = ever_ops_domain_time_logs::summary(&mut tx, Side::Customer(org), id).await?;
    tx.commit().await?;
    Ok(Json(s))
}

/// Who decides a time log on the customer side (owner; member where members may approve; a key with
/// `approvals:decide` while its creator is an owner): `(user, capacity, audit scope)`.
async fn decider(
    tx: &mut sqlx::PgConnection,
    caller: &ClientCaller,
    org: Uuid,
) -> Result<(Uuid, Decider), Problem> {
    caller.require_key_scope("approvals:decide")?;
    match (&caller.cred, caller.role_in(org)) {
        (_, None) => Err(Problem::not_found()),
        (ClientCred::Key(k), Some(_)) => {
            let owner: bool =
                sqlx::query_scalar("SELECT org_member_has_role($1, $2, ARRAY['owner']::role[])")
                    .bind(org)
                    .bind(k.created_by)
                    .fetch_one(&mut *tx)
                    .await?;
            if owner {
                Ok((k.created_by, Decider::Owner))
            } else {
                Err(Problem::forbidden(
                    "this key's creator is no longer an owner of the organization",
                ))
            }
        }
        (ClientCred::Session(ctx), Some("owner")) => Ok((ctx.principal.user_id, Decider::Owner)),
        (ClientCred::Session(ctx), Some("member")) => Ok((ctx.principal.user_id, Decider::Member)),
        (ClientCred::Session(_), Some(_)) => {
            Err(Problem::forbidden("a viewer never decides a time log"))
        }
    }
}

async fn record(
    tx: &mut sqlx::PgConnection,
    caller: &ClientCaller,
    org: Uuid,
    provider: Uuid,
    action: &str,
    log: &TimeLog,
) -> Result<(), Problem> {
    let after = json!({ "time_log_id": log.id, "engagement_id": log.engagement_id, "status": log.status,
        "minutes": log.minutes,
        "dispute": log.dispute.as_ref().map(|d| json!({ "minutes": d.minutes, "reason": d.reason })) });
    ever_ops_db::events::audit(
        tx,
        &Audit {
            org_id: Some(org),
            provider_id: Some(provider),
            actor_kind: ActorKind::User,
            actor_id: caller.principal_id(),
            scope: matches!(caller.cred, ClientCred::Key(_)).then_some("approvals:decide"),
            action,
            target_kind: "time_log",
            target_id: log.id.to_string(),
            before: None,
            after: Some(after.clone()),
            request_id: caller.request_id.as_deref(),
        },
    )
    .await?;
    ever_ops_db::events::emit(
        tx,
        &format!("engagement:{}:time-logs", log.engagement_id),
        action,
        &after,
    )
    .await?;
    ever_ops_db::events::emit(tx, &format!("provider:{provider}"), action, &after).await?;
    Ok(())
}

/// Approves a pending time log (🔁; `409 already_decided`).
#[utoipa::path(post, path = "/v1/client/time-logs/{id}/approve", tag = "client",
    security(("session" = []), ("customer_key" = [])),
    params(("id" = Uuid, Path), ("Idempotency-Key" = String, Header, description = "16–64 url-safe characters")),
    responses((status = 200, body = TimeLog), (status = 401, body = Problem), (status = 403, body = Problem),
              (status = 404, body = Problem), (status = 409, body = Problem)))]
pub(crate) async fn approve(
    State(state): State<ApiState>,
    caller: ClientCaller,
    Path(id): Path<Uuid>,
    key: IdempotencyKey,
) -> Result<Response, Problem> {
    let mut tx = ever_ops_db::tenant_tx(&state.inner.app, &caller.scope).await?;
    let (org, provider) = ever_ops_domain_time_logs::org_of(&mut tx, id).await?;
    let (user, who) = decider(&mut tx, &caller, org).await?;
    let principal = caller.principal_id();
    let op = format!("POST /v1/client/time-logs/{id}/approve");
    if let Claim::Replay(res) =
        idempotency::claim(&mut tx, &principal, &key, &op, &json!({})).await?
    {
        return Ok(res);
    }
    let log = ever_ops_domain_time_logs::approve(&mut tx, org, id, user, who).await?;
    record(&mut tx, &caller, org, provider, "time_log.approved", &log).await?;
    idempotency::store(&mut tx, &principal, &key, StatusCode::OK, &log).await?;
    tx.commit().await?;
    Ok((StatusCode::OK, Json(log)).into_response())
}

/// Disputes a pending or approved time log within 14 days of its end (🔁; `410 expired` after); the
/// provider's desk corrects it.
#[utoipa::path(post, path = "/v1/client/time-logs/{id}/dispute", tag = "client",
    security(("session" = []), ("customer_key" = [])),
    params(("id" = Uuid, Path), ("Idempotency-Key" = String, Header, description = "16–64 url-safe characters")),
    request_body = Dispute,
    responses((status = 200, body = TimeLog), (status = 401, body = Problem), (status = 403, body = Problem),
              (status = 404, body = Problem), (status = 409, body = Problem), (status = 410, body = Problem),
              (status = 422, body = Problem)))]
pub(crate) async fn dispute(
    State(state): State<ApiState>,
    caller: ClientCaller,
    Path(id): Path<Uuid>,
    key: IdempotencyKey,
    Body(body): Body<Dispute>,
) -> Result<Response, Problem> {
    let mut tx = ever_ops_db::tenant_tx(&state.inner.app, &caller.scope).await?;
    let (org, provider) = ever_ops_domain_time_logs::org_of(&mut tx, id).await?;
    let (user, who) = decider(&mut tx, &caller, org).await?;
    let principal = caller.principal_id();
    let op = format!("POST /v1/client/time-logs/{id}/dispute");
    if let Claim::Replay(res) = idempotency::claim(&mut tx, &principal, &key, &op, &body).await? {
        return Ok(res);
    }
    let log = ever_ops_domain_time_logs::dispute(&mut tx, org, id, user, who, &body).await?;
    record(&mut tx, &caller, org, provider, "time_log.disputed", &log).await?;
    idempotency::store(&mut tx, &principal, &key, StatusCode::OK, &log).await?;
    tx.commit().await?;
    Ok((StatusCode::OK, Json(log)).into_response())
}

// ── provider ─────────────────────────────────────────────────────────────────────────────────────

/// An engagement's time logs (`provider.engagements.read`).
#[utoipa::path(get, path = "/v1/provider/{provider}/engagements/{id}/time-logs", tag = "provider",
    security(("session" = []), ("provider_key" = [])),
    params(("provider" = String, Path), ("id" = Uuid, Path), LogFilter),
    responses((status = 200, body = Page<TimeLog>), (status = 403, body = Problem), (status = 404, body = Problem),
              (status = 422, body = Problem)))]
pub(crate) async fn provider_logs(
    State(state): State<ApiState>,
    caller: ProviderCaller,
    Path((_p, id)): Path<(String, Uuid)>,
    Query(f): Query<LogFilter>,
) -> Result<Json<Page<TimeLog>>, Problem> {
    caller.require("provider.engagements.read")?;
    let mut tx = ever_ops_db::tenant_tx(&state.inner.app, &caller.scope).await?;
    ever_ops_domain_engagements::gate::org_for_provider(&mut tx, caller.provider_id, id).await?;
    let items =
        ever_ops_domain_time_logs::list(&mut tx, Side::Provider(caller.provider_id), id, &f)
            .await?;
    tx.commit().await?;
    Ok(Json(Page::all(items)))
}

/// The caller's person (if any) and whether it may write anyone's logs (`provider.engagements.write`);
/// own logs need `provider.console.operate` and a person.
async fn writer(
    tx: &mut sqlx::PgConnection,
    caller: &ProviderCaller,
) -> Result<(Option<Uuid>, bool), Problem> {
    let anyone = caller.require("provider.engagements.write").is_ok();
    if !anyone {
        caller.require("provider.console.operate")?;
    }
    let me = caller.person()?.user_id;
    let person = ever_ops_domain_approvals::person_of(tx, caller.provider_id, me)
        .await?
        .map(|(p, _)| p);
    if person.is_none() && !anyone {
        return Err(Problem::new(
            StatusCode::FORBIDDEN,
            "not_an_operator",
            "Only a person of this provider logs time",
        ));
    }
    Ok((person, anyone))
}

fn not_an_operator() -> Problem {
    Problem::new(
        StatusCode::FORBIDDEN,
        "not_an_operator",
        "Name the person whose time this is (you have no person of your own here)",
    )
}

/// Logs time on an engagement (`provider.console.operate` for the caller's own time,
/// `provider.engagements.write` for a person of the provider; overlapping time of one person is `422`).
#[utoipa::path(post, path = "/v1/provider/{provider}/engagements/{id}/time-logs", tag = "provider",
    security(("session" = [])), params(("provider" = String, Path), ("id" = Uuid, Path)),
    request_body = NewLog,
    responses((status = 201, body = TimeLog), (status = 403, body = Problem), (status = 404, body = Problem),
              (status = 409, body = Problem), (status = 422, body = Problem)))]
pub(crate) async fn create_log(
    State(state): State<ApiState>,
    caller: ProviderCaller,
    Path((_p, id)): Path<(String, Uuid)>,
    Body(body): Body<NewLog>,
) -> Result<Response, Problem> {
    caller.require_writable()?;
    let mut tx = ever_ops_db::tenant_tx(&state.inner.app, &caller.scope).await?;
    let (me, anyone) = writer(&mut tx, &caller).await?;
    let person = match &body.person {
        None => me.ok_or_else(not_an_operator)?,
        Some(slug) => {
            let p: Option<Uuid> = sqlx::query_scalar(
                "SELECT id FROM people WHERE slug = $2 AND provider_id = $1 AND provider_id = ANY (app_provider_ids())",
            )
            .bind(caller.provider_id)
            .bind(slug)
            .fetch_optional(&mut *tx)
            .await?;
            let p = p.ok_or_else(|| {
                Problem::invalid("person", "not_found", "no such person of this provider")
            })?;
            if Some(p) != me && !anyone {
                return Err(Problem::scope_missing("provider.engagements.write"));
            }
            p
        }
    };
    let log =
        ever_ops_domain_time_logs::create(&mut tx, caller.provider_id, id, person, &body).await?;
    let org: Uuid = sqlx::query_scalar(
        "SELECT org_id FROM human_time_entries WHERE id = $1 AND provider_id = $2",
    )
    .bind(log.id)
    .bind(caller.provider_id)
    .fetch_one(&mut *tx)
    .await?;
    let after = json!({ "time_log_id": log.id, "engagement_id": id, "minutes": log.minutes, "status": log.status });
    ever_ops_db::events::audit(
        &mut tx,
        &Audit {
            org_id: Some(org),
            provider_id: Some(caller.provider_id),
            actor_kind: ActorKind::ProviderMember,
            actor_id: caller.principal_id(),
            scope: Some(if anyone {
                "provider.engagements.write"
            } else {
                "provider.console.operate"
            }),
            action: "time_log.created",
            target_kind: "time_log",
            target_id: log.id.to_string(),
            before: None,
            after: Some(after.clone()),
            request_id: caller.request_id.as_deref(),
        },
    )
    .await?;
    ever_ops_db::events::emit(
        &mut tx,
        &format!("engagement:{id}:time-logs"),
        "time_log.created",
        &after,
    )
    .await?;
    tx.commit().await?;
    Ok((StatusCode::CREATED, Json(log)).into_response())
}

/// Corrects a log until the buyer approved it (own logs: `provider.console.operate`; anyone's:
/// `provider.engagements.write`); a disputed log is corrected by changing its span without adding minutes
/// (`422 correction_required`) and is `pending` again.
#[utoipa::path(patch, path = "/v1/provider/{provider}/time-logs/{id}", tag = "provider",
    security(("session" = [])), params(("provider" = String, Path), ("id" = Uuid, Path)),
    request_body = LogPatch,
    responses((status = 200, body = TimeLog), (status = 403, body = Problem), (status = 404, body = Problem),
              (status = 409, body = Problem), (status = 422, body = Problem)))]
pub(crate) async fn patch_log(
    State(state): State<ApiState>,
    caller: ProviderCaller,
    Path((_p, id)): Path<(String, Uuid)>,
    Body(body): Body<LogPatch>,
) -> Result<Json<TimeLog>, Problem> {
    caller.require_writable()?;
    let mut tx = ever_ops_db::tenant_tx(&state.inner.app, &caller.scope).await?;
    let (author, org) = ever_ops_domain_time_logs::author(&mut tx, caller.provider_id, id).await?;
    let (me, anyone) = writer(&mut tx, &caller).await?;
    if Some(author) != me && !anyone {
        return Err(Problem::scope_missing("provider.engagements.write"));
    }
    let (was, log) =
        ever_ops_domain_time_logs::patch(&mut tx, caller.provider_id, id, &body).await?;
    let before = json!({ "started_at": was.started_at.unix_timestamp(), "ended_at": was.ended_at.unix_timestamp(),
        "minutes": was.minutes, "status": was.status,
        "dispute": was.dispute.as_ref().map(|d| json!({ "minutes": d.minutes, "reason": d.reason })) });
    let after = json!({ "time_log_id": id, "engagement_id": log.engagement_id, "minutes": log.minutes,
        "status": log.status });
    ever_ops_db::events::audit(
        &mut tx,
        &Audit {
            org_id: Some(org),
            provider_id: Some(caller.provider_id),
            actor_kind: ActorKind::ProviderMember,
            actor_id: caller.principal_id(),
            scope: Some(if anyone {
                "provider.engagements.write"
            } else {
                "provider.console.operate"
            }),
            action: "time_log.corrected",
            target_kind: "time_log",
            target_id: id.to_string(),
            before: Some(before),
            after: Some(after.clone()),
            request_id: caller.request_id.as_deref(),
        },
    )
    .await?;
    ever_ops_db::events::emit(
        &mut tx,
        &format!("engagement:{}:time-logs", log.engagement_id),
        "time_log.corrected",
        &after,
    )
    .await?;
    tx.commit().await?;
    Ok(Json(log))
}

/// The operations of this module.
pub(crate) fn routes() -> OpenApiRouter<ApiState> {
    OpenApiRouter::new()
        .routes(routes!(client_logs))
        .routes(routes!(client_summary))
        .routes(routes!(approve))
        .routes(routes!(dispute))
        .routes(routes!(provider_logs, create_log))
        .routes(routes!(patch_log))
}
