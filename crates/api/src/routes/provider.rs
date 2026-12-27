// SPDX-License-Identifier: Apache-2.0
//! The provider surface (api-spec §5A.1): me, profile, members, provider API keys, and
//! the provider second factor (`/v1/provider/2fa/*`).
//!
//! `/v1/provider/{provider}/*` runs in a tenant transaction scoped to **that provider only** (no
//! customer organization): another provider's rows do not exist here (T10, ST-46).

use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use ever_ops_db::events::{ActorKind, Audit};
use ever_ops_domain_identities::keys::{ApiKey, KeyOwner, NewKey};
use ever_ops_domain_providers::profile::{ProfilePatch, ProviderMember, ProviderProfile};
use serde::Serialize;
use utoipa::ToSchema;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;

use crate::ApiState;
use crate::caller::{PROVIDER_SCOPES, ProviderCaller, SignedIn, scopes_of_roles};
use crate::idempotency::{self, Claim, IdempotencyKey};
use crate::problem::Problem;
use crate::revision::IfMatch;
use crate::routes::client::{CreatedApiKey, FactorState, NewApiKeyBody, check_key_request};
use crate::routes::{Body, Page};

/// One provider membership in `/v1/provider/me`.
#[derive(Debug, Serialize, ToSchema)]
pub(crate) struct MyProvider {
    /// Slug (the `{provider}` path segment).
    slug: String,
    /// Display name.
    name: String,
    /// `onboarding` | `active` | `suspended` | `offboarded`.
    status: String,
    /// Roles held.
    roles: Vec<String>,
    /// The scopes those roles derive (api-spec §1.3.2).
    scopes: Vec<String>,
}

/// `GET /v1/provider/me`.
#[derive(Debug, Serialize, ToSchema)]
pub(crate) struct ProviderMe {
    /// Every provider the person belongs to.
    providers: Vec<MyProvider>,
    /// The person's second factor (required for owner, admin and billing roles).
    factor: FactorState,
}

/// My providers, roles and derived scopes, and my second factor.
#[utoipa::path(get, path = "/v1/provider/me", tag = "provider", security(("session" = [])),
    responses((status = 200, body = ProviderMe), (status = 401, body = Problem), (status = 403, body = Problem)))]
pub(crate) async fn provider_me(
    State(state): State<ApiState>,
    me: SignedIn,
) -> Result<Json<ProviderMe>, Problem> {
    let p = &me.ctx.principal;
    if p.provider_roles.is_empty() {
        return Err(Problem::new(
            StatusCode::FORBIDDEN,
            "not_provider_member",
            "You are not a member of any provider",
        ));
    }
    let mut sys = state.inner.sys.acquire().await?;
    let mut providers = Vec::new();
    for pid in &p.scope.provider_ids {
        let row: Option<(String, String, String)> = sqlx::query_as(
            "/* tenancy: the caller's own provider memberships (system pool) */ \
             SELECT slug::text, display_name, status::text FROM providers WHERE id = $1 AND archived_at IS NULL",
        )
        .bind(pid)
        .fetch_optional(&mut *sys)
        .await?;
        if let Some((slug, name, status)) = row {
            let roles = p.provider_roles_in(*pid);
            providers.push(MyProvider {
                slug,
                name,
                status,
                scopes: scopes_of_roles(&roles)
                    .into_iter()
                    .map(ToOwned::to_owned)
                    .collect(),
                roles: roles.into_iter().map(ToOwned::to_owned).collect(),
            });
        }
    }
    Ok(Json(ProviderMe {
        providers,
        factor: FactorState::of(&me.ctx),
    }))
}

/// The provider's profile.
#[utoipa::path(get, path = "/v1/provider/{provider}/profile", tag = "provider",
    security(("session" = []), ("provider_key" = [])), params(("provider" = String, Path, description = "provider slug")),
    responses((status = 200, body = ProviderProfile), (status = 401, body = Problem), (status = 403, body = Problem)))]
pub(crate) async fn get_profile(
    State(state): State<ApiState>,
    caller: ProviderCaller,
) -> Result<Json<ProviderProfile>, Problem> {
    let mut tx = ever_ops_db::tenant_tx(&state.inner.app, &caller.scope).await?;
    let profile = ever_ops_domain_providers::profile::get(&mut tx, caller.provider_id).await?;
    tx.commit().await?;
    profile.map(Json).ok_or_else(Problem::not_found)
}

