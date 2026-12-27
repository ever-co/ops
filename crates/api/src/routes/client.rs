// SPDX-License-Identifier: Apache-2.0
//! The customer surface (api-spec §5.1): me, organizations, members, customer API keys.
//!
//! Every handler runs in a tenant transaction scoped to the caller's customer organizations only
//! (no provider): another organization's id answers `404`, exactly like a missing one (T6, ST-01).
//! Creating an organization is the one write on the system pool (the new tenant is in nobody's
//! scope until its first membership exists).

use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use ever_ops_db::events::{ActorKind, Audit};
use ever_ops_domain_identities::keys::{ApiKey, KeyOwner, NewKey};
use ever_ops_domain_identities::orgs::{Member, Org, OrgPatch};
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use utoipa::ToSchema;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;

use crate::ApiState;
use crate::caller::{ClientCaller, ClientCred};
use crate::idempotency::{self, Claim, IdempotencyKey};
use crate::problem::Problem;
use crate::revision::IfMatch;
use crate::routes::{Body, Page};

/// A customer membership in `/v1/client/me`.
#[derive(Debug, Serialize, ToSchema)]
pub(crate) struct Membership {
    /// The organization.
    org_id: Uuid,
    /// Its slug.
    slug: String,
    /// Its name.
    name: String,
    /// `owner` | `member` | `viewer` | `staff`.
    role: String,
}

/// A provider membership in `/v1/client/me` (the portal link; no provider data).
#[derive(Debug, Serialize, ToSchema)]
pub(crate) struct ProviderMembership {
    /// The provider's slug.
    slug: String,
    /// The provider's name.
    name: String,
    /// Roles held there.
    roles: Vec<String>,
}

/// The second factor of this person.
#[derive(Debug, Serialize, ToSchema)]
pub(crate) struct FactorState {
    /// A confirmed TOTP factor exists.
    enrolled: bool,
    /// When it was last presented on this session.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[schema(format = DateTime)]
    presented_at: Option<String>,
}

impl FactorState {
    pub(crate) fn of(ctx: &ever_ops_auth::SessionContext) -> Self {
        Self {
            enrolled: ctx.factor_enrolled,
            presented_at: ctx.factor_presented_at.and_then(|t| {
                t.format(&time::format_description::well_known::Rfc3339)
                    .ok()
            }),
        }
    }
}

/// `GET /v1/client/me`.
#[derive(Debug, Serialize, ToSchema)]
pub(crate) struct ClientMe {
    /// Id.
    user_id: Uuid,
    /// E-mail.
    email: String,
    /// Display name.
    display_name: String,
    /// Customer memberships.
    memberships: Vec<Membership>,
    /// Provider memberships (portal at `/provider`).
    provider_memberships: Vec<ProviderMembership>,
    /// Second factor (optional for customers unless an org sets `require_mfa`).
    factor: FactorState,
}

/// The signed-in person on the customer surface, with their memberships.
#[utoipa::path(get, path = "/v1/client/me", tag = "client", security(("session" = [])),
    responses((status = 200, body = ClientMe), (status = 401, body = Problem), (status = 403, body = Problem)))]
pub(crate) async fn client_me(
    State(state): State<ApiState>,
    caller: ClientCaller,
) -> Result<Json<ClientMe>, Problem> {
    let ClientCred::Session(ctx) = &caller.cred else {
        return Err(Problem::key_not_allowed());
    };
    let p = &ctx.principal;
    let mut tx = ever_ops_db::tenant_tx(&state.inner.app, &caller.scope).await?;
    let orgs = ever_ops_domain_identities::orgs::list(&mut tx).await?;
    tx.commit().await?;
    let memberships = orgs
        .into_iter()
        .filter_map(|o| {
            p.org_role(o.id).map(|role| Membership {
                org_id: o.id,
                slug: o.slug,
                name: o.name,
                role: role.to_owned(),
            })
        })
        .collect();
    let mut sys = state.inner.sys.acquire().await?;
    let mut provider_memberships = Vec::new();
    for pid in &p.scope.provider_ids {
        let row: Option<(String, String)> = sqlx::query_as(
            "/* tenancy: the caller's own provider memberships (system pool) */ \
             SELECT slug::text, display_name FROM providers WHERE id = $1 AND archived_at IS NULL",
        )
        .bind(pid)
        .fetch_optional(&mut *sys)
        .await?;
        if let Some((slug, name)) = row {
            provider_memberships.push(ProviderMembership {
                slug,
                name,
                roles: p
                    .provider_roles_in(*pid)
                    .into_iter()
                    .map(ToOwned::to_owned)
                    .collect(),
            });
        }
    }
    Ok(Json(ClientMe {
        user_id: p.user_id,
        email: p.email.clone(),
        display_name: p.display_name.clone(),
        memberships,
        provider_memberships,
        factor: FactorState::of(ctx),
    }))
}

