// SPDX-License-Identifier: Apache-2.0
//! Hours, balances and the provider's payouts, read-only (api-spec §5.2, §5A.4, §5A.6). Minutes
//! everywhere a buyer looks; money only on the provider's own statements (pass-through, never a
//! buyer price, never an Ever Ops fee).

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use ever_ops_domain_engagements::Side;
use ever_ops_domain_payouts::{PayoutStatement, ProviderBalance};
use ever_ops_domain_usage::{EngagementHours, HoursBalance, HoursQuery, UsageError};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;

use crate::ApiState;
use crate::caller::{ClientCaller, ProviderCaller};
use crate::problem::Problem;
use crate::routes::Page;

impl From<UsageError> for Problem {
    fn from(err: UsageError) -> Self {
        match err {
            UsageError::NotFound => Self::not_found(),
            UsageError::Invalid(field, code, msg) => Self::invalid(field, code, msg),
            UsageError::Db(e) => Self::internal(&e),
        }
    }
}

async fn customer_side(
    tx: &mut sqlx::PgConnection,
    caller: &ClientCaller,
    id: Uuid,
) -> Result<Side, Problem> {
    let org = ever_ops_domain_engagements::org_of(tx, id).await?;
    if caller.role_in(org).is_none() {
        return Err(Problem::not_found());
    }
    Ok(Side::Customer(org))
}

/// The engagement's billable minutes per day and per instance (key: `billing:read`).
#[utoipa::path(get, path = "/v1/client/engagements/{id}/hours", tag = "client",
    security(("session" = []), ("customer_key" = [])), params(("id" = Uuid, Path), HoursQuery),
    responses((status = 200, body = EngagementHours), (status = 401, body = Problem), (status = 403, body = Problem),
              (status = 404, body = Problem), (status = 422, body = Problem)))]
pub(crate) async fn client_hours(
    State(state): State<ApiState>,
    caller: ClientCaller,
    Path(id): Path<Uuid>,
    Query(q): Query<HoursQuery>,
) -> Result<Json<EngagementHours>, Problem> {
    caller.require_key_scope("billing:read")?;
    let mut tx = ever_ops_db::tenant_tx(&state.inner.app, &caller.scope).await?;
    let side = customer_side(&mut tx, &caller, id).await?;
    let h = ever_ops_domain_usage::hours(&mut tx, side, id, &q).await?;
    tx.commit().await?;
    Ok(Json(h))
}

/// The engagement's minute pools (key: `billing:read`). No money: buying is Ever Now's
/// (`buy_more_url`); a direct engagement is billed by its provider outside Ever Ops.
#[utoipa::path(get, path = "/v1/client/engagements/{id}/balance", tag = "client",
    security(("session" = []), ("customer_key" = [])), params(("id" = Uuid, Path)),
    responses((status = 200, body = HoursBalance), (status = 401, body = Problem), (status = 403, body = Problem),
              (status = 404, body = Problem)))]
pub(crate) async fn client_balance(
    State(state): State<ApiState>,
    caller: ClientCaller,
    Path(id): Path<Uuid>,
) -> Result<Json<HoursBalance>, Problem> {
    caller.require_key_scope("billing:read")?;
    let mut tx = ever_ops_db::tenant_tx(&state.inner.app, &caller.scope).await?;
    let side = customer_side(&mut tx, &caller, id).await?;
    let b = ever_ops_domain_usage::balance(&mut tx, side, id).await?;
    tx.commit().await?;
    Ok(Json(b))
}

/// The hours of one of the provider's engagements (`provider.engagements.read`).
#[utoipa::path(get, path = "/v1/provider/{provider}/engagements/{id}/hours", tag = "provider",
    security(("session" = []), ("provider_key" = [])), params(("provider" = String, Path), ("id" = Uuid, Path), HoursQuery),
    responses((status = 200, body = EngagementHours), (status = 403, body = Problem), (status = 404, body = Problem),
              (status = 422, body = Problem)))]
pub(crate) async fn provider_hours(
    State(state): State<ApiState>,
    caller: ProviderCaller,
    Path((_p, id)): Path<(String, Uuid)>,
    Query(q): Query<HoursQuery>,
) -> Result<Json<EngagementHours>, Problem> {
    caller.require("provider.engagements.read")?;
    let mut tx = ever_ops_db::tenant_tx(&state.inner.app, &caller.scope).await?;
    let h =
        ever_ops_domain_usage::hours(&mut tx, Side::Provider(caller.provider_id), id, &q).await?;
    tx.commit().await?;
    Ok(Json(h))
}

