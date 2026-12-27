// SPDX-License-Identifier: Apache-2.0
//! The provider's catalogue (api-spec §5A.2; catalogue-spec §1–§4, §8, §9): linked profiles and
//! operational definitions — humans, agents (Operated / Automated), teams with mixed members — and
//! the **read-only** mirror of each profile's Ever Now listing. No route here accepts a price: the
//! request types have no such field (`deny_unknown_fields` → `422`) and the M9 gate checks the
//! document; prices are edited in Ever Now's seller console and only mirrored back.
//!
//! Runs in a tenant transaction scoped to exactly this provider: another provider's profiles do not
//! exist here (T10), and the same-provider triggers refuse members, operators or leads of another
//! provider (`422 provider_mismatch`).

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use ever_ops_db::events::{ActorKind, Audit};
use ever_ops_domain_catalog::CatalogError;
use ever_ops_domain_catalog::agents::{
    AgentDef, AgentDraft, AgentFilter, AgentPatch, ManagedSwitch,
};
use ever_ops_domain_catalog::links::ProfileLink;
use ever_ops_domain_catalog::mirror::ListingMirror;
use ever_ops_domain_catalog::people::{PersonDef, PersonDraft, PersonPatch};
use ever_ops_domain_teams::{Composition, MembersInput, TeamDef, TeamDraft, TeamPatch};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;

use crate::ApiState;
use crate::caller::ProviderCaller;
use crate::idempotency::{self, Claim, IdempotencyKey};
use crate::problem::Problem;
use crate::revision::IfMatch;
use crate::routes::{Body, Page};

impl From<CatalogError> for Problem {
    fn from(err: CatalogError) -> Self {
        match err {
            CatalogError::NotFound => Self::not_found(),
            CatalogError::Stale(rev) => Self::stale(&rev),
            CatalogError::Invalid(field, code, msg) => Self::invalid(field, code, msg),
            CatalogError::SlugTaken => Self::new(
                StatusCode::CONFLICT,
                "slug_taken",
                "This slug is taken (people, agents and teams share Ever Now's handle space)",
            ),
            CatalogError::ProviderMismatch(msg) => Self::new(
                StatusCode::UNPROCESSABLE_ENTITY,
                "provider_mismatch",
                "An object of another provider",
            )
            .detail(msg),
            CatalogError::UnmanagedNotAccepted => Self::new(
                StatusCode::CONFLICT,
                "unmanaged_not_accepted",
                "An automated agent needs the provider's explicit acceptance of responsibility",
            )
            .with(
                "consequences",
                ever_ops_domain_catalog::agents::AUTOMATED_CONSEQUENCES,
            ),
            CatalogError::InvalidState(msg) => {
                Self::new(StatusCode::CONFLICT, "invalid_state", "Not in this state").detail(msg)
            }
            CatalogError::Taken(field) => Self::new(
                StatusCode::CONFLICT,
                "taken",
                "This value is already in use",
            )
            .detail(format!("{field} is already in use")),
            CatalogError::TeamIncomplete(checks) => Self::new(
                StatusCode::CONFLICT,
                "team_incomplete",
                "The team's composition guard failed",
            )
            .with("checks", checks),
            CatalogError::Db(e) => Self::internal(&e),
        }
    }
}

/// Writes one audit row + one outbox event for a catalogue change.
async fn record(
    tx: &mut sqlx::PgConnection,
    caller: &ProviderCaller,
    scope: &'static str,
    action: &str,
    kind: &str,
    target: Uuid,
    after: serde_json::Value,
) -> Result<(), Problem> {
    ever_ops_db::events::audit(
        tx,
        &Audit {
            org_id: None,
            provider_id: Some(caller.provider_id),
            actor_kind: ActorKind::ProviderMember,
            actor_id: caller.principal_id(),
            scope: Some(scope),
            action,
            target_kind: kind,
            target_id: target.to_string(),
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
    // "List on Ever Now": a change reaches the linked Ever Now profiles through the worker, in the
    // same transaction as the change (integrations §1.5: on every catalogue change).
    if matches!(kind, "agent" | "person" | "team") {
        ever_ops_domain_catalog::evernow::enqueue_for_subject(tx, caller.provider_id, kind, target)
            .await?;
    }
    Ok(())
}

// ── agents ─────────────────────────────────────────────────────────────────────────────────────

/// The provider's agent definitions.
#[utoipa::path(get, path = "/v1/provider/{provider}/catalog/agents", tag = "provider",
    security(("session" = []), ("provider_key" = [])), params(("provider" = String, Path), AgentFilter),
    responses((status = 200, body = Page<AgentDef>), (status = 403, body = Problem)))]