/// `POST /v1/client/orgs` body.
#[derive(Debug, Deserialize, Serialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct NewOrg {
    /// Name (1–120 characters).
    name: String,
    /// Slug (`^[a-z0-9][a-z0-9-]{1,62}$`); derived from the name when absent.
    #[serde(default)]
    slug: Option<String>,
    /// Website (`https://…`).
    #[serde(default)]
    website: Option<String>,
}

/// My organizations.
#[utoipa::path(get, path = "/v1/client/orgs", tag = "client", security(("session" = []), ("customer_key" = [])),
    responses((status = 200, body = Page<Org>), (status = 401, body = Problem)))]
pub(crate) async fn list_orgs(
    State(state): State<ApiState>,
    caller: ClientCaller,
) -> Result<Json<Page<Org>>, Problem> {
    let mut tx = ever_ops_db::tenant_tx(&state.inner.app, &caller.scope).await?;
    let orgs = ever_ops_domain_identities::orgs::list(&mut tx).await?;
    tx.commit().await?;
    Ok(Json(Page::all(orgs)))
}

/// Creates an organization; the caller becomes its owner. 🔁 `Idempotency-Key` required.
#[utoipa::path(post, path = "/v1/client/orgs", tag = "client", security(("session" = [])), request_body = NewOrg,
    params(("Idempotency-Key" = String, Header, description = "16–64 url-safe characters")),
    responses((status = 201, body = Org), (status = 401, body = Problem), (status = 403, body = Problem),
              (status = 422, body = Problem)))]
pub(crate) async fn create_org(
    State(state): State<ApiState>,
    caller: ClientCaller,
    key: IdempotencyKey,
    Body(body): Body<NewOrg>,
) -> Result<Response, Problem> {
    let person = caller.person()?.clone();
    let principal = caller.principal_id();
    let mut tx = state.inner.sys.begin().await?;
    if let Claim::Replay(res) =
        idempotency::claim(&mut tx, &principal, &key, "POST /v1/client/orgs", &body).await?
    {
        return Ok(res);
    }
    let org = ever_ops_domain_identities::orgs::create(
        &mut tx,
        &body.name,
        body.slug.as_deref(),
        body.website.as_deref(),
        person.user_id,
    )
    .await?;
    let after = serde_json::json!({ "name": org.name, "slug": org.slug });
    ever_ops_db::events::audit(
        &mut tx,
        &Audit {
            org_id: Some(org.id),
            provider_id: None,
            actor_kind: ActorKind::User,
            actor_id: principal.clone(),
            scope: None,
            action: "org.created",
            target_kind: "organization",
            target_id: org.id.to_string(),
            before: None,
            after: Some(after.clone()),
            request_id: caller.request_id.as_deref(),
        },
    )
    .await?;
    ever_ops_db::events::emit(&mut tx, &format!("org:{}", org.id), "org.created", &after).await?;
    idempotency::store(&mut tx, &principal, &key, StatusCode::CREATED, &org).await?;
    tx.commit().await?;
    Ok((StatusCode::CREATED, Json(org)).into_response())
}

/// One of my organizations (`404` for any other).
#[utoipa::path(get, path = "/v1/client/orgs/{org}", tag = "client", security(("session" = []), ("customer_key" = [])),
    params(("org" = Uuid, Path)),
    responses((status = 200, body = Org), (status = 401, body = Problem), (status = 404, body = Problem)))]
pub(crate) async fn get_org(
    State(state): State<ApiState>,
    caller: ClientCaller,
    Path(org): Path<Uuid>,
) -> Result<Json<Org>, Problem> {
    let mut tx = ever_ops_db::tenant_tx(&state.inner.app, &caller.scope).await?;
    let found = ever_ops_domain_identities::orgs::get(&mut tx, org).await?;
    tx.commit().await?;
    found.map(Json).ok_or_else(Problem::not_found)
}

/// Renames the organization or changes its website (owner; `If-Match` required).
#[utoipa::path(patch, path = "/v1/client/orgs/{org}", tag = "client", security(("session" = [])),
    params(("org" = Uuid, Path), ("If-Match" = String, Header, description = "the `rev` you read")),
    request_body = OrgPatch,
    responses((status = 200, body = Org), (status = 403, body = Problem), (status = 404, body = Problem),
              (status = 409, body = Problem), (status = 422, body = Problem), (status = 428, body = Problem)))]