/// Changes the provider's profile (`provider.settings.write`; `If-Match` required). No price is
/// ever part of a provider profile (Now-vs-Ops): unknown fields are refused.
#[utoipa::path(patch, path = "/v1/provider/{provider}/profile", tag = "provider",
    security(("session" = []), ("provider_key" = [])),
    params(("provider" = String, Path), ("If-Match" = String, Header)), request_body = ProfilePatch,
    responses((status = 200, body = ProviderProfile), (status = 403, body = Problem), (status = 409, body = Problem),
              (status = 422, body = Problem), (status = 428, body = Problem)))]
pub(crate) async fn patch_profile(
    State(state): State<ApiState>,
    caller: ProviderCaller,
    if_match: IfMatch,
    Body(patch): Body<ProfilePatch>,
) -> Result<Json<ProviderProfile>, Problem> {
    caller.require("provider.settings.write")?;
    caller.require_writable()?;
    // Who may reach the provider, and how its operators sign in, are a person's decision with a
    // fresh factor — never a key's.
    let sensitive = patch.operator_totp_required.is_some()
        || patch.site_origins.is_some()
        || patch.support_email.is_some()
        || patch.billing_email.is_some()
        || patch.integrates_via.is_some();
    if sensitive {
        caller.require_fresh_factor()?;
    }
    let mut tx = ever_ops_db::tenant_tx(&state.inner.app, &caller.scope).await?;
    let (before, after) = ever_ops_domain_providers::profile::update(
        &mut tx,
        caller.provider_id,
        &if_match.0,
        &patch,
    )
    .await?;
    // the provider's name and site show as "operated by" on every Ever Now account it lists
    ever_ops_domain_catalog::evernow::enqueue_provider(&mut tx, caller.provider_id).await?;
    let changed = serde_json::to_value(&after).unwrap_or_default();
    ever_ops_db::events::audit(
        &mut tx,
        &Audit {
            org_id: None,
            provider_id: Some(caller.provider_id),
            actor_kind: ActorKind::ProviderMember,
            actor_id: caller.principal_id(),
            scope: Some("provider.settings.write"),
            action: "provider.updated",
            target_kind: "provider",
            target_id: caller.provider_id.to_string(),
            before: serde_json::to_value(&before).ok(),
            after: Some(changed.clone()),
            request_id: caller.request_id.as_deref(),
        },
    )
    .await?;
    ever_ops_db::events::emit(
        &mut tx,
        &format!("provider:{}", caller.provider_id),
        "provider.updated",
        &changed,
    )
    .await?;
    tx.commit().await?;
    Ok(Json(after))
}

/// The provider's members (any member; keys need `provider.members.manage`, which keys never hold).
#[utoipa::path(get, path = "/v1/provider/{provider}/members", tag = "provider", security(("session" = [])),
    params(("provider" = String, Path)),
    responses((status = 200, body = Page<ProviderMember>), (status = 403, body = Problem)))]
pub(crate) async fn list_members(
    State(state): State<ApiState>,
    caller: ProviderCaller,
) -> Result<Json<Page<ProviderMember>>, Problem> {
    caller.person()?;
    let mut tx = ever_ops_db::tenant_tx(&state.inner.app, &caller.scope).await?;
    let members = ever_ops_domain_providers::profile::members(&mut tx, caller.provider_id).await?;
    tx.commit().await?;
    members
        .map(|m| Json(Page::all(m)))
        .ok_or_else(Problem::not_found)
}

fn key_scopes() -> Vec<&'static str> {
    PROVIDER_SCOPES
        .iter()
        .map(|(s, _)| *s)
        .filter(|s| !ever_ops_auth::keys::PROVIDER_SCOPES_NEVER_ON_KEYS.contains(s))
        .collect()
}

/// The provider's API keys (`provider.settings.write`, session only).
#[utoipa::path(get, path = "/v1/provider/{provider}/api-keys", tag = "provider", security(("session" = [])),
    params(("provider" = String, Path)),
    responses((status = 200, body = Page<ApiKey>), (status = 403, body = Problem)))]
pub(crate) async fn list_keys(
    State(state): State<ApiState>,
    caller: ProviderCaller,
) -> Result<Json<Page<ApiKey>>, Problem> {
    caller.require("provider.settings.write")?;
    caller.person()?;
    let mut tx = ever_ops_db::tenant_tx(&state.inner.app, &caller.scope).await?;
    let keys =
        ever_ops_domain_identities::keys::list(&mut tx, KeyOwner::Provider(caller.provider_id))
            .await?;
    tx.commit().await?;
    Ok(Json(Page::all(keys)))
}

/// Creates a provider API key (`ops_prov_…`; scopes ⊆ §1.3.2 minus members, payouts, console,
/// attach). 🔁
#[utoipa::path(post, path = "/v1/provider/{provider}/api-keys", tag = "provider", security(("session" = [])),
    params(("provider" = String, Path), ("Idempotency-Key" = String, Header)), request_body = NewApiKeyBody,
    responses((status = 201, body = CreatedApiKey), (status = 403, body = Problem), (status = 422, body = Problem)))]
