// SPDX-License-Identifier: Apache-2.0
//! The work an engagement's agents did (api-spec §5.2 tasks / diary / daily reports, §5A.4 provider reads,
//! §5A.5 console reads and daily-report drafts): customers read tasks with their client-safe events, the
//! diary hour buckets and the sent daily reports; the provider reads the same with its operator notes and
//! drafts, and its operators edit (`If-Match`) and send the day's report.

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use ever_ops_db::events::{ActorKind, Audit, WebhookOwner};
use ever_ops_domain_diary::{
    DailyReport, DiaryFilter, DiaryHour, ReportEdit, ReportFilter, Side, Task, TaskFilter,
    WorkError,
};
use serde_json::json;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;

use crate::ApiState;
use crate::caller::{ClientCaller, ProviderCaller};
use crate::problem::Problem;
use crate::revision::IfMatch;
use crate::routes::{Body, Page};

impl From<WorkError> for Problem {
    fn from(err: WorkError) -> Self {
        match err {
            WorkError::NotFound => Self::not_found(),
            WorkError::Invalid(field, code, msg) => Self::invalid(field, code, msg),
            WorkError::Stale(rev) => Self::stale(&rev),
            WorkError::InvalidState(msg) => {
                Self::new(StatusCode::CONFLICT, "invalid_state", "Not in this state").detail(msg)
            }
            WorkError::Db(e) => Self::internal(&e),
        }
    }
}

// ── customer ─────────────────────────────────────────────────────────────────────────────────────

/// The org's tasks (any member; key: `tasks:read`), newest first.
#[utoipa::path(get, path = "/v1/client/orgs/{org}/tasks", tag = "client",
    security(("session" = []), ("customer_key" = [])), params(("org" = Uuid, Path), TaskFilter),
    responses((status = 200, body = Page<Task>), (status = 401, body = Problem), (status = 403, body = Problem),
              (status = 404, body = Problem), (status = 422, body = Problem)))]
pub(crate) async fn client_tasks(
    State(state): State<ApiState>,
    caller: ClientCaller,
    Path(org): Path<Uuid>,
    Query(f): Query<TaskFilter>,
) -> Result<Json<Page<Task>>, Problem> {
    if caller.role_in(org).is_none() {
        return Err(Problem::not_found());
    }
    caller.require_key_scope("tasks:read")?;
    let mut tx = ever_ops_db::tenant_tx(&state.inner.app, &caller.scope).await?;
    let items = ever_ops_domain_diary::tasks(&mut tx, Side::Customer(org), &f).await?;
    tx.commit().await?;
    Ok(Json(Page::all(items)))
}

/// One task with its client-safe events.
#[utoipa::path(get, path = "/v1/client/tasks/{id}", tag = "client",
    security(("session" = []), ("customer_key" = [])), params(("id" = Uuid, Path)),
    responses((status = 200, body = Task), (status = 401, body = Problem), (status = 403, body = Problem),
              (status = 404, body = Problem)))]
pub(crate) async fn client_task(
    State(state): State<ApiState>,
    caller: ClientCaller,
    Path(id): Path<Uuid>,
) -> Result<Json<Task>, Problem> {
    caller.require_key_scope("tasks:read")?;
    let mut tx = ever_ops_db::tenant_tx(&state.inner.app, &caller.scope).await?;
    let org = ever_ops_domain_diary::task_org(&mut tx, id).await?;
    if caller.role_in(org).is_none() {
        return Err(Problem::not_found());
    }
    let t = ever_ops_domain_diary::task(&mut tx, Side::Customer(org), id, false).await?;
    tx.commit().await?;
    Ok(Json(t))
}

/// An instance's diary: one bucket per hour with activity (any member; key: `diary:read`).
#[utoipa::path(get, path = "/v1/client/instances/{id}/diary", tag = "client",
    security(("session" = []), ("customer_key" = [])), params(("id" = Uuid, Path), DiaryFilter),
    responses((status = 200, body = Page<DiaryHour>), (status = 401, body = Problem), (status = 403, body = Problem),
              (status = 404, body = Problem), (status = 422, body = Problem)))]
