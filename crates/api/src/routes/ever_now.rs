// SPDX-License-Identifier: Apache-2.0
//! "List on Ever Now" (api-spec §5A.2a; catalogue-spec §2, §9.2; integrations-spec §1.4–§1.5): the
//! provider links its Ever Now **seller workspace** (`ever-now-fake` stands in for it in tests and
//! local stacks), then lists its humans, agents and teams — one account and handle each — and reads
//! the listing back. **No route here accepts a price**: Ever Ops pushes operational facts only;
//! prices, discounts, billing mode and availability are entered in Ever Now's console and mirrored
//! back with `read_at`.
//!
//! Every route answers `404 feature_disabled` unless the instance enables `ever_now.seller_workspace`
//! and is configured (`EVER_OPS_EVER_NOW_URL`, `EVER_OPS_CONNECTORS_KEK`); the profile is resolved first, so
//! another provider's slug answers `404 not_found` either way (T10).

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use ever_ops_db::events::{ActorKind, Audit};
use ever_ops_domain_catalog::evernow::{LinkWorkspace, Listed, WorkspaceLink};
use ever_ops_domain_catalog::mirror::ListingMirror;
use ever_ops_domain_engagements::purchases::{EverNowSale, SaleFilter};
use ever_ops_plugin_api::EVER_NOW_SELLER_WORKSPACE;
use serde::Serialize;
use serde_json::{Value, json};
use utoipa::ToSchema;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use crate::ApiState;
use crate::caller::{ProviderCaller, StaffCaller};
use crate::idempotency::{self, Claim, IdempotencyKey};
use crate::problem::Problem;
use crate::routes::{Body, Page};

/// Ever Now's seller console for one profile (api-spec §5A.2 `…/prices` and §5A.2a `GET …/listings`: "a link
/// to Ever Now's seller console for editing prices, discounts and availability there"):
/// `<EVER_OPS_EVER_NOW_URL>/console/accounts/<handle>`, or the console's home while the profile is not listed.
/// Ever Now's seller-workspace API names no console path; this default is Ever Ops's own
/// (`docs/provider-portal/README.md`, "Seller console links").
/// `None` when the instance has no Ever Now (a self-host running operations only).
pub(crate) fn console_url(state: &ApiState, handle: Option<&str>) -> Option<String> {
    let base = state
        .inner
        .cfg
        .ever_now_url
        .as_deref()?
        .trim_end_matches('/');
    Some(handle.map_or_else(
        || format!("{base}/console"),
        |h| format!("{base}/console/accounts/{h}"),
    ))
}

/// The instance's Ever Now settings, or the refusal.
fn configured(state: &ApiState) -> Result<(String, ever_ops_auth::sealed::SealKey), Problem> {
    if !state.inner.host.enabled(EVER_NOW_SELLER_WORKSPACE) {
        return Err(Problem::feature_disabled(EVER_NOW_SELLER_WORKSPACE.name));
    }
    match (
        &state.inner.cfg.ever_now_url,
        &state.inner.cfg.connectors_kek,
    ) {
        (Some(url), Some(kek)) => Ok((url.clone(), kek.clone())),
        _ => Err(Problem::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "not_configured",
            "This instance has no Ever Now URL or connectors key (EVER_OPS_EVER_NOW_URL, EVER_OPS_CONNECTORS_KEK)",
        )),
    }
}

async fn record(
    tx: &mut sqlx::PgConnection,
    caller: &ProviderCaller,
    action: &str,
    kind: &str,
    target: String,
    after: Value,
) -> Result<(), Problem> {
    ever_ops_db::events::audit(
        tx,
        &Audit {
            org_id: None,
            provider_id: Some(caller.provider_id),
            actor_kind: ActorKind::ProviderMember,
            actor_id: caller.principal_id(),
            scope: Some("provider.catalog.publish"),
            action,
            target_kind: kind,
            target_id: target,
            before: None,
            after: Some(after.clone()),
            request_id: caller.request_id.as_deref(),
        },
    )
    .await?;
    ever_ops_db::events::emit(
        tx,
        &format!("provider:{}", caller.provider_id),
        action,
        &after,
    )
    .await?;
    Ok(())
}