/// The minute pools of one of the provider's engagements (`provider.engagements.read`).
#[utoipa::path(get, path = "/v1/provider/{provider}/engagements/{id}/balance", tag = "provider",
    security(("session" = []), ("provider_key" = [])), params(("provider" = String, Path), ("id" = Uuid, Path)),
    responses((status = 200, body = HoursBalance), (status = 403, body = Problem), (status = 404, body = Problem)))]
pub(crate) async fn provider_engagement_balance(
    State(state): State<ApiState>,
    caller: ProviderCaller,
    Path((_p, id)): Path<(String, Uuid)>,
) -> Result<Json<HoursBalance>, Problem> {
    caller.require("provider.engagements.read")?;
    let mut tx = ever_ops_db::tenant_tx(&state.inner.app, &caller.scope).await?;
    let b = ever_ops_domain_usage::balance(&mut tx, Side::Provider(caller.provider_id), id).await?;
    tx.commit().await?;
    Ok(Json(b))
}

/// The provider's ledger balance: payable, holdback, receivable (`provider.payouts.read`).
#[utoipa::path(get, path = "/v1/provider/{provider}/balance", tag = "provider",
    security(("session" = []), ("provider_key" = [])), params(("provider" = String, Path)),
    responses((status = 200, body = ProviderBalance), (status = 403, body = Problem)))]
pub(crate) async fn provider_balance(
    State(state): State<ApiState>,
    caller: ProviderCaller,
) -> Result<Json<ProviderBalance>, Problem> {
    caller.require("provider.payouts.read")?;
    let mut sys = state.inner.sys.acquire().await?;
    let b = ever_ops_domain_payouts::balance(&mut sys, caller.provider_id).await?;
    Ok(Json(b))
}

/// The provider's payout statements, newest first (`provider.payouts.read`).
#[utoipa::path(get, path = "/v1/provider/{provider}/payout-statements", tag = "provider",
    security(("session" = []), ("provider_key" = [])), params(("provider" = String, Path)),
    responses((status = 200, body = Page<PayoutStatement>), (status = 403, body = Problem)))]
pub(crate) async fn payout_statements(
    State(state): State<ApiState>,
    caller: ProviderCaller,
) -> Result<Json<Page<PayoutStatement>>, Problem> {
    caller.require("provider.payouts.read")?;
    let mut tx = ever_ops_db::tenant_tx(&state.inner.app, &caller.scope).await?;
    let items = ever_ops_domain_payouts::statements(&mut tx, caller.provider_id).await?;
    tx.commit().await?;
    Ok(Json(Page::all(items)))
}

/// One payout statement of the provider (`provider.payouts.read`).
#[utoipa::path(get, path = "/v1/provider/{provider}/payout-statements/{id}", tag = "provider",
    security(("session" = []), ("provider_key" = [])), params(("provider" = String, Path), ("id" = Uuid, Path)),
    responses((status = 200, body = PayoutStatement), (status = 403, body = Problem), (status = 404, body = Problem)))]
pub(crate) async fn payout_statement(
    State(state): State<ApiState>,
    caller: ProviderCaller,
    Path((_p, id)): Path<(String, Uuid)>,
) -> Result<Json<PayoutStatement>, Problem> {
    caller.require("provider.payouts.read")?;
    let mut tx = ever_ops_db::tenant_tx(&state.inner.app, &caller.scope).await?;
    let s = ever_ops_domain_payouts::statement(&mut tx, caller.provider_id, id).await?;
    tx.commit().await?;
    s.map(Json).ok_or_else(Problem::not_found)
}

/// The operations of this module.
pub(crate) fn routes() -> OpenApiRouter<ApiState> {
    OpenApiRouter::new()
        .routes(routes!(client_hours))
        .routes(routes!(client_balance))
        .routes(routes!(provider_hours))
        .routes(routes!(provider_engagement_balance))
        .routes(routes!(provider_balance))
        .routes(routes!(payout_statements))
        .routes(routes!(payout_statement))
}

#[allow(dead_code)]
const _: StatusCode = StatusCode::OK;
