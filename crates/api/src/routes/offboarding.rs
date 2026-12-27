// SPDX-License-Identifier: Apache-2.0
//! An ended engagement's offboarding record (runbooks/engagement-lifecycle.md §5; provider-front-handoff-spec
//! §3.3; `docs/specs/offboarding-spec.md`): the eight steps with who moves each, what was done and when.
//!
//! - The client and the provider **read** it (`GET …/engagements/{id}/offboarding`).
//! - A provider member **marks** the steps only a person can do — `notice`, `handover`, `export`
//!   (`provider.console.operate`).
//! - Ever Ops staff **confirm the retention wipe** as the second person, once the retention period is over
//!   (`platform.engagements.write`, a factor presented in the last five minutes).
//!
//! Every other step is the worker's (`engagement.offboard`). No route here deletes anything.

use axum::Json;
use axum::extract::{Path, State};
use ever_ops_domain_engagements::Side;
use ever_ops_domain_engagements::offboarding::{self, Marker, Offboarding, StepMark};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;

use crate::ApiState;
use crate::caller::{ClientCaller, ProviderCaller, StaffCaller};
use crate::problem::Problem;
use crate::routes::Body;

/// The offboarding record of one of the caller's engagements (`state: not_started` with no steps while the
/// engagement has not ended; `404` for any other engagement).
#[utoipa::path(get, path = "/v1/client/engagements/{id}/offboarding", tag = "client",
    security(("session" = []), ("customer_key" = [])), params(("id" = Uuid, Path)),
    responses((status = 200, body = Offboarding), (status = 401, body = Problem), (status = 403, body = Problem),
              (status = 404, body = Problem)))]
pub(crate) async fn client_offboarding(
    State(state): State<ApiState>,
    caller: ClientCaller,
    Path(id): Path<Uuid>,
) -> Result<Json<Offboarding>, Problem> {
    caller.require_key_scope("engagements:read")?;
    let mut tx = ever_ops_db::tenant_tx(&state.inner.app, &caller.scope).await?;
    let org = ever_ops_domain_engagements::org_of(&mut tx, id).await?;
    if caller.role_in(org).is_none() {
        return Err(Problem::not_found());
    }
    let record = offboarding::read(&mut tx, Side::Customer(org), id).await?;
    tx.commit().await?;
    Ok(Json(record))
}

/// The offboarding record of one of the provider's engagements.
#[utoipa::path(get, path = "/v1/provider/{provider}/engagements/{id}/offboarding", tag = "provider",
    security(("session" = []), ("provider_key" = [])), params(("provider" = String, Path), ("id" = Uuid, Path)),
    responses((status = 200, body = Offboarding), (status = 403, body = Problem), (status = 404, body = Problem)))]
pub(crate) async fn provider_offboarding(
    State(state): State<ApiState>,
    caller: ProviderCaller,
    Path((_p, id)): Path<(String, Uuid)>,
) -> Result<Json<Offboarding>, Problem> {
    caller.require("provider.engagements.read")?;
    let mut tx = ever_ops_db::tenant_tx(&state.inner.app, &caller.scope).await?;
    let record = offboarding::read(&mut tx, Side::Provider(caller.provider_id), id).await?;
    tx.commit().await?;
    Ok(Json(record))
}

/// An operator marks a step only a person can do: `notice`, `handover` or `export` (`done`; the export may be
/// `skipped` when the client asked for none). Marking a step that is already in that state answers the record
/// again; a system step, the staff's step or a different second mark is `409 invalid_state`.
#[utoipa::path(post, path = "/v1/provider/{provider}/engagements/{id}/offboarding/{step}", tag = "provider",
    security(("session" = [])),
    params(("provider" = String, Path), ("id" = Uuid, Path), ("step" = String, Path)),
    request_body = StepMark,
    responses((status = 200, body = Offboarding), (status = 403, body = Problem), (status = 404, body = Problem),
              (status = 409, body = Problem), (status = 422, body = Problem)))]
pub(crate) async fn provider_mark(
    State(state): State<ApiState>,
    caller: ProviderCaller,
    Path((_p, id, step)): Path<(String, Uuid, String)>,
    Body(body): Body<StepMark>,
) -> Result<Json<Offboarding>, Problem> {
    caller.require("provider.console.operate")?;
    caller.require_writable()?;
    let user = caller.person()?.user_id;
    let record = offboarding::mark(
        &state.inner.sys,
        &state.inner.cfg.brand_name,
        id,
        &step,
        Marker::Operator {
            provider: caller.provider_id,
            user,
        },
        &body,
        caller.request_id.as_deref(),
    )
    .await?;
    Ok(Json(record))
}

/// Staff confirm the retention wipe of an ended engagement as the second person (`platform.engagements.write`,
/// a factor presented in the last five minutes): only `retention_wipe`, only once the machines are archived and
/// the retention period is over (`409 invalid_state` before).
#[utoipa::path(post, path = "/v1/staff/engagements/{id}/offboarding/{step}", tag = "staff",
    security(("staff_session" = [])), params(("id" = Uuid, Path), ("step" = String, Path)),
    request_body = StepMark,
    responses((status = 200, body = Offboarding), (status = 401, body = Problem), (status = 403, body = Problem),
              (status = 404, body = Problem), (status = 409, body = Problem), (status = 422, body = Problem)))]
pub(crate) async fn staff_mark(
    State(state): State<ApiState>,
    caller: StaffCaller,
    Path((id, step)): Path<(Uuid, String)>,
    Body(body): Body<StepMark>,
) -> Result<Json<Offboarding>, Problem> {
    caller.require("platform.engagements.write")?;
    caller.require_fresh_factor()?;
    let record = offboarding::mark(
        &state.inner.sys,
        &state.inner.cfg.brand_name,
        id,
        &step,
        Marker::Staff {
            user: caller.ctx.principal.user_id,
        },
        &body,
        caller.request_id.as_deref(),
    )
    .await?;
    Ok(Json(record))
}

/// The offboarding operations.
pub(crate) fn routes() -> OpenApiRouter<ApiState> {
    OpenApiRouter::new()
        .routes(routes!(client_offboarding))
        .routes(routes!(provider_offboarding))
        .routes(routes!(provider_mark))
        .routes(routes!(staff_mark))
}
