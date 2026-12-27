// SPDX-License-Identifier: Apache-2.0
//! The staff surface (api-spec §3, §6.9): me, and provider onboarding — list, read,
//! members, create (providers from day one).
//!
//! Staff routes run on the system pool (security-spec §6.2.3) behind an `admin` session with a
//! factor presented on it and the route's `platform.*` scope; every read of provider business
//! data and every write is audited.

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use ever_ops_db::events::{ActorKind, Audit};
use ever_ops_domain_catalog::staff::{Decision, StaffEntry};
use ever_ops_domain_providers::profile::{NewProvider, ProviderMember, ProviderProfile};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;

use crate::ApiState;
use crate::caller::{StaffCaller, StaffSession};
use crate::idempotency::{self, Claim, IdempotencyKey};
use crate::problem::Problem;
use crate::routes::client::FactorState;
use crate::routes::{Body, Page};

/// The staff account.
#[derive(Debug, Serialize, ToSchema)]
pub(crate) struct StaffAccount {
    /// User id.
    id: Uuid,
    /// E-mail.
    email: String,
    /// Display name.
    display_name: String,
}

/// `GET /v1/staff/me`.
#[derive(Debug, Serialize, ToSchema)]
pub(crate) struct StaffMe {
    /// The account.
    account: StaffAccount,
    /// Live `platform.*` scopes.
    scopes: Vec<String>,
    /// The second factor (required for every staff action).
    factor: FactorState,
}

/// The staff member, scopes and factor state (no factor needed to read this).
#[utoipa::path(get, path = "/v1/staff/me", tag = "staff", security(("staff_session" = [])),
    responses((status = 200, body = StaffMe), (status = 401, body = Problem), (status = 403, body = Problem)))]
pub(crate) async fn staff_me(s: StaffSession) -> Json<StaffMe> {
    let p = &s.ctx.principal;
    Json(StaffMe {
        account: StaffAccount {
            id: p.user_id,
            email: p.email.clone(),
            display_name: p.display_name.clone(),
        },
        scopes: p.staff_scopes.clone(),
        factor: FactorState::of(&s.ctx),
    })
}

/// `?status=` filter.
#[derive(Debug, Deserialize, utoipa::IntoParams)]
pub(crate) struct ProviderFilter {
    /// `onboarding` | `active` | `suspended` | `offboarded`.
    status: Option<String>,
}

async fn audit_read(
    state: &ApiState,
    caller: &StaffCaller,
    provider_id: Option<Uuid>,
    action: &str,
    target: String,
) -> Result<(), Problem> {
    let mut sys = state.inner.sys.acquire().await?;
    ever_ops_db::events::audit(
        &mut sys,
        &Audit {
            org_id: None,
            provider_id,
            actor_kind: ActorKind::Staff,
            actor_id: caller.principal_id(),
            scope: Some("platform.providers.read"),
            action,
            target_kind: "provider",
            target_id: target,
            before: None,
            after: None,
            request_id: caller.request_id.as_deref(),
        },
    )
    .await?;
    Ok(())
}

/// Every provider (`platform.providers.read`).
#[utoipa::path(get, path = "/v1/staff/providers", tag = "staff", security(("staff_session" = [])), params(ProviderFilter),
    responses((status = 200, body = Page<ProviderProfile>), (status = 403, body = Problem)))]
pub(crate) async fn list_providers(
    State(state): State<ApiState>,
    caller: StaffCaller,
    Query(f): Query<ProviderFilter>,
) -> Result<Json<Page<ProviderProfile>>, Problem> {
    caller.require("platform.providers.read")?;
    let mut sys = state.inner.sys.acquire().await?;
    let list =
        ever_ops_domain_providers::profile::staff_list(&mut sys, f.status.as_deref()).await?;
    drop(sys);
    audit_read(
        &state,
        &caller,
        None,
        "staff.providers.listed",
        "*".to_owned(),
    )
    .await?;
    Ok(Json(Page::all(list)))
}

/// Onboards a provider: `onboarding` status, its owner invited (account created when missing). 🔁
#[utoipa::path(post, path = "/v1/staff/providers", tag = "staff", security(("staff_session" = [])),
    params(("Idempotency-Key" = String, Header)), request_body = NewProvider,
    responses((status = 201, body = ProviderProfile), (status = 403, body = Problem), (status = 422, body = Problem)))]