pub(crate) async fn patch_org(
    State(state): State<ApiState>,
    caller: ClientCaller,
    Path(org): Path<Uuid>,
    if_match: IfMatch,
    Body(patch): Body<OrgPatch>,
) -> Result<Json<Org>, Problem> {
    caller.require_owner(org)?;
    let mut tx = ever_ops_db::tenant_tx(&state.inner.app, &caller.scope).await?;
    let (before, after) =
        ever_ops_domain_identities::orgs::update(&mut tx, org, &if_match.0, &patch).await?;
    let changes = serde_json::json!({ "name": after.name, "website": after.website });
    ever_ops_db::events::audit(
        &mut tx,
        &Audit {
            org_id: Some(org),
            provider_id: None,
            actor_kind: ActorKind::User,
            actor_id: caller.principal_id(),
            scope: None,
            action: "org.updated",
            target_kind: "organization",
            target_id: org.to_string(),
            before: Some(serde_json::json!({ "name": before.name, "website": before.website })),
            after: Some(changes.clone()),
            request_id: caller.request_id.as_deref(),
        },
    )
    .await?;
    ever_ops_db::events::emit(&mut tx, &format!("org:{org}"), "org.updated", &changes).await?;
    tx.commit().await?;
    Ok(Json(after))
}

/// The organization's members.
#[utoipa::path(get, path = "/v1/client/orgs/{org}/members", tag = "client", security(("session" = [])),
    params(("org" = Uuid, Path)),
    responses((status = 200, body = Page<Member>), (status = 401, body = Problem), (status = 403, body = Problem),
              (status = 404, body = Problem)))]
pub(crate) async fn list_members(
    State(state): State<ApiState>,
    caller: ClientCaller,
    Path(org): Path<Uuid>,
) -> Result<Json<Page<Member>>, Problem> {
    caller.person()?; // member e-mails are not for API keys
    let mut tx = ever_ops_db::tenant_tx(&state.inner.app, &caller.scope).await?;
    let members = ever_ops_domain_identities::orgs::members(&mut tx, org).await?;
    tx.commit().await?;
    members
        .map(|m| Json(Page::all(m)))
        .ok_or_else(Problem::not_found)
}

/// `POST …/api-keys` body.
#[derive(Debug, Deserialize, Serialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct NewApiKeyBody {
    /// A name (1–80 characters).
    pub(crate) name: String,
    /// Scopes (customer: api-spec §1.3.3; provider: §1.3.2 minus members, payouts, console, attach).
    pub(crate) scopes: Vec<String>,
    /// Optional expiry (RFC 3339, in the future).
    #[serde(default)]
    #[schema(format = DateTime)]
    pub(crate) expires_at: Option<String>,
}

/// A created key: the raw key appears here once and never again.
#[derive(Debug, Serialize, ToSchema)]
pub(crate) struct CreatedApiKey {
    /// The raw key (`ops_live_…` / `ops_prov_…`), shown once — absent on an idempotent replay
    /// (only the key's hash is ever stored).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) key: Option<String>,
    /// The stored key.
    #[serde(flatten)]
    pub(crate) api_key: ApiKey,
}

/// Validates a key request against an allowed scope list; returns the parsed expiry.
pub(crate) fn check_key_request(
    body: &NewApiKeyBody,
    allowed: &[&str],
) -> Result<Option<OffsetDateTime>, Problem> {
    if !(1..=80).contains(&body.name.trim().chars().count()) {
        return Err(Problem::invalid(
            "name",
            "out_of_range",
            "Name the key (1–80 characters)",
        ));
    }
    if body.scopes.is_empty() {
        return Err(Problem::invalid(
            "scopes",
            "required",
            "Give the key at least one scope",
        ));
    }
    if let Some(bad) = body.scopes.iter().find(|s| !allowed.contains(&s.as_str())) {
        return Err(Problem::invalid(
            "scopes",
            "enum_invalid",
            format!("`{bad}` is not a scope a key may carry"),
        ));
    }
    match &body.expires_at {
        None => Ok(None),
        Some(raw) => {
            let at = OffsetDateTime::parse(raw, &time::format_description::well_known::Rfc3339)
                .map_err(|_| {
                    Problem::invalid("expires_at", "out_of_range", "expires_at must be RFC 3339")
                })?;
            if at <= OffsetDateTime::now_utc() {
                return Err(Problem::invalid(
                    "expires_at",
                    "out_of_range",
                    "expires_at must be in the future",
                ));
            }
            Ok(Some(at))
        }
    }
}