pub(crate) async fn client_diary(
    State(state): State<ApiState>,
    caller: ClientCaller,
    Path(id): Path<Uuid>,
    Query(f): Query<DiaryFilter>,
) -> Result<Json<Page<DiaryHour>>, Problem> {
    caller.require_key_scope("diary:read")?;
    let mut tx = ever_ops_db::tenant_tx(&state.inner.app, &caller.scope).await?;
    let org: Uuid = sqlx::query_scalar(
        "SELECT org_id FROM agent_instances WHERE id = $1 AND org_id = ANY (app_org_ids())",
    )
    .bind(id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(Problem::not_found)?;
    if caller.role_in(org).is_none() {
        return Err(Problem::not_found());
    }
    let items = ever_ops_domain_diary::diary(&mut tx, Side::Customer(org), id, &f, false).await?;
    tx.commit().await?;
    Ok(Json(Page::all(items)))
}

/// The org's sent daily reports (any member; key: `diary:read`).
#[utoipa::path(get, path = "/v1/client/orgs/{org}/daily-reports", tag = "client",
    security(("session" = []), ("customer_key" = [])), params(("org" = Uuid, Path), ReportFilter),
    responses((status = 200, body = Page<DailyReport>), (status = 401, body = Problem), (status = 403, body = Problem),
              (status = 404, body = Problem), (status = 422, body = Problem)))]
pub(crate) async fn client_reports(
    State(state): State<ApiState>,
    caller: ClientCaller,
    Path(org): Path<Uuid>,
    Query(f): Query<ReportFilter>,
) -> Result<Json<Page<DailyReport>>, Problem> {
    if caller.role_in(org).is_none() {
        return Err(Problem::not_found());
    }
    caller.require_key_scope("diary:read")?;
    let mut tx = ever_ops_db::tenant_tx(&state.inner.app, &caller.scope).await?;
    let items = ever_ops_domain_diary::reports(&mut tx, Side::Customer(org), &f).await?;
    tx.commit().await?;
    Ok(Json(Page::all(items)))
}

// ── provider ─────────────────────────────────────────────────────────────────────────────────────

/// The tasks of one engagement (`provider.engagements.read`).
#[utoipa::path(get, path = "/v1/provider/{provider}/engagements/{id}/tasks", tag = "provider",
    security(("session" = []), ("provider_key" = [])),
    params(("provider" = String, Path), ("id" = Uuid, Path), TaskFilter),
    responses((status = 200, body = Page<Task>), (status = 403, body = Problem), (status = 404, body = Problem),
              (status = 422, body = Problem)))]
pub(crate) async fn provider_tasks(
    State(state): State<ApiState>,
    caller: ProviderCaller,
    Path((_p, id)): Path<(String, Uuid)>,
    Query(mut f): Query<TaskFilter>,
) -> Result<Json<Page<Task>>, Problem> {
    caller.require("provider.engagements.read")?;
    let mut tx = ever_ops_db::tenant_tx(&state.inner.app, &caller.scope).await?;
    ever_ops_domain_engagements::gate::org_for_provider(&mut tx, caller.provider_id, id).await?;
    f.engagement = Some(id);
    let items =
        ever_ops_domain_diary::tasks(&mut tx, Side::Provider(caller.provider_id), &f).await?;
    tx.commit().await?;
    Ok(Json(Page::all(items)))
}

/// One task: every event for the provider's console (`provider.console.operate`), the client-safe view
/// otherwise (`provider.engagements.read`: billing members and keys see what the customer sees).
#[utoipa::path(get, path = "/v1/provider/{provider}/tasks/{id}", tag = "provider",
    security(("session" = []), ("provider_key" = [])), params(("provider" = String, Path), ("id" = Uuid, Path)),
    responses((status = 200, body = Task), (status = 403, body = Problem), (status = 404, body = Problem)))]
pub(crate) async fn provider_task(
    State(state): State<ApiState>,
    caller: ProviderCaller,
    Path((_p, id)): Path<(String, Uuid)>,
) -> Result<Json<Task>, Problem> {
    caller.require("provider.engagements.read")?;
    let full = caller.require("provider.console.operate").is_ok();
    let mut tx = ever_ops_db::tenant_tx(&state.inner.app, &caller.scope).await?;
    let t =
        ever_ops_domain_diary::task(&mut tx, Side::Provider(caller.provider_id), id, full).await?;
    tx.commit().await?;
    Ok(Json(t))
}

/// An instance's diary (`provider.engagements.read`); the operator notes for the console only
/// (`provider.console.operate`).
#[utoipa::path(get, path = "/v1/provider/{provider}/instances/{id}/diary", tag = "provider",
    security(("session" = []), ("provider_key" = [])),
    params(("provider" = String, Path), ("id" = Uuid, Path), DiaryFilter),
    responses((status = 200, body = Page<DiaryHour>), (status = 403, body = Problem), (status = 404, body = Problem),
              (status = 422, body = Problem)))]