pub(crate) async fn create_provider(
    State(state): State<ApiState>,
    caller: StaffCaller,
    key: IdempotencyKey,
    Body(body): Body<serde_json::Value>,
) -> Result<Response, Problem> {
    caller.require("platform.providers.write")?;
    let input: NewProvider = serde_json::from_value(body.clone())
        .map_err(|e| Problem::invalid("body", "enum_invalid", e.to_string()))?;
    let owner_email = ever_ops_auth::normalise_email(&input.owner_email).map_err(|_| {
        Problem::invalid(
            "owner_email",
            "email_invalid",
            "owner_email is not an e-mail address",
        )
    })?;
    let principal = caller.principal_id();
    let mut tx = state.inner.sys.begin().await?;
    if let Claim::Replay(res) =
        idempotency::claim(&mut tx, &principal, &key, "POST /v1/staff/providers", &body).await?
    {
        return Ok(res);
    }
    let display = owner_email.split('@').next().unwrap_or("owner").to_owned();
    let owner = ever_ops_domain_identities::ensure_user(&mut tx, &owner_email, &display).await?;
    let created = ever_ops_domain_providers::profile::staff_create(&mut tx, &input, owner).await?;
    if let Some(application) = input.application_id {
        // "Invite to onboard": a confirmed, undecided application becomes `invited` (api-spec §6.9).
        ever_ops_domain_providers::onboarding::mark_invited(
            &mut tx,
            application,
            created.id,
            caller.ctx.principal.user_id,
        )
        .await?;
    }
    let after =
        serde_json::json!({ "slug": created.slug, "status": created.status, "owner": owner });
    ever_ops_db::events::audit(
        &mut tx,
        &Audit {
            org_id: None,
            provider_id: Some(created.id),
            actor_kind: ActorKind::Staff,
            actor_id: principal.clone(),
            scope: Some("platform.providers.write"),
            action: "provider.created",
            target_kind: "provider",
            target_id: created.id.to_string(),
            before: None,
            after: Some(after.clone()),
            request_id: caller.request_id.as_deref(),
        },
    )
    .await?;
    ever_ops_db::events::emit(
        &mut tx,
        &format!("provider:{}", created.id),
        "provider.created",
        &after,
    )
    .await?;
    idempotency::store(&mut tx, &principal, &key, StatusCode::CREATED, &created).await?;
    tx.commit().await?;
    let cfg = &state.inner.cfg;
    let mail = ever_ops_notifier_api::Mail {
        to: owner_email,
        subject: format!(
            "{} is onboarding on {}",
            created.display_name, cfg.brand_name
        ),
        text: format!(
            "Hello,\n\nyou are the owner of {} on {}. Sign in with this e-mail address at {}/sign-in (a one-time \
             link, no password), enrol your second factor and follow the onboarding checklist in the provider \
             portal: the provider agreement, a payout account, your operators and your first catalogue entries.\n",
            created.display_name, cfg.brand_name, cfg.public_url
        ),
        html: None,
    };
    if let Err(err) = state.inner.mail.send(&mail).await {
        tracing::warn!(error = %err, "onboarding mail not sent");
    }
    Ok((StatusCode::CREATED, Json(created)).into_response())
}

/// One provider by slug (`platform.providers.read`).
#[utoipa::path(get, path = "/v1/staff/providers/{slug}", tag = "staff", security(("staff_session" = [])),
    params(("slug" = String, Path)),
    responses((status = 200, body = ProviderProfile), (status = 403, body = Problem), (status = 404, body = Problem)))]
pub(crate) async fn get_provider(
    State(state): State<ApiState>,
    caller: StaffCaller,
    Path(slug): Path<String>,
) -> Result<Json<ProviderProfile>, Problem> {
    caller.require("platform.providers.read")?;
    let mut sys = state.inner.sys.acquire().await?;
    let found = ever_ops_domain_providers::profile::staff_get(&mut sys, &slug).await?;
    drop(sys);
    let p = found.ok_or_else(Problem::not_found)?;
    audit_read(
        &state,
        &caller,
        Some(p.id),
        "staff.provider.read",
        p.id.to_string(),
    )
    .await?;
    Ok(Json(p))
}

/// A provider's members (`platform.providers.read`).
#[utoipa::path(get, path = "/v1/staff/providers/{slug}/members", tag = "staff", security(("staff_session" = [])),
    params(("slug" = String, Path)),
    responses((status = 200, body = Page<ProviderMember>), (status = 403, body = Problem), (status = 404, body = Problem)))]
pub(crate) async fn provider_members(
    State(state): State<ApiState>,
    caller: StaffCaller,
    Path(slug): Path<String>,
) -> Result<Json<Page<ProviderMember>>, Problem> {
    caller.require("platform.providers.read")?;
    let mut sys = state.inner.sys.acquire().await?;
    let p = ever_ops_domain_providers::profile::staff_get(&mut sys, &slug)
        .await?
        .ok_or_else(Problem::not_found)?;
    let members = ever_ops_domain_providers::profile::staff_members(&mut sys, p.id).await?;
    drop(sys);
    audit_read(
        &state,
        &caller,
        Some(p.id),
        "staff.provider.members_read",
        p.id.to_string(),
    )
    .await?;
    Ok(Json(Page::all(members)))
}