pub(crate) async fn list_agents(
    State(state): State<ApiState>,
    caller: ProviderCaller,
    Query(f): Query<AgentFilter>,
) -> Result<Json<Page<AgentDef>>, Problem> {
    let mut tx = ever_ops_db::tenant_tx(&state.inner.app, &caller.scope).await?;
    let list = ever_ops_domain_catalog::agents::list(&mut tx, caller.provider_id, &f).await?;
    tx.commit().await?;
    Ok(Json(Page::all(list)))
}

/// Creates an agent definition (draft). 🔁 An operated agent names its default operator; an
/// automated one needs `accept_responsibility: true`.
#[utoipa::path(post, path = "/v1/provider/{provider}/catalog/agents", tag = "provider",
    security(("session" = []), ("provider_key" = [])),
    params(("provider" = String, Path), ("Idempotency-Key" = String, Header)), request_body = AgentDraft,
    responses((status = 201, body = AgentDef), (status = 403, body = Problem), (status = 409, body = Problem),
              (status = 422, body = Problem)))]
pub(crate) async fn create_agent(
    State(state): State<ApiState>,
    caller: ProviderCaller,
    key: IdempotencyKey,
    Body(body): Body<AgentDraft>,
) -> Result<Response, Problem> {
    caller.require("provider.catalog.write")?;
    caller.require_writable()?;
    if body.managed == Some(false) {
        caller.person()?; // accepting responsibility is a person's act, never a key's
    }
    let principal = caller.principal_id();
    let mut tx = ever_ops_db::tenant_tx(&state.inner.app, &caller.scope).await?;
    let op = format!("POST /v1/provider/{}/catalog/agents", caller.provider_id);
    if let Claim::Replay(res) = idempotency::claim(&mut tx, &principal, &key, &op, &body).await? {
        return Ok(res);
    }
    let actor = caller.acting_user();
    let def =
        ever_ops_domain_catalog::agents::create(&mut tx, caller.provider_id, actor, &body).await?;
    record(
        &mut tx,
        &caller,
        "provider.catalog.write",
        "catalog.agent.created",
        "agent",
        def.id,
        serde_json::json!({ "slug": def.slug, "managed": def.managed }),
    )
    .await?;
    idempotency::store(&mut tx, &principal, &key, StatusCode::CREATED, &def).await?;
    tx.commit().await?;
    Ok((StatusCode::CREATED, Json(def)).into_response())
}

/// One agent definition.
#[utoipa::path(get, path = "/v1/provider/{provider}/catalog/agents/{slug}", tag = "provider",
    security(("session" = []), ("provider_key" = [])), params(("provider" = String, Path), ("slug" = String, Path)),
    responses((status = 200, body = AgentDef), (status = 403, body = Problem), (status = 404, body = Problem)))]
pub(crate) async fn get_agent(
    State(state): State<ApiState>,
    caller: ProviderCaller,
    Path((_p, slug)): Path<(String, String)>,
) -> Result<Json<AgentDef>, Problem> {
    let mut tx = ever_ops_db::tenant_tx(&state.inner.app, &caller.scope).await?;
    let def = ever_ops_domain_catalog::agents::get(&mut tx, caller.provider_id, &slug).await?;
    tx.commit().await?;
    def.map(Json).ok_or_else(Problem::not_found)
}

/// Changes an agent definition (`If-Match`). A material change of a published entry of an external
/// provider goes back to Ever Ops moderation.
#[utoipa::path(patch, path = "/v1/provider/{provider}/catalog/agents/{slug}", tag = "provider",
    security(("session" = []), ("provider_key" = [])),
    params(("provider" = String, Path), ("slug" = String, Path), ("If-Match" = String, Header)), request_body = AgentPatch,
    responses((status = 200, body = AgentDef), (status = 403, body = Problem), (status = 404, body = Problem),
              (status = 409, body = Problem), (status = 422, body = Problem), (status = 428, body = Problem)))]
pub(crate) async fn patch_agent(
    State(state): State<ApiState>,
    caller: ProviderCaller,
    Path((_p, slug)): Path<(String, String)>,
    if_match: IfMatch,
    Body(patch): Body<AgentPatch>,
) -> Result<Json<AgentDef>, Problem> {
    caller.require("provider.catalog.write")?;
    caller.require_writable()?;
    let mut tx = ever_ops_db::tenant_tx(&state.inner.app, &caller.scope).await?;
    let (_, after) = ever_ops_domain_catalog::agents::update(
        &mut tx,
        caller.provider_id,
        &slug,
        &if_match.0,
        &patch,
    )
    .await?;
    record(
        &mut tx,
        &caller,
        "provider.catalog.write",
        "catalog.agent.updated",
        "agent",
        after.id,
        serde_json::to_value(&patch).unwrap_or_default(),
    )
    .await?;
    tx.commit().await?;
    Ok(Json(after))
}