pub(crate) async fn provider_diary(
    State(state): State<ApiState>,
    caller: ProviderCaller,
    Path((_p, id)): Path<(String, Uuid)>,
    Query(f): Query<DiaryFilter>,
) -> Result<Json<Page<DiaryHour>>, Problem> {
    caller.require("provider.engagements.read")?;
    let full = caller.require("provider.console.operate").is_ok();
    let mut tx = ever_ops_db::tenant_tx(&state.inner.app, &caller.scope).await?;
    let items =
        ever_ops_domain_diary::diary(&mut tx, Side::Provider(caller.provider_id), id, &f, full)
            .await?;
    tx.commit().await?;
    Ok(Json(Page::all(items)))
}

/// The provider's daily reports, drafts and sent (`provider.console.operate`).
#[utoipa::path(get, path = "/v1/provider/{provider}/console/daily-reports", tag = "provider",
    security(("session" = [])), params(("provider" = String, Path), ReportFilter),
    responses((status = 200, body = Page<DailyReport>), (status = 403, body = Problem), (status = 422, body = Problem)))]
pub(crate) async fn console_reports(
    State(state): State<ApiState>,
    caller: ProviderCaller,
    Query(f): Query<ReportFilter>,
) -> Result<Json<Page<DailyReport>>, Problem> {
    caller.require("provider.console.operate")?;
    let mut tx = ever_ops_db::tenant_tx(&state.inner.app, &caller.scope).await?;
    let items =
        ever_ops_domain_diary::reports(&mut tx, Side::Provider(caller.provider_id), &f).await?;
    tx.commit().await?;
    Ok(Json(Page::all(items)))
}

/// One daily report (`provider.console.operate`).
#[utoipa::path(get, path = "/v1/provider/{provider}/console/daily-reports/{id}", tag = "provider",
    security(("session" = [])), params(("provider" = String, Path), ("id" = Uuid, Path)),
    responses((status = 200, body = DailyReport), (status = 403, body = Problem), (status = 404, body = Problem)))]
pub(crate) async fn console_report(
    State(state): State<ApiState>,
    caller: ProviderCaller,
    Path((_p, id)): Path<(String, Uuid)>,
) -> Result<Json<DailyReport>, Problem> {
    caller.require("provider.console.operate")?;
    let mut tx = ever_ops_db::tenant_tx(&state.inner.app, &caller.scope).await?;
    let r = ever_ops_domain_diary::provider_report(&mut tx, caller.provider_id, id).await?;
    tx.commit().await?;
    Ok(Json(r))
}

/// Who may write a report: an owner or admin of the provider, the engagement's lead operator, or (edits,
/// and sending a solo engagement's report) an operator assigned to one of its instances — a team report is
/// sent by its lead or an admin (operator-console spec §2.3, §7.4). Returns the caller's person.
async fn report_writer(
    tx: &mut sqlx::PgConnection,
    caller: &ProviderCaller,
    id: Uuid,
    sending: bool,
) -> Result<Uuid, Problem> {
    let me = caller.person()?.user_id;
    let Some((person, admin)) =
        ever_ops_domain_approvals::person_of(tx, caller.provider_id, me).await?
    else {
        return Err(Problem::new(
            StatusCode::FORBIDDEN,
            "not_an_operator",
            "Only an operator of this provider writes the daily report",
        ));
    };
    let (team, lead, assigned) =
        ever_ops_domain_diary::report_role(tx, caller.provider_id, id, person).await?;
    let allowed = admin || lead || (assigned && !(sending && team));
    if !allowed {
        return Err(Problem::new(
            StatusCode::FORBIDDEN,
            "not_assigned",
            if sending && team {
                "A team's report is sent by its lead or an admin"
            } else {
                "Only the engagement's operators, its lead or an admin write this report"
            },
        ));
    }
    Ok(person)
}

/// Edits a draft (`If-Match` = its `rev`; `provider.console.operate`; the engagement's operators, its
/// lead or an admin); the edit is audited.
#[utoipa::path(patch, path = "/v1/provider/{provider}/console/daily-reports/{id}", tag = "provider",
    security(("session" = [])),
    params(("provider" = String, Path), ("id" = Uuid, Path), ("If-Match" = String, Header, description = "the report's `rev`")),
    request_body = ReportEdit,
    responses((status = 200, body = DailyReport), (status = 403, body = Problem), (status = 404, body = Problem),
              (status = 409, body = Problem), (status = 422, body = Problem), (status = 428, body = Problem)))]