/// `?provider=&moderation=`.
#[derive(Debug, Deserialize, utoipa::IntoParams)]
pub(crate) struct CatalogFilter {
    /// Provider slug.
    provider: Option<String>,
    /// `pending` | `approved` | `changes_requested` | `hidden`.
    moderation: Option<String>,
}

/// Every provider's catalogue entries of a kind (any staff scope; audited).
#[utoipa::path(get, path = "/v1/staff/catalog/{kind}", tag = "staff", security(("staff_session" = [])),
    params(("kind" = String, Path, description = "`agents` | `humans` | `teams`"), CatalogFilter),
    responses((status = 200, body = Page<StaffEntry>), (status = 403, body = Problem), (status = 404, body = Problem)))]
pub(crate) async fn catalog(
    State(state): State<ApiState>,
    caller: StaffCaller,
    Path(kind): Path<String>,
    Query(f): Query<CatalogFilter>,
) -> Result<Json<Page<StaffEntry>>, Problem> {
    let mut sys = state.inner.sys.acquire().await?;
    let list = ever_ops_domain_catalog::staff::list(
        &mut sys,
        &kind,
        f.provider.as_deref(),
        f.moderation.as_deref(),
    )
    .await?;
    drop(sys);
    audit_read(&state, &caller, None, "staff.catalog.listed", kind).await?;
    Ok(Json(Page::all(list)))
}

/// Publication and moderation after a decision.
#[derive(Debug, Serialize, ToSchema)]
pub(crate) struct Moderated {
    /// Publication state.
    publication: String,
    /// Moderation state.
    moderation: String,
}

/// Moderates a provider's entry (`platform.catalog.moderate`): approve, request changes, or hide
/// (unpublishes it everywhere). Prices are never moderated by Ever Ops.
#[utoipa::path(post, path = "/v1/staff/catalog/{kind}/{slug}/moderation", tag = "staff", security(("staff_session" = [])),
    params(("kind" = String, Path, description = "`agents` | `humans` | `teams`"), ("slug" = String, Path)),
    request_body = Decision,
    responses((status = 200, body = Moderated), (status = 403, body = Problem), (status = 404, body = Problem),
              (status = 422, body = Problem)))]
pub(crate) async fn moderate(
    State(state): State<ApiState>,
    caller: StaffCaller,
    Path((kind, slug)): Path<(String, String)>,
    Body(d): Body<Decision>,
) -> Result<Json<Moderated>, Problem> {
    caller.require("platform.catalog.moderate")?;
    let mut tx = state.inner.sys.begin().await?;
    let (id, provider, publication, moderation) =
        ever_ops_domain_catalog::staff::moderate(&mut tx, &kind, &slug, &d).await?;
    // a moderation decision lists or pauses the profile's Ever Now account
    if let Some((_, subject_kind, _)) = ever_ops_domain_catalog::evernow::kind_of(&kind) {
        ever_ops_domain_catalog::evernow::enqueue_for_subject(&mut tx, provider, subject_kind, id)
            .await?;
    }
    let after =
        serde_json::json!({ "decision": d.decision, "note": d.note, "moderation": moderation });
    ever_ops_db::events::audit(
        &mut tx,
        &Audit {
            org_id: None,
            provider_id: Some(provider),
            actor_kind: ActorKind::Staff,
            actor_id: caller.principal_id(),
            scope: Some("platform.catalog.moderate"),
            action: "catalog.moderated",
            target_kind: &kind,
            target_id: id.to_string(),
            before: None,
            after: Some(after.clone()),
            request_id: caller.request_id.as_deref(),
        },
    )
    .await?;
    ever_ops_db::events::emit(
        &mut tx,
        &format!("provider:{provider}"),
        "catalog.moderated",
        &after,
    )
    .await?;
    ever_ops_db::events::webhook(
        &mut tx,
        ever_ops_db::events::WebhookOwner::Provider(provider),
        Some(provider),
        "catalog.moderated",
        &serde_json::json!({ "kind": kind, "id": id, "decision": d.decision, "note": d.note,
            "moderation": moderation }),
    )
    .await?;
    tx.commit().await?;
    Ok(Json(Moderated {
        publication,
        moderation,
    }))
}

/// The staff routes of this module (second factor: `routes::factor`).
pub(crate) fn routes() -> OpenApiRouter<ApiState> {
    OpenApiRouter::new()
        .routes(routes!(staff_me))
        .routes(routes!(list_providers, create_provider))
        .routes(routes!(get_provider))
        .routes(routes!(provider_members))
        .routes(routes!(catalog))
        .routes(routes!(moderate))
}