/// Switches an agent between Operated and Automated (a person — owner or admin — never a key).
#[utoipa::path(post, path = "/v1/provider/{provider}/catalog/agents/{slug}/managed", tag = "provider",
    security(("session" = [])), params(("provider" = String, Path), ("slug" = String, Path)), request_body = ManagedSwitch,
    responses((status = 200, body = AgentDef), (status = 403, body = Problem), (status = 404, body = Problem),
              (status = 409, body = Problem), (status = 422, body = Problem)))]
pub(crate) async fn set_managed(
    State(state): State<ApiState>,
    caller: ProviderCaller,
    Path((_p, slug)): Path<(String, String)>,
    Body(body): Body<ManagedSwitch>,
) -> Result<Json<AgentDef>, Problem> {
    caller.require("provider.catalog.write")?;
    caller.require_writable()?;
    let person = caller.person()?.user_id;
    let mut tx = ever_ops_db::tenant_tx(&state.inner.app, &caller.scope).await?;
    let (_, after) = ever_ops_domain_catalog::agents::set_managed(
        &mut tx,
        caller.provider_id,
        person,
        &slug,
        &body,
    )
    .await?;
    record(
        &mut tx,
        &caller,
        "provider.catalog.write",
        "catalog.managed_changed",
        "agent",
        after.id,
        serde_json::json!({ "managed": after.managed }),
    )
    .await?;
    tx.commit().await?;
    Ok(Json(after))
}

// ── humans ─────────────────────────────────────────────────────────────────────────────────────

/// The provider's people.
#[utoipa::path(get, path = "/v1/provider/{provider}/catalog/humans", tag = "provider",
    security(("session" = []), ("provider_key" = [])), params(("provider" = String, Path)),
    responses((status = 200, body = Page<PersonDef>), (status = 403, body = Problem)))]
pub(crate) async fn list_humans(
    State(state): State<ApiState>,
    caller: ProviderCaller,
) -> Result<Json<Page<PersonDef>>, Problem> {
    let mut tx = ever_ops_db::tenant_tx(&state.inner.app, &caller.scope).await?;
    let list = ever_ops_domain_catalog::people::list(&mut tx, caller.provider_id).await?;
    tx.commit().await?;
    Ok(Json(Page::all(list)))
}

/// Creates a person (draft). 🔁 No rate: a human's price is the Ever Now human profile's.
#[utoipa::path(post, path = "/v1/provider/{provider}/catalog/humans", tag = "provider",
    security(("session" = []), ("provider_key" = [])),
    params(("provider" = String, Path), ("Idempotency-Key" = String, Header)), request_body = PersonDraft,
    responses((status = 201, body = PersonDef), (status = 403, body = Problem), (status = 409, body = Problem),
              (status = 422, body = Problem)))]
pub(crate) async fn create_human(
    State(state): State<ApiState>,
    caller: ProviderCaller,
    key: IdempotencyKey,
    Body(body): Body<PersonDraft>,
) -> Result<Response, Problem> {
    caller.require("provider.catalog.write")?;
    caller.require_writable()?;
    let principal = caller.principal_id();
    let mut tx = ever_ops_db::tenant_tx(&state.inner.app, &caller.scope).await?;
    let op = format!("POST /v1/provider/{}/catalog/humans", caller.provider_id);
    if let Claim::Replay(res) = idempotency::claim(&mut tx, &principal, &key, &op, &body).await? {
        return Ok(res);
    }
    let def = ever_ops_domain_catalog::people::create(&mut tx, caller.provider_id, &body).await?;
    record(
        &mut tx,
        &caller,
        "provider.catalog.write",
        "catalog.person.created",
        "person",
        def.id,
        serde_json::json!({ "slug": def.slug }),
    )
    .await?;
    idempotency::store(&mut tx, &principal, &key, StatusCode::CREATED, &def).await?;
    tx.commit().await?;
    Ok((StatusCode::CREATED, Json(def)).into_response())
}

/// One person.
#[utoipa::path(get, path = "/v1/provider/{provider}/catalog/humans/{slug}", tag = "provider",
    security(("session" = []), ("provider_key" = [])), params(("provider" = String, Path), ("slug" = String, Path)),
    responses((status = 200, body = PersonDef), (status = 403, body = Problem), (status = 404, body = Problem)))]
