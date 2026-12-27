// SPDX-License-Identifier: Apache-2.0
//! The public catalogue (api-spec §4.1) and the catalogue read feed for agency sites that integrate
//! with Ever Ops directly (§4.4a; **not used by sample-agency.example.com**): operational facts of published,
//! moderation-approved profiles of active providers and their Ever Now links — **no price and no
//! availability** (the M9 gate refuses any price-like field on `/v1/public/*`). Answers carry a
//! strong `ETag` and `Cache-Control: public, max-age=60, stale-while-revalidate=300`; a publish or a
//! Ever Now link change changes the feed body and so its `ETag`.

use axum::Json;
use axum::extract::{Path, Query, State};
use ever_ops_core::principal::TenantScope;
use ever_ops_domain_catalog::public::{
    AgentCard, AgentProfile, AgentQuery, PersonCard, PublicProvider,
};
use ever_ops_domain_teams::TeamCard;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use crate::ApiState;
use crate::problem::Problem;
use crate::routes::Page;

async fn public_tx(
    state: &ApiState,
) -> Result<sqlx::Transaction<'static, sqlx::Postgres>, Problem> {
    Ok(ever_ops_db::tenant_tx(&state.inner.app, &TenantScope::public()).await?)
}

/// Active providers.
#[utoipa::path(get, path = "/v1/public/providers", tag = "public",
    responses((status = 200, body = Page<PublicProvider>)))]
pub(crate) async fn providers(
    State(state): State<ApiState>,
) -> Result<Json<Page<PublicProvider>>, Problem> {
    let mut tx = public_tx(&state).await?;
    let list = ever_ops_domain_catalog::public::providers(&mut tx, None).await?;
    tx.commit().await?;
    Ok(Json(Page::all(list)))
}

/// One active provider.
#[utoipa::path(get, path = "/v1/public/providers/{slug}", tag = "public", params(("slug" = String, Path)),
    responses((status = 200, body = PublicProvider), (status = 404, body = Problem)))]
pub(crate) async fn provider(
    State(state): State<ApiState>,
    Path(slug): Path<String>,
) -> Result<Json<PublicProvider>, Problem> {
    let mut tx = public_tx(&state).await?;
    let found = ever_ops_domain_catalog::public::providers(&mut tx, Some(&slug))
        .await?
        .into_iter()
        .next();
    tx.commit().await?;
    found.map(Json).ok_or_else(Problem::not_found)
}

/// Published agents (cards; no price, no availability).
#[utoipa::path(get, path = "/v1/public/agents", tag = "public", params(AgentQuery),
    responses((status = 200, body = Page<AgentCard>)))]
pub(crate) async fn agents(
    State(state): State<ApiState>,
    Query(q): Query<AgentQuery>,
) -> Result<Json<Page<AgentCard>>, Problem> {
    let mut tx = public_tx(&state).await?;
    let list = ever_ops_domain_catalog::public::agents(&mut tx, &q).await?;
    tx.commit().await?;
    Ok(Json(Page::all(list)))
}

/// One published agent.
#[utoipa::path(get, path = "/v1/public/agents/{slug}", tag = "public", params(("slug" = String, Path)),
    responses((status = 200, body = AgentProfile), (status = 404, body = Problem)))]
pub(crate) async fn agent(
    State(state): State<ApiState>,
    Path(slug): Path<String>,
) -> Result<Json<AgentProfile>, Problem> {
    let mut tx = public_tx(&state).await?;
    let found = ever_ops_domain_catalog::public::agent(&mut tx, &slug).await?;
    tx.commit().await?;
    found.map(Json).ok_or_else(Problem::not_found)
}

/// `?provider=&operators_only=`.
#[derive(Debug, Deserialize, utoipa::IntoParams)]
pub(crate) struct PeopleQuery {
    /// Provider slug.
    provider: Option<String>,
    /// Only operators.
    operators_only: Option<bool>,
}

/// Published people.
#[utoipa::path(get, path = "/v1/public/people", tag = "public", params(PeopleQuery),
    responses((status = 200, body = Page<PersonCard>)))]
pub(crate) async fn people(
    State(state): State<ApiState>,
    Query(q): Query<PeopleQuery>,
) -> Result<Json<Page<PersonCard>>, Problem> {
    let mut tx = public_tx(&state).await?;
    let list = ever_ops_domain_catalog::public::people(
        &mut tx,
        q.provider.as_deref(),
        q.operators_only.unwrap_or(false),
    )
    .await?;
    tx.commit().await?;
    Ok(Json(Page::all(list)))
}