/// The provider's Ever Now seller workspace link (never the credential).
#[utoipa::path(get, path = "/v1/provider/{provider}/ever-now/workspace", tag = "provider",
    security(("session" = []), ("provider_key" = [])), params(("provider" = String, Path)),
    responses((status = 200, body = WorkspaceLink), (status = 403, body = Problem), (status = 404, body = Problem)))]
pub(crate) async fn get_workspace(
    State(state): State<ApiState>,
    caller: ProviderCaller,
) -> Result<Json<WorkspaceLink>, Problem> {
    configured(&state)?;
    let mut tx = ever_ops_db::tenant_tx(&state.inner.app, &caller.scope).await?;
    let link = ever_ops_domain_catalog::evernow::workspace(&mut tx, caller.provider_id).await?;
    tx.commit().await?;
    Ok(Json(link))
}

/// Links the provider's Ever Now seller workspace (a `provider_owner` with a fresh second factor — never
/// a key): Ever Ops checks the credential with Ever Now, registers its webhook endpoint
/// (`<hooks>/v1/webhooks/ever-now/{workspace_id}`), and seals the credential and the signing secret under
/// the instance's connectors key. The credential is never answered back. Re-linking the same workspace
/// (a rotated credential) keeps the registered webhook; another workspace is refused (`409`) while
/// profiles are still listed on the current one.
#[utoipa::path(put, path = "/v1/provider/{provider}/ever-now/workspace", tag = "provider",
    security(("session" = [])), params(("provider" = String, Path)), request_body = LinkWorkspace,
    responses((status = 200, body = WorkspaceLink), (status = 403, body = Problem), (status = 404, body = Problem),
              (status = 409, body = Problem), (status = 422, body = Problem), (status = 503, body = Problem)))]
pub(crate) async fn put_workspace(
    State(state): State<ApiState>,
    caller: ProviderCaller,
    Body(body): Body<LinkWorkspace>,
) -> Result<Json<WorkspaceLink>, Problem> {
    let (url, kek) = configured(&state)?;
    caller.require("provider.catalog.publish")?;
    caller.require_writable()?;
    let user = caller.require_owner()?.user_id;
    caller.require_fresh_factor()?;
    let api = ever_ops_plugin_evernow::EverNowHttp::new(&url, &body.credential).map_err(|e| {
        Problem::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "upstream_unavailable",
            e.to_string(),
        )
    })?;
    // 1. what to do, read across providers (system pool, released before Ever Now is called)
    let plan = {
        let mut sys = state.inner.sys.acquire().await?;
        // a provider links its own workspace here; replacing one that has listings is a staff step (the CLI)
        ever_ops_domain_catalog::evernow::link_plan(
            &mut sys,
            caller.provider_id,
            &body.workspace_ref,
            None,
        )
        .await?
    };
    // 2. Ever Now, with no connection or transaction held
    let remote = ever_ops_domain_catalog::evernow::link_remote(
        &api,
        plan,
        &state.inner.cfg.hooks_url,
        &body,
    )
    .await?;
    // 3. the record, in the provider's transaction
    let mut tx = ever_ops_db::tenant_tx(&state.inner.app, &caller.scope).await?;
    // (nothing moves here: this route replaces no workspace)
    let (link, _) = ever_ops_domain_catalog::evernow::link_store(
        &mut tx,
        caller.provider_id,
        Some(user),
        &kek,
        &body,
        remote,
    )
    .await?;
    ever_ops_domain_catalog::evernow::enqueue_provider(&mut tx, caller.provider_id).await?;
    record(
        &mut tx,
        &caller,
        "ever_now.workspace_linked",
        "provider",
        caller.provider_id.to_string(),
        json!({ "workspace_ref": link.workspace_ref, "payee": link.payee }),
    )
    .await?;
    tx.commit().await?;
    Ok(Json(link))
}