pub(crate) async fn get_human(
    State(state): State<ApiState>,
    caller: ProviderCaller,
    Path((_p, slug)): Path<(String, String)>,
) -> Result<Json<PersonDef>, Problem> {
    let mut tx = ever_ops_db::tenant_tx(&state.inner.app, &caller.scope).await?;
    let def = ever_ops_domain_catalog::people::get(&mut tx, caller.provider_id, &slug).await?;
    tx.commit().await?;
    def.map(Json).ok_or_else(Problem::not_found)
}

/// Changes a person (`If-Match`).
#[utoipa::path(patch, path = "/v1/provider/{provider}/catalog/humans/{slug}", tag = "provider",
    security(("session" = []), ("provider_key" = [])),
    params(("provider" = String, Path), ("slug" = String, Path), ("If-Match" = String, Header)), request_body = PersonPatch,
    responses((status = 200, body = PersonDef), (status = 403, body = Problem), (status = 404, body = Problem),
              (status = 409, body = Problem), (status = 422, body = Problem), (status = 428, body = Problem)))]
pub(crate) async fn patch_human(
    State(state): State<ApiState>,
    caller: ProviderCaller,
    Path((_p, slug)): Path<(String, String)>,
    if_match: IfMatch,
    Body(patch): Body<PersonPatch>,
) -> Result<Json<PersonDef>, Problem> {
    caller.require("provider.catalog.write")?;
    caller.require_writable()?;
    let mut tx = ever_ops_db::tenant_tx(&state.inner.app, &caller.scope).await?;
    let (_, after) = ever_ops_domain_catalog::people::update(
        &mut tx,
        caller.provider_id,
        &slug,
        &if_match.0,
        &patch,
    )
    .await?;
    record(
        &mut tx,
        &caller,
        "provider.catalog.write",
        "catalog.person.updated",
        "person",
        after.id,
        serde_json::to_value(&patch).unwrap_or_default(),
    )
    .await?;
    tx.commit().await?;
    Ok(Json(after))
}

// ── teams ──────────────────────────────────────────────────────────────────────────────────────

/// The provider's teams with their current members.
#[utoipa::path(get, path = "/v1/provider/{provider}/catalog/teams", tag = "provider",
    security(("session" = []), ("provider_key" = [])), params(("provider" = String, Path)),
    responses((status = 200, body = Page<TeamDef>), (status = 403, body = Problem)))]
pub(crate) async fn list_teams(
    State(state): State<ApiState>,
    caller: ProviderCaller,
) -> Result<Json<Page<TeamDef>>, Problem> {
    let mut tx = ever_ops_db::tenant_tx(&state.inner.app, &caller.scope).await?;
    let list = ever_ops_domain_teams::list(&mut tx, caller.provider_id).await?;
    tx.commit().await?;
    Ok(Json(Page::all(list)))
}

/// Creates a team (draft). 🔁 No billing mode and no rate: both are the Ever Now listing's.
#[utoipa::path(post, path = "/v1/provider/{provider}/catalog/teams", tag = "provider",
    security(("session" = []), ("provider_key" = [])),
    params(("provider" = String, Path), ("Idempotency-Key" = String, Header)), request_body = TeamDraft,
    responses((status = 201, body = TeamDef), (status = 403, body = Problem), (status = 409, body = Problem),
              (status = 422, body = Problem)))]
pub(crate) async fn create_team(
    State(state): State<ApiState>,
    caller: ProviderCaller,
    key: IdempotencyKey,
    Body(body): Body<TeamDraft>,
) -> Result<Response, Problem> {
    caller.require("provider.catalog.write")?;
    caller.require_writable()?;
    let principal = caller.principal_id();
    let mut tx = ever_ops_db::tenant_tx(&state.inner.app, &caller.scope).await?;
    let op = format!("POST /v1/provider/{}/catalog/teams", caller.provider_id);
    if let Claim::Replay(res) = idempotency::claim(&mut tx, &principal, &key, &op, &body).await? {
        return Ok(res);
    }
    let def = ever_ops_domain_teams::create(&mut tx, caller.provider_id, &body).await?;
    record(
        &mut tx,
        &caller,
        "provider.catalog.write",
        "catalog.team.created",
        "team",
        def.id,
        serde_json::json!({ "slug": def.slug }),
    )
    .await?;
    idempotency::store(&mut tx, &principal, &key, StatusCode::CREATED, &def).await?;
    tx.commit().await?;
    Ok((StatusCode::CREATED, Json(def)).into_response())
}

/// One team with its members.
#[utoipa::path(get, path = "/v1/provider/{provider}/catalog/teams/{slug}", tag = "provider",
    security(("session" = []), ("provider_key" = [])), params(("provider" = String, Path), ("slug" = String, Path)),
    responses((status = 200, body = TeamDef), (status = 403, body = Problem), (status = 404, body = Problem)))]