pub(crate) async fn create_key(
    State(state): State<ApiState>,
    caller: ProviderCaller,
    key: IdempotencyKey,
    Body(body): Body<NewApiKeyBody>,
) -> Result<Response, Problem> {
    caller.require("provider.settings.write")?;
    caller.require_writable()?;
    let person = caller.person()?.clone();
    let expires_at = check_key_request(&body, &key_scopes())?;
    let principal = caller.principal_id();
    let mut tx = ever_ops_db::tenant_tx(&state.inner.app, &caller.scope).await?;
    let op = format!("POST /v1/provider/{}/api-keys", caller.provider_id);
    if let Claim::Replay(res) = idempotency::claim(&mut tx, &principal, &key, &op, &body).await? {
        return Ok(res);
    }
    let minted = ever_ops_auth::keys::mint(ever_ops_auth::keys::PROVIDER_PREFIX);
    let stored = ever_ops_domain_identities::keys::insert(
        &mut tx,
        &NewKey {
            owner: KeyOwner::Provider(caller.provider_id),
            created_by: person.user_id,
            name: body.name.trim(),
            prefix: &minted.prefix,
            sha256: &minted.sha256,
            scopes: &body.scopes,
            expires_at,
        },
    )
    .await?;
    let after = serde_json::json!({ "name": stored.name, "prefix": stored.prefix, "scopes": stored.scopes });
    ever_ops_db::events::audit(
        &mut tx,
        &Audit {
            org_id: None,
            provider_id: Some(caller.provider_id),
            actor_kind: ActorKind::ProviderMember,
            actor_id: principal.clone(),
            scope: Some("provider.settings.write"),
            action: "api_key.created",
            target_kind: "api_key",
            target_id: stored.id.to_string(),
            before: None,
            after: Some(after.clone()),
            request_id: caller.request_id.as_deref(),
        },
    )
    .await?;
    ever_ops_db::events::emit(
        &mut tx,
        &format!("provider:{}", caller.provider_id),
        "api_key.created",
        &after,
    )
    .await?;
    let replay = CreatedApiKey {
        key: None,
        api_key: stored.clone(),
    };
    idempotency::store(&mut tx, &principal, &key, StatusCode::CREATED, &replay).await?;
    tx.commit().await?;
    Ok((
        StatusCode::CREATED,
        Json(CreatedApiKey {
            key: Some(minted.raw),
            api_key: stored,
        }),
    )
        .into_response())
}

/// Revokes a provider API key (the row is kept).
#[utoipa::path(delete, path = "/v1/provider/{provider}/api-keys/{id}", tag = "provider", security(("session" = [])),
    params(("provider" = String, Path), ("id" = Uuid, Path)),
    responses((status = 204, description = "Revoked"), (status = 403, body = Problem), (status = 404, body = Problem)))]
pub(crate) async fn revoke_key(
    State(state): State<ApiState>,
    caller: ProviderCaller,
    Path((_slug, id)): Path<(String, Uuid)>,
) -> Result<StatusCode, Problem> {
    caller.require("provider.settings.write")?;
    caller.person()?;
    let mut tx = ever_ops_db::tenant_tx(&state.inner.app, &caller.scope).await?;
    if !ever_ops_domain_identities::keys::revoke(
        &mut tx,
        KeyOwner::Provider(caller.provider_id),
        id,
    )
    .await?
    {
        return Err(Problem::not_found());
    }
    ever_ops_db::events::audit(
        &mut tx,
        &Audit {
            org_id: None,
            provider_id: Some(caller.provider_id),
            actor_kind: ActorKind::ProviderMember,
            actor_id: caller.principal_id(),
            scope: Some("provider.settings.write"),
            action: "api_key.revoked",
            target_kind: "api_key",
            target_id: id.to_string(),
            before: None,
            after: None,
            request_id: caller.request_id.as_deref(),
        },
    )
    .await?;
    ever_ops_db::events::emit(
        &mut tx,
        &format!("provider:{}", caller.provider_id),
        "api_key.revoked",
        &serde_json::json!({ "id": id }),
    )
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

/// The provider routes of this module (second-factor routes: `routes::factor`).
pub(crate) fn routes() -> OpenApiRouter<ApiState> {
    OpenApiRouter::new()
        .routes(routes!(provider_me))
        .routes(routes!(get_profile, patch_profile))
        .routes(routes!(list_members))
        .routes(routes!(list_keys, create_key))
        .routes(routes!(revoke_key))
}