/// One published person.
#[utoipa::path(get, path = "/v1/public/people/{slug}", tag = "public", params(("slug" = String, Path)),
    responses((status = 200, body = PersonCard), (status = 404, body = Problem)))]
pub(crate) async fn person(
    State(state): State<ApiState>,
    Path(slug): Path<String>,
) -> Result<Json<PersonCard>, Problem> {
    let mut tx = public_tx(&state).await?;
    let found = ever_ops_domain_catalog::public::person(&mut tx, &slug).await?;
    tx.commit().await?;
    found.map(Json).ok_or_else(Problem::not_found)
}

/// `?provider=`.
#[derive(Debug, Deserialize, utoipa::IntoParams)]
pub(crate) struct TeamQuery {
    /// Provider slug.
    provider: Option<String>,
}

/// Published teams (billing mode + its sentence; no price).
#[utoipa::path(get, path = "/v1/public/teams", tag = "public", params(TeamQuery),
    responses((status = 200, body = Page<TeamCard>)))]
pub(crate) async fn teams(
    State(state): State<ApiState>,
    Query(q): Query<TeamQuery>,
) -> Result<Json<Page<TeamCard>>, Problem> {
    let mut tx = public_tx(&state).await?;
    let list = ever_ops_domain_teams::public_list(&mut tx, q.provider.as_deref()).await?;
    tx.commit().await?;
    Ok(Json(Page::all(list)))
}

/// One published team.
#[utoipa::path(get, path = "/v1/public/teams/{slug}", tag = "public", params(("slug" = String, Path)),
    responses((status = 200, body = TeamCard), (status = 404, body = Problem)))]
pub(crate) async fn team(
    State(state): State<ApiState>,
    Path(slug): Path<String>,
) -> Result<Json<TeamCard>, Problem> {
    let mut tx = public_tx(&state).await?;
    let found = ever_ops_domain_teams::public_get(&mut tx, &slug).await?;
    tx.commit().await?;
    found.map(Json).ok_or_else(Problem::not_found)
}

/// The catalogue read feed of one provider (`feed_version` 1, published contract for agency sites).
#[derive(Debug, Serialize, ToSchema)]
pub(crate) struct CatalogFeed {
    /// The feed schema version (changes only additively within `/v1`).
    feed_version: u32,
    /// The provider.
    provider: PublicProvider,
    /// The newest change among the provider's published profiles and Ever Now links.
    #[schema(format = DateTime)]
    updated_at: Option<String>,
    /// Published agents (full).
    agents: Vec<AgentProfile>,
    /// Published humans.
    humans: Vec<PersonCard>,
    /// Published teams (full).
    teams: Vec<TeamCard>,
}

/// The catalogue read feed of a provider (operational facts + Ever Now links; no price).
#[utoipa::path(get, path = "/v1/public/providers/{slug}/catalog", tag = "public", params(("slug" = String, Path)),
    responses((status = 200, body = CatalogFeed), (status = 304, description = "Not modified (If-None-Match)"),
              (status = 404, body = Problem)))]
pub(crate) async fn feed(
    State(state): State<ApiState>,
    Path(slug): Path<String>,
) -> Result<Json<CatalogFeed>, Problem> {
    let mut tx = public_tx(&state).await?;
    let Some(provider) = ever_ops_domain_catalog::public::providers(&mut tx, Some(&slug))
        .await?
        .into_iter()
        .next()
    else {
        return Err(Problem::not_found());
    };
    let id = ever_ops_domain_catalog::public::provider_id(&mut tx, &slug)
        .await?
        .ok_or_else(Problem::not_found)?;
    let agents = ever_ops_domain_catalog::public::agents_of(&mut tx, id).await?;
    let humans = ever_ops_domain_catalog::public::people(&mut tx, Some(&slug), false).await?;
    let teams = ever_ops_domain_teams::public_of(&mut tx, &slug).await?;
    let updated_at = ever_ops_domain_catalog::public::last_change(&mut tx, id)
        .await?
        .and_then(|t| {
            t.format(&time::format_description::well_known::Rfc3339)
                .ok()
        });
    tx.commit().await?;
    Ok(Json(CatalogFeed {
        feed_version: 1,
        provider,
        updated_at,
        agents,
        humans,
        teams,
    }))
}

/// The public routes.
pub(crate) fn routes() -> OpenApiRouter<ApiState> {
    OpenApiRouter::new()
        .routes(routes!(providers))
        .routes(routes!(provider))
        .routes(routes!(feed))
        .routes(routes!(agents))
        .routes(routes!(agent))
        .routes(routes!(people))
        .routes(routes!(person))
        .routes(routes!(teams))
        .routes(routes!(team))
}