/// "List on Ever Now" for one profile in the caller's transaction (shared by `POST
/// …/ever-now/listings/{kind}/{slug}` and `POST …/publish?channel=ever_now`): the profile first (a foreign
/// slug is `404`), then the instance's configuration, then the catalogue's listing rules.
async fn list_in(
    tx: &mut sqlx::PgConnection,
    state: &ApiState,
    caller: &ProviderCaller,
    kind: &str,
    slug: &str,
) -> Result<Listed, Problem> {
    caller.require("provider.catalog.publish")?;
    caller.require_writable()?;
    let subject =
        ever_ops_domain_catalog::evernow::resolve(tx, caller.provider_id, kind, slug).await?;
    configured(state)?;
    let listed =
        ever_ops_domain_catalog::evernow::request_listing(tx, caller.provider_id, kind, slug)
            .await?;
    record(
        tx,
        caller,
        "ever_now.listing_requested",
        kind,
        subject.to_string(),
        json!({ "slug": slug, "handle": listed.handle }),
    )
    .await?;
    Ok(listed)
}

/// [`list_in`] in its own transaction.
pub(crate) async fn list(
    state: &ApiState,
    caller: &ProviderCaller,
    kind: &str,
    slug: &str,
) -> Result<Listed, Problem> {
    let mut tx = ever_ops_db::tenant_tx(&state.inner.app, &caller.scope).await?;
    let listed = list_in(&mut tx, state, caller, kind, slug).await?;
    tx.commit().await?;
    Ok(listed)
}

/// "List on Ever Now" (🔁): one account + handle per profile in the provider's seller workspace, the
/// operational facts pushed by the worker (kind, badges — the "Ops" label for Operated —, members, the
/// Ever Ops link, skills / experience / track record, "operated by", the hand-off). Refused while the
/// profile is unpublished or waits for moderation, an agent has no available release or no certified
/// operator, or a team fails its composition guard. **No body: no listing attribute is ever sent from
/// Ever Ops** — prices are entered in Ever Now's console.
#[utoipa::path(post, path = "/v1/provider/{provider}/ever-now/listings/{kind}/{slug}", tag = "provider",
    security(("session" = []), ("provider_key" = [])),
    params(("provider" = String, Path), ("kind" = String, Path, description = "`agents` | `humans` | `teams`"),
           ("slug" = String, Path), ("Idempotency-Key" = String, Header)),
    responses((status = 202, body = Listed), (status = 403, body = Problem), (status = 404, body = Problem),
              (status = 409, body = Problem), (status = 503, body = Problem)))]
pub(crate) async fn list_on_ever_now(
    State(state): State<ApiState>,
    caller: ProviderCaller,
    key: IdempotencyKey,
    Path((_p, kind, slug)): Path<(String, String, String)>,
) -> Result<Response, Problem> {
    let principal = caller.principal_id();
    let mut tx = ever_ops_db::tenant_tx(&state.inner.app, &caller.scope).await?;
    // the profile and the scope before the key: another provider's slug is `404`, never a replay
    caller.require("provider.catalog.publish")?;
    ever_ops_domain_catalog::evernow::resolve(&mut tx, caller.provider_id, &kind, &slug).await?;
    let op = format!(
        "POST /v1/provider/{}/ever-now/listings/{kind}/{slug}",
        caller.provider_id
    );
    if let Claim::Replay(res) =
        idempotency::claim(&mut tx, &principal, &key, &op, &json!({})).await?
    {
        return Ok(res);
    }
    let listed = list_in(&mut tx, &state, &caller, &kind, &slug).await?;
    idempotency::store(&mut tx, &principal, &key, StatusCode::ACCEPTED, &listed).await?;
    tx.commit().await?;
    Ok((StatusCode::ACCEPTED, Json(listed)).into_response())
}