pub(crate) async fn get_team(
    State(state): State<ApiState>,
    caller: ProviderCaller,
    Path((_p, slug)): Path<(String, String)>,
) -> Result<Json<TeamDef>, Problem> {
    let mut tx = ever_ops_db::tenant_tx(&state.inner.app, &caller.scope).await?;
    let def = ever_ops_domain_teams::get(&mut tx, caller.provider_id, &slug).await?;
    tx.commit().await?;
    def.map(Json).ok_or_else(Problem::not_found)
}

/// Changes a team (`If-Match`; `billing_mode` is refused — it is mirrored from Ever Now).
#[utoipa::path(patch, path = "/v1/provider/{provider}/catalog/teams/{slug}", tag = "provider",
    security(("session" = []), ("provider_key" = [])),
    params(("provider" = String, Path), ("slug" = String, Path), ("If-Match" = String, Header)), request_body = TeamPatch,
    responses((status = 200, body = TeamDef), (status = 403, body = Problem), (status = 404, body = Problem),
              (status = 409, body = Problem), (status = 422, body = Problem), (status = 428, body = Problem)))]
pub(crate) async fn patch_team(
    State(state): State<ApiState>,
    caller: ProviderCaller,
    Path((_p, slug)): Path<(String, String)>,
    if_match: IfMatch,
    Body(patch): Body<TeamPatch>,
) -> Result<Json<TeamDef>, Problem> {
    caller.require("provider.catalog.write")?;
    caller.require_writable()?;
    let mut tx = ever_ops_db::tenant_tx(&state.inner.app, &caller.scope).await?;
    let (_, after) =
        ever_ops_domain_teams::update(&mut tx, caller.provider_id, &slug, &if_match.0, &patch)
            .await?;
    record(
        &mut tx,
        &caller,
        "provider.catalog.write",
        "catalog.team.updated",
        "team",
        after.id,
        serde_json::to_value(&patch).unwrap_or_default(),
    )
    .await?;
    tx.commit().await?;
    Ok(Json(after))
}

/// Replaces the team's members (`If-Match`): same provider, operated ⇒ operator, automated ⇒
/// the provider's acceptance; leaving members keep their history.
#[utoipa::path(put, path = "/v1/provider/{provider}/catalog/teams/{slug}/members", tag = "provider",
    security(("session" = []), ("provider_key" = [])),
    params(("provider" = String, Path), ("slug" = String, Path), ("If-Match" = String, Header)), request_body = MembersInput,
    responses((status = 200, body = TeamDef), (status = 403, body = Problem), (status = 404, body = Problem),
              (status = 409, body = Problem), (status = 422, body = Problem), (status = 428, body = Problem)))]
pub(crate) async fn put_members(
    State(state): State<ApiState>,
    caller: ProviderCaller,
    Path((_p, slug)): Path<(String, String)>,
    if_match: IfMatch,
    Body(body): Body<MembersInput>,
) -> Result<Json<TeamDef>, Problem> {
    caller.require("provider.catalog.write")?;
    caller.require_writable()?;
    if body
        .members
        .iter()
        .any(|m| m.accept_responsibility == Some(true))
    {
        caller.person()?;
    }
    let actor = caller.acting_user();
    let mut tx = ever_ops_db::tenant_tx(&state.inner.app, &caller.scope).await?;
    let after = ever_ops_domain_teams::set_members(
        &mut tx,
        caller.provider_id,
        actor,
        &slug,
        &if_match.0,
        &body,
    )
    .await?;
    let ids: Vec<String> = after
        .members
        .iter()
        .map(|m| format!("{}:{}", m.kind, m.slug))
        .collect();
    record(
        &mut tx,
        &caller,
        "provider.catalog.write",
        "catalog.team.members_changed",
        "team",
        after.id,
        serde_json::json!({ "members": ids }),
    )
    .await?;
    tx.commit().await?;
    Ok(Json(after))
}

/// The composition guard (also run before "List on Ever Now"): `{ok, checks[]}`; no price floor.
#[utoipa::path(get, path = "/v1/provider/{provider}/catalog/teams/{slug}/check", tag = "provider",
    security(("session" = []), ("provider_key" = [])), params(("provider" = String, Path), ("slug" = String, Path)),
    responses((status = 200, body = Composition), (status = 403, body = Problem), (status = 404, body = Problem)))]