/// The organization's API keys (owner, session only).
#[utoipa::path(get, path = "/v1/client/orgs/{org}/api-keys", tag = "client", security(("session" = [])),
    params(("org" = Uuid, Path)),
    responses((status = 200, body = Page<ApiKey>), (status = 403, body = Problem), (status = 404, body = Problem)))]
pub(crate) async fn list_keys(
    State(state): State<ApiState>,
    caller: ClientCaller,
    Path(org): Path<Uuid>,
) -> Result<Json<Page<ApiKey>>, Problem> {
    caller.require_owner(org)?;
    let mut tx = ever_ops_db::tenant_tx(&state.inner.app, &caller.scope).await?;
    let keys = ever_ops_domain_identities::keys::list(&mut tx, KeyOwner::Org(org)).await?;
    tx.commit().await?;
    Ok(Json(Page::all(keys)))
}

/// Creates a customer API key (owner, session only). 🔁
#[utoipa::path(post, path = "/v1/client/orgs/{org}/api-keys", tag = "client", security(("session" = [])),
    params(("org" = Uuid, Path), ("Idempotency-Key" = String, Header)), request_body = NewApiKeyBody,
    responses((status = 201, body = CreatedApiKey), (status = 403, body = Problem), (status = 404, body = Problem),
              (status = 422, body = Problem)))]
pub(crate) async fn create_key(
    State(state): State<ApiState>,
    caller: ClientCaller,
    Path(org): Path<Uuid>,
    key: IdempotencyKey,
    Body(body): Body<NewApiKeyBody>,
) -> Result<Response, Problem> {
    let person = caller.require_owner(org)?.clone();
    let expires_at = check_key_request(&body, &ever_ops_auth::keys::CUSTOMER_KEY_SCOPES)?;
    let principal = caller.principal_id();
    let mut tx = ever_ops_db::tenant_tx(&state.inner.app, &caller.scope).await?;
    let op = format!("POST /v1/client/orgs/{org}/api-keys");
    if let Claim::Replay(res) = idempotency::claim(&mut tx, &principal, &key, &op, &body).await? {
        return Ok(res);
    }
    let minted = ever_ops_auth::keys::mint(ever_ops_auth::keys::CUSTOMER_LIVE_PREFIX);
    let stored = ever_ops_domain_identities::keys::insert(
        &mut tx,
        &NewKey {
            owner: KeyOwner::Org(org),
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
            org_id: Some(org),
            provider_id: None,
            actor_kind: ActorKind::User,
            actor_id: principal.clone(),
            scope: None,
            action: "api_key.created",
            target_kind: "api_key",
            target_id: stored.id.to_string(),
            before: None,
            after: Some(after.clone()),
            request_id: caller.request_id.as_deref(),
        },
    )
    .await?;
    ever_ops_db::events::emit(&mut tx, &format!("org:{org}"), "api_key.created", &after).await?;
    // The replay of a key creation must not hand the raw key out again: store the metadata only.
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

/// Revokes a customer API key (owner, session only; the row is kept).
#[utoipa::path(delete, path = "/v1/client/orgs/{org}/api-keys/{id}", tag = "client", security(("session" = [])),
    params(("org" = Uuid, Path), ("id" = Uuid, Path)),
    responses((status = 204, description = "Revoked"), (status = 403, body = Problem), (status = 404, body = Problem)))]
pub(crate) async fn revoke_key(
    State(state): State<ApiState>,
    caller: ClientCaller,
    Path((org, id)): Path<(Uuid, Uuid)>,
) -> Result<StatusCode, Problem> {
    caller.require_owner(org)?;
    let mut tx = ever_ops_db::tenant_tx(&state.inner.app, &caller.scope).await?;
    if !ever_ops_domain_identities::keys::revoke(&mut tx, KeyOwner::Org(org), id).await? {
        return Err(Problem::not_found());
    }
    ever_ops_db::events::audit(
        &mut tx,
        &Audit {
            org_id: Some(org),
            provider_id: None,
            actor_kind: ActorKind::User,
            actor_id: caller.principal_id(),
            scope: None,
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
        &format!("org:{org}"),
        "api_key.revoked",
        &serde_json::json!({ "id": id }),
    )
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

/// The customer routes of this module.
pub(crate) fn routes() -> OpenApiRouter<ApiState> {
    OpenApiRouter::new()
        .routes(routes!(client_me))
        .routes(routes!(list_orgs, create_org))
        .routes(routes!(get_org, patch_org))
        .routes(routes!(list_members))
        .routes(routes!(list_keys, create_key))
        .routes(routes!(revoke_key))
}