/// One profile's Ever Now listing as Ever Ops sees it: the link and the listing **as mirrored** from
/// Ever Now (`source: ever_now`, `read_at`) — read-only.
#[derive(Debug, Serialize, ToSchema)]
pub(crate) struct ListingView {
    /// The link, once listed.
    #[serde(skip_serializing_if = "Option::is_none")]
    link: Option<Listed>,
    /// The mirrored listing.
    #[serde(skip_serializing_if = "Option::is_none")]
    listing: Option<ListingMirror>,
    /// Ever Now's seller console for this profile: prices, block discounts and availability are edited
    /// there, never in Ever Ops.
    #[serde(skip_serializing_if = "Option::is_none")]
    console_url: Option<String>,
}

/// The profile's link and its mirrored listing (any member; read-only).
#[utoipa::path(get, path = "/v1/provider/{provider}/ever-now/listings/{kind}/{slug}", tag = "provider",
    security(("session" = []), ("provider_key" = [])),
    params(("provider" = String, Path), ("kind" = String, Path), ("slug" = String, Path)),
    responses((status = 200, body = ListingView), (status = 403, body = Problem), (status = 404, body = Problem)))]
pub(crate) async fn get_listing(
    State(state): State<ApiState>,
    caller: ProviderCaller,
    Path((_p, kind, slug)): Path<(String, String, String)>,
) -> Result<Json<ListingView>, Problem> {
    let mut tx = ever_ops_db::tenant_tx(&state.inner.app, &caller.scope).await?;
    let subject =
        ever_ops_domain_catalog::evernow::resolve(&mut tx, caller.provider_id, &kind, &slug)
            .await?;
    configured(&state)?;
    let link =
        ever_ops_domain_catalog::evernow::listed(&mut tx, caller.provider_id, &kind, &slug).await?;
    let mirror_kind = ever_ops_domain_catalog::evernow::kind_of(&kind).map_or("agent", |k| k.1);
    let listing = ever_ops_domain_catalog::mirror::current(&mut tx, mirror_kind, subject).await?;
    tx.commit().await?;
    let console_url = console_url(&state, link.as_ref().map(|l| l.handle.as_str()));
    Ok(Json(ListingView {
        link,
        listing,
        console_url,
    }))
}

/// Re-reads the listing from Ever Now now (also on every `listing.updated` delivery and every sweep).
#[utoipa::path(post, path = "/v1/provider/{provider}/ever-now/listings/{kind}/{slug}/pull", tag = "provider",
    security(("session" = []), ("provider_key" = [])),
    params(("provider" = String, Path), ("kind" = String, Path), ("slug" = String, Path)),
    responses((status = 202, body = Listed), (status = 403, body = Problem), (status = 404, body = Problem),
              (status = 409, body = Problem)))]
pub(crate) async fn pull(
    State(state): State<ApiState>,
    caller: ProviderCaller,
    Path((_p, kind, slug)): Path<(String, String, String)>,
) -> Result<(StatusCode, Json<Listed>), Problem> {
    caller.require("provider.catalog.write")?;
    caller.require_writable()?;
    let mut tx = ever_ops_db::tenant_tx(&state.inner.app, &caller.scope).await?;
    let subject =
        ever_ops_domain_catalog::evernow::resolve(&mut tx, caller.provider_id, &kind, &slug)
            .await?;
    configured(&state)?;
    let link = ever_ops_domain_catalog::evernow::listed(&mut tx, caller.provider_id, &kind, &slug)
        .await?
        .ok_or_else(|| {
            Problem::new(
                StatusCode::CONFLICT,
                "not_listed",
                "List the profile on Ever Now first",
            )
        })?;
    let subject_kind = ever_ops_domain_catalog::evernow::kind_of(&kind).map_or("agent", |k| k.1);
    ever_ops_domain_catalog::evernow::enqueue_for_subject(
        &mut tx,
        caller.provider_id,
        subject_kind,
        subject,
    )
    .await?;
    tx.commit().await?;
    Ok((StatusCode::ACCEPTED, Json(link)))
}