pub(crate) async fn check_team(
    State(state): State<ApiState>,
    caller: ProviderCaller,
    Path((_p, slug)): Path<(String, String)>,
) -> Result<Json<Composition>, Problem> {
    let mut tx = ever_ops_db::tenant_tx(&state.inner.app, &caller.scope).await?;
    let c = ever_ops_domain_teams::check_composition(&mut tx, caller.provider_id, &slug).await?;
    tx.commit().await?;
    Ok(Json(c))
}

// ── publication, links, mirror ─────────────────────────────────────────────────────────────────

/// `?channel=`.
#[derive(Debug, Deserialize, utoipa::IntoParams)]
pub(crate) struct ChannelQuery {
    /// `provider_site` (default: the profile's publication on the provider's own feed), `ever_now` ("List on
    /// Ever Now": the profile's Ever Now account in the provider's seller workspace) or `ever_works` (a
    /// recorded intent: the Ever Works bridge is not built yet). Unpublishing pauses every channel (an
    /// Ever Now account is paused, never closed).
    channel: Option<String>,
}

/// Publication result.
#[derive(Debug, Serialize, ToSchema)]
pub(crate) struct PublicationState {
    /// `draft` | `published` | `hidden` | `archived`.
    publication: String,
    /// `pending` | `approved` | `changes_requested` | `hidden` — a first publication of an external
    /// provider waits for Ever Ops moderation; internal providers are auto-approved.
    moderation: String,
    /// `provider_site` | `ever_now` | `ever_works`.
    channel: String,
    /// `channel=ever_now`: the profile's Ever Now link.
    #[serde(skip_serializing_if = "Option::is_none")]
    ever_now: Option<ever_ops_domain_catalog::evernow::Listed>,
    /// `channel=ever_works`: what was recorded.
    #[serde(skip_serializing_if = "Option::is_none")]
    note: Option<String>,
}

fn table_of(kind: &str) -> Result<(&'static str, &'static str), Problem> {
    match kind {
        "agents" => Ok(("agent_profiles", "agent")),
        "humans" => Ok(("people", "person")),
        "teams" => Ok(("teams", "team")),
        _ => Err(Problem::not_found()),
    }
}

fn channel_of(q: &ChannelQuery) -> Result<&'static str, Problem> {
    match q.channel.as_deref().unwrap_or("provider_site") {
        "provider_site" => Ok("provider_site"),
        "ever_now" => Ok("ever_now"),
        "ever_works" => Ok("ever_works"),
        _ => Err(Problem::invalid(
            "channel",
            "enum_invalid",
            "channel is provider_site, ever_now or ever_works",
        )),
    }
}

/// `channel=ever_works`: the Ever Works marketplace bridge is not built yet — the intent is recorded on the
/// profile's sync row (`catalog_sync`, target `ever_works`, status `disabled`), nothing leaves Ever Ops.
async fn ever_works(
    state: &ApiState,
    caller: &ProviderCaller,
    kind: &str,
    slug: &str,
    publish: bool,
) -> Result<Json<PublicationState>, Problem> {
    caller.require("provider.catalog.publish")?;
    caller.require_writable()?;
    let (table, target) = table_of(kind)?;
    let mut tx = ever_ops_db::tenant_tx(&state.inner.app, &caller.scope).await?;
    let row: Option<(Uuid, String, String)> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT id, publication::text, moderation::text FROM {table} WHERE slug = $1 AND provider_id = $2 \
           AND provider_id = ANY (app_provider_ids()) AND archived_at IS NULL"
    )))
    .bind(slug)
    .bind(caller.provider_id)
    .fetch_optional(&mut *tx)
    .await?;
    let (id, publication, moderation) = row.ok_or_else(Problem::not_found)?;
    let note = if publish {
        "recorded: the Ever Works marketplace bridge is not built yet; nothing was sent"
    } else {
        "recorded: withdrawn from the Ever Works channel (nothing had been sent)"
    };
    record(
        &mut tx,
        caller,
        "provider.catalog.publish",
        if publish {
            "catalog.channel_requested"
        } else {
            "catalog.channel_withdrawn"
        },
        target,
        id,
        serde_json::json!({ "slug": slug, "channel": "ever_works" }),
    )
    .await?;
    tx.commit().await?;
    let mut sys = state.inner.sys.acquire().await?;
    sqlx::query(
        "INSERT INTO catalog_sync (provider_id, subject_kind, subject_id, target, status, last_error) \
         VALUES ($1, $2, $3, 'ever_works', 'disabled', $4) \
         ON CONFLICT (subject_kind, subject_id, target) DO UPDATE SET status = 'disabled', last_error = EXCLUDED.last_error",
    )
    .bind(caller.provider_id)
    .bind(target)
    .bind(id)
    .bind(note)
    .execute(&mut *sys)
    .await?;
    Ok(Json(PublicationState {
        publication,
        moderation,
        channel: "ever_works".to_owned(),
        ever_now: None,
        note: Some(note.to_owned()),
    }))
}