pub(crate) async fn console_edit_report(
    State(state): State<ApiState>,
    caller: ProviderCaller,
    Path((_p, id)): Path<(String, Uuid)>,
    if_match: IfMatch,
    Body(body): Body<ReportEdit>,
) -> Result<Json<DailyReport>, Problem> {
    caller.require("provider.console.operate")?;
    caller.require_writable()?;
    let mut tx = ever_ops_db::tenant_tx(&state.inner.app, &caller.scope).await?;
    report_writer(&mut tx, &caller, id, false).await?;
    let r = ever_ops_domain_diary::edit_report(&mut tx, caller.provider_id, id, &if_match.0, &body)
        .await?;
    ever_ops_db::events::audit(
        &mut tx,
        &Audit {
            org_id: None,
            provider_id: Some(caller.provider_id),
            actor_kind: ActorKind::ProviderMember,
            actor_id: caller.principal_id(),
            scope: Some("provider.console.operate"),
            action: "report.edited",
            target_kind: "daily_report",
            target_id: id.to_string(),
            before: Some(json!({ "rev": if_match.0 })),
            after: Some(json!({ "rev": r.rev, "engagement_id": r.engagement_id })),
            request_id: caller.request_id.as_deref(),
        },
    )
    .await?;
    tx.commit().await?;
    Ok(Json(r))
}

/// Sends the day's report as previewed (`If-Match` = its `rev`; `provider.console.operate`; the
/// engagement's lead or an admin — and for a solo engagement its assigned operator): the customer reads
/// it from now on; the worker posts it to the customer's channels and the e-mail digest.
#[utoipa::path(post, path = "/v1/provider/{provider}/console/daily-reports/{id}/send", tag = "provider",
    security(("session" = [])),
    params(("provider" = String, Path), ("id" = Uuid, Path), ("If-Match" = String, Header, description = "the report's `rev`")),
    responses((status = 200, body = DailyReport), (status = 403, body = Problem), (status = 404, body = Problem),
              (status = 409, body = Problem), (status = 428, body = Problem)))]
pub(crate) async fn console_send_report(
    State(state): State<ApiState>,
    caller: ProviderCaller,
    Path((_p, id)): Path<(String, Uuid)>,
    if_match: IfMatch,
) -> Result<Json<DailyReport>, Problem> {
    caller.require("provider.console.operate")?;
    caller.require_writable()?;
    let mut tx = ever_ops_db::tenant_tx(&state.inner.app, &caller.scope).await?;
    let person = report_writer(&mut tx, &caller, id, true).await?;
    let (r, org) =
        ever_ops_domain_diary::send_report(&mut tx, caller.provider_id, id, &if_match.0, person)
            .await?;
    let after =
        json!({ "report_id": id, "engagement_id": r.engagement_id, "report_date": r.report_date });
    ever_ops_db::events::audit(
        &mut tx,
        &Audit {
            org_id: Some(org),
            provider_id: Some(caller.provider_id),
            actor_kind: ActorKind::ProviderMember,
            actor_id: caller.principal_id(),
            scope: Some("provider.console.operate"),
            action: "daily_report.sent",
            target_kind: "daily_report",
            target_id: id.to_string(),
            before: None,
            after: Some(after.clone()),
            request_id: caller.request_id.as_deref(),
        },
    )
    .await?;
    ever_ops_db::events::emit(&mut tx, &format!("org:{org}"), "daily_report.sent", &after).await?;
    ever_ops_db::events::webhook(
        &mut tx,
        WebhookOwner::Org(org),
        Some(caller.provider_id),
        "daily_report.sent",
        &after,
    )
    .await?;
    tx.commit().await?;
    Ok(Json(r))
}

/// The operations of this module.
pub(crate) fn routes() -> OpenApiRouter<ApiState> {
    OpenApiRouter::new()
        .routes(routes!(client_tasks))
        .routes(routes!(client_task))
        .routes(routes!(client_diary))
        .routes(routes!(client_reports))
        .routes(routes!(provider_tasks))
        .routes(routes!(provider_task))
        .routes(routes!(provider_diary))
        .routes(routes!(console_reports))
        .routes(routes!(console_report, console_edit_report))
        .routes(routes!(console_send_report))
}