/// The "List on Ever Now" operations.
/// The provider's Ever Now sales, newest first (`?state`): every slot its seller workspace sold, what became of
/// it in Ever Ops (the engagement it created or topped up) and — for a sale that became none — why. Hours and
/// states only: the price stays on Ever Now.
#[utoipa::path(get, path = "/v1/provider/{provider}/ever-now/sales", tag = "provider",
    security(("session" = []), ("provider_key" = [])), params(("provider" = String, Path), SaleFilter),
    responses((status = 200, body = Page<EverNowSale>), (status = 403, body = Problem), (status = 404, body = Problem),
              (status = 422, body = Problem)))]
pub(crate) async fn provider_sales(
    State(state): State<ApiState>,
    caller: ProviderCaller,
    Query(f): Query<SaleFilter>,
) -> Result<Json<Page<EverNowSale>>, Problem> {
    let mut tx = ever_ops_db::tenant_tx(&state.inner.app, &caller.scope).await?;
    let items =
        ever_ops_domain_engagements::purchases::sales(&mut tx, Some(caller.provider_id), &f)
            .await?;
    tx.commit().await?;
    Ok(Json(Page::all(items)))
}

/// Every provider's Ever Now sales, newest first (`platform.sync.run`; `?state=unmatched` is the list of sales
/// that became no engagement).
#[utoipa::path(get, path = "/v1/staff/ever-now/sales", tag = "staff", security(("staff_session" = [])),
    params(SaleFilter),
    responses((status = 200, body = Page<EverNowSale>), (status = 401, body = Problem), (status = 403, body = Problem),
              (status = 422, body = Problem)))]
pub(crate) async fn staff_sales(
    State(state): State<ApiState>,
    caller: StaffCaller,
    Query(f): Query<SaleFilter>,
) -> Result<Json<Page<EverNowSale>>, Problem> {
    caller.require("platform.sync.run")?;
    let mut sys = state.inner.sys.acquire().await?;
    let items = ever_ops_domain_engagements::purchases::sales(&mut sys, None, &f).await?;
    Ok(Json(Page::all(items)))
}

/// A fresh activation link of one sale.
#[derive(Debug, Serialize, ToSchema)]
pub(crate) struct ActivationLink {
    /// The link to hand to the buyer (shown once: only its hash is stored).
    activation_url: String,
}

/// Issues a fresh activation link for a sale whose buyer has not activated yet (`platform.sync.run`, a factor
/// presented in the last five minutes: the link claims an organization): for an instance that delivers no mail,
/// a bounced e-mail, or a hand-over through Ever Now's relay. The link is answered once and audited with the
/// sale's organization and provider; `409 invalid_state` when the sale has nothing to activate (unknown,
/// cancelled, claimed).
#[utoipa::path(post, path = "/v1/staff/ever-now/sales/{slot}/activation-link", tag = "staff",
    security(("staff_session" = [])), params(("slot" = String, Path, description = "Ever Now's slot id")),
    responses((status = 200, body = ActivationLink), (status = 401, body = Problem), (status = 403, body = Problem),
              (status = 409, body = Problem)))]
pub(crate) async fn staff_activation_link(
    State(state): State<ApiState>,
    caller: StaffCaller,
    Path(slot): Path<String>,
) -> Result<Json<ActivationLink>, Problem> {
    caller.require("platform.sync.run")?;
    caller.require_fresh_factor()?;
    let actor = caller.principal_id();
    let link = ever_ops_domain_engagements::purchases::issue_activation_link(
        &state.inner.sys,
        &state.inner.cfg.public_url,
        &slot,
        Some((&actor, caller.request_id.as_deref())),
    )
    .await?
    .ok_or_else(|| {
        Problem::new(
            StatusCode::CONFLICT,
            "invalid_state",
            "This sale has nothing to activate",
        )
        .with("state", "not_pending")
    })?;
    Ok(Json(ActivationLink {
        activation_url: link,
    }))
}

pub(crate) fn routes() -> OpenApiRouter<ApiState> {
    OpenApiRouter::new()
        .routes(routes!(get_workspace, put_workspace))
        .routes(routes!(list_on_ever_now, get_listing))
        .routes(routes!(pull))
        .routes(routes!(provider_sales))
        .routes(routes!(staff_sales))
        .routes(routes!(staff_activation_link))
}