async fn publication(
    state: &ApiState,
    caller: &ProviderCaller,
    kind: &str,
    slug: &str,
    publish: bool,
) -> Result<Json<PublicationState>, Problem> {
    caller.require("provider.catalog.publish")?;
    caller.require_writable()?;
    let (table, target) = table_of(kind)?;
    let mut tx = ever_ops_db::tenant_tx(&state.inner.app, &caller.scope).await?;
    if publish && kind == "teams" {
        // Locks the team row first, so no member change commits between the guard and the publish.
        ever_ops_domain_teams::guard_publishable(&mut tx, caller.provider_id, slug).await?;
    }
    let (publication, moderation) = ever_ops_domain_catalog::agents::set_publication(
        &mut tx,
        table,
        caller.provider_id,
        slug,
        publish,
    )
    .await?;
    let action = if publish {
        "catalog.published"
    } else {
        "catalog.unpublished"
    };
    let id: Uuid = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT id FROM {table} WHERE slug = $1 AND provider_id = $2 AND provider_id = ANY (app_provider_ids())"
    )))
    .bind(slug)
    .bind(caller.provider_id)
    .fetch_one(&mut *tx)
    .await?;
    record(
        &mut tx,
        caller,
        "provider.catalog.publish",
        action,
        target,
        id,
        serde_json::json!({ "slug": slug, "channel": "provider_site", "moderation": moderation }),
    )
    .await?;
    tx.commit().await?;
    Ok(Json(PublicationState {
        publication,
        moderation,
        channel: "provider_site".to_owned(),
        ever_now: None,
        note: None,
    }))
}

/// Publishes a profile on the provider's own feed (`channel=provider_site`).
#[utoipa::path(post, path = "/v1/provider/{provider}/catalog/{kind}/{slug}/publish", tag = "provider",
    security(("session" = []), ("provider_key" = [])),
    params(("provider" = String, Path), ("kind" = String, Path, description = "`agents` | `humans` | `teams`"),
           ("slug" = String, Path), ChannelQuery),
    responses((status = 200, body = PublicationState), (status = 403, body = Problem), (status = 404, body = Problem),
              (status = 409, body = Problem), (status = 422, body = Problem)))]
pub(crate) async fn publish(
    State(state): State<ApiState>,
    caller: ProviderCaller,
    Path((_p, kind, slug)): Path<(String, String, String)>,
    Query(q): Query<ChannelQuery>,
) -> Result<Json<PublicationState>, Problem> {
    match channel_of(&q)? {
        "ever_now" => {
            let listed = crate::routes::ever_now::list(&state, &caller, &kind, &slug).await?;
            let (table, _) = table_of(&kind)?;
            let mut tx = ever_ops_db::tenant_tx(&state.inner.app, &caller.scope).await?;
            let (publication, moderation): (String, String) = sqlx::query_as(sqlx::AssertSqlSafe(format!(
                "SELECT publication::text, moderation::text FROM {table} WHERE slug = $1 AND provider_id = $2 \
                   AND provider_id = ANY (app_provider_ids())"
            )))
            .bind(&slug)
            .bind(caller.provider_id)
            .fetch_one(&mut *tx)
            .await?;
            tx.commit().await?;
            Ok(Json(PublicationState {
                publication,
                moderation,
                channel: "ever_now".to_owned(),
                ever_now: Some(listed),
                note: None,
            }))
        }
        "ever_works" => ever_works(&state, &caller, &kind, &slug, true).await,
        _ => publication(&state, &caller, &kind, &slug, true).await,
    }
}

/// Unpublishes a profile (kept as a draft; nothing is deleted).
#[utoipa::path(post, path = "/v1/provider/{provider}/catalog/{kind}/{slug}/unpublish", tag = "provider",
    security(("session" = []), ("provider_key" = [])),
    params(("provider" = String, Path), ("kind" = String, Path, description = "`agents` | `humans` | `teams`"),
           ("slug" = String, Path), ChannelQuery),
    responses((status = 200, body = PublicationState), (status = 403, body = Problem), (status = 404, body = Problem),
              (status = 422, body = Problem)))]
pub(crate) async fn unpublish(
    State(state): State<ApiState>,
    caller: ProviderCaller,
    Path((_p, kind, slug)): Path<(String, String, String)>,
    Query(q): Query<ChannelQuery>,
) -> Result<Json<PublicationState>, Problem> {
    match channel_of(&q)? {
        "ever_works" => ever_works(&state, &caller, &kind, &slug, false).await,
        // the profile's publication drives every channel: unpublished = paused on Ever Now, never closed
        _ => publication(&state, &caller, &kind, &slug, false).await,
    }
}

/// The provider's Ever Now profile links (created by "List on Ever Now").
#[utoipa::path(get, path = "/v1/provider/{provider}/catalog/ever-now-links", tag = "provider",
    security(("session" = []), ("provider_key" = [])), params(("provider" = String, Path)),
    responses((status = 200, body = Page<ProfileLink>), (status = 403, body = Problem)))]
pub(crate) async fn list_links(
    State(state): State<ApiState>,
    caller: ProviderCaller,
) -> Result<Json<Page<ProfileLink>>, Problem> {
    let mut tx = ever_ops_db::tenant_tx(&state.inner.app, &caller.scope).await?;
    let links = ever_ops_domain_catalog::links::list(&mut tx, caller.provider_id).await?;
    tx.commit().await?;
    Ok(Json(Page::all(links)))
}

/// The mirrored Ever Now listing of one profile (read-only).
#[derive(Debug, Serialize, ToSchema)]
pub(crate) struct PriceMirrorView {
    /// `agents` | `humans` | `teams`.
    kind: String,
    /// The profile's slug.
    slug: String,
    /// The current mirror (absent until the profile is listed on Ever Now and its listing read).
    #[serde(skip_serializing_if = "Option::is_none")]
    listing: Option<ListingMirror>,
    /// Where prices, discounts and availability are edited: Ever Now's seller console.
    edit_on: String,
    /// That console's page for this profile (absent when the instance has no Ever Now).
    #[serde(skip_serializing_if = "Option::is_none")]
    console_url: Option<String>,
}

/// The profile's listing as mirrored from Ever Now — price, block discounts, billing mode, member
/// rates, trial slot, next slot — each with `source: ever_now` and `read_at`. **Read-only**: there is
/// no write route; prices are edited in Ever Now (api-spec §5A.2 `…/prices`; served here as
/// `…/price-mirror` so no route segment is named `prices`, M9).
#[utoipa::path(get, path = "/v1/provider/{provider}/catalog/{kind}/{slug}/price-mirror", tag = "provider",
    security(("session" = []), ("provider_key" = [])),
    params(("provider" = String, Path), ("kind" = String, Path, description = "`agents` | `humans` | `teams`"),
           ("slug" = String, Path)),
    responses((status = 200, body = PriceMirrorView), (status = 403, body = Problem), (status = 404, body = Problem)))]
pub(crate) async fn price_mirror(
    State(state): State<ApiState>,
    caller: ProviderCaller,
    Path((_p, kind, slug)): Path<(String, String, String)>,
) -> Result<Json<PriceMirrorView>, Problem> {
    let (table, subject) = table_of(&kind)?;
    let mut tx = ever_ops_db::tenant_tx(&state.inner.app, &caller.scope).await?;
    let id: Option<Uuid> = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT id FROM {table} WHERE slug = $1 AND provider_id = $2 AND provider_id = ANY (app_provider_ids()) AND archived_at IS NULL"
    )))
    .bind(&slug)
    .bind(caller.provider_id)
    .fetch_optional(&mut *tx)
    .await?;
    let id = id.ok_or_else(Problem::not_found)?;
    let listing = ever_ops_domain_catalog::mirror::current(&mut tx, subject, id).await?;
    let handle: Option<String> = sqlx::query_scalar(
        "SELECT handle::text FROM ever_now_profile_links WHERE subject_kind = $1 AND subject_id = $2            AND provider_id = $3 AND archived_at IS NULL",
    )
    .bind(subject)
    .bind(id)
    .bind(caller.provider_id)
    .fetch_optional(&mut *tx)
    .await?;
    tx.commit().await?;
    let console_url = super::ever_now::console_url(&state, handle.as_deref());
    Ok(Json(PriceMirrorView {
        kind,
        slug,
        listing,
        edit_on: "Ever Now seller console".to_owned(),
        console_url,
    }))
}

/// The provider catalogue routes.
pub(crate) fn routes() -> OpenApiRouter<ApiState> {
    OpenApiRouter::new()
        .routes(routes!(list_agents, create_agent))
        .routes(routes!(get_agent, patch_agent))
        .routes(routes!(set_managed))
        .routes(routes!(list_humans, create_human))
        .routes(routes!(get_human, patch_human))
        .routes(routes!(list_teams, create_team))
        .routes(routes!(get_team, patch_team))
        .routes(routes!(put_members))
        .routes(routes!(check_team))
        .routes(routes!(publish))
        .routes(routes!(unpublish))
        .routes(routes!(list_links))
        .routes(routes!(price_mirror))
}
