// SPDX-License-Identifier: Apache-2.0
//! Sign-in (magic link, OIDC, sign-out), `/v1/me`, and the meta routes (`/healthz`,
//! `/healthz/version`, `/v1/meta`, `/v1/openapi.json`).
//!
//! OIDC: the browser hops `GET <origin>/v1/auth/oidc/{issuer}/start` and `…/callback` are the web
//! servers' (they own the cookies); behind them they call [`oidc_authorize`] and [`oidc_exchange`] here.
//!
//! The sign-in paths are `/v1/auth/*` (one surface for both origins: `origin` in the body);
//! the web servers and `@ever-ops/api-client` call them, so they stay as they are. They serve what
//! api-spec §3 calls `/v1/client/auth/magic/*` and `/v1/staff/auth/{login,verify}`.

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::IntoResponse;
use ever_ops_auth::Origin;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;

use crate::caller::SignedIn;
use crate::problem::Problem;
use crate::routes::Body;
use crate::{ApiState, Peer};

/// `POST /v1/auth/magic-link` body.
#[derive(Debug, Deserialize, Serialize, ToSchema)]
pub(crate) struct MagicLinkRequest {
    /// The address to send the link to.
    email: String,
    /// `web` (default) or `admin`: which origin the link opens.
    #[serde(default)]
    origin: Option<String>,
    /// Honeypot: a real person never fills it; bots do. Filled → accepted, nothing sent.
    #[serde(default)]
    website: Option<String>,
}

/// `202` answer of the sign-in request (whether or not the address has an account).
#[derive(Debug, Serialize, ToSchema)]
pub(crate) struct Accepted {
    /// Always `accepted`.
    status: &'static str,
    /// Whether this instance delivers mail at all (`EVER_OPS_MAIL_PROVIDER` ≠ `none`).
    #[serde(skip_serializing_if = "Option::is_none")]
    delivered: Option<bool>,
}

fn origin_of(raw: Option<&str>) -> Result<Origin, Problem> {
    match raw.unwrap_or("web") {
        "web" => Ok(Origin::Web),
        "admin" => Ok(Origin::Admin),
        _ => Err(Problem::invalid(
            "origin",
            "enum_invalid",
            "origin must be web or admin",
        )),
    }
}

fn rate_limited() -> Problem {
    Problem::new(
        StatusCode::TOO_MANY_REQUESTS,
        "rate_limited",
        "Too many requests",
    )
}

/// Mails a one-time sign-in link (15 min). Always `202` for a valid request, whether or not the
/// address has an account (no account enumeration); honeypot and per-IP / per-address limits.
#[utoipa::path(post, path = "/v1/auth/magic-link", tag = "auth", request_body = MagicLinkRequest,
    responses((status = 202, body = Accepted), (status = 422, body = Problem), (status = 429, body = Problem),
              (status = 503, body = Problem)))]
pub(crate) async fn request_magic_link(
    State(state): State<ApiState>,
    Peer(peer): Peer,
    headers: HeaderMap,
    Body(body): Body<MagicLinkRequest>,
) -> Result<impl IntoResponse, Problem> {
    let ip = state.client_ip(&headers, peer);
    if !state.inner.ip_limiter.allow(&ip) {
        state.inner.metrics.form("sign_in", "rate_limited");
        return Err(rate_limited());
    }
    let origin = origin_of(body.origin.as_deref())?;
    if body
        .website
        .as_deref()
        .is_some_and(|w| !w.trim().is_empty())
    {
        tracing::info!("honeypot filled: sign-in request dropped");
        state.inner.metrics.form("sign_in", "honeypot");
        return Ok((
            StatusCode::ACCEPTED,
            Json(Accepted {
                status: "accepted",
                delivered: None,
            }),
        ));
    }
    let email = ever_ops_auth::normalise_email(&body.email)?;
    let token = match ever_ops_auth::issue_magic_link(&state.inner.sys, &email, origin).await {
        Ok(token) => token,
        Err(err) => {
            if matches!(err, ever_ops_auth::AuthError::RateLimited) {
                state.inner.metrics.form("sign_in", "rate_limited");
            }
            return Err(err.into());
        }
    };
    let base = match origin {
        Origin::Web => &state.inner.cfg.public_url,
        Origin::Admin => &state.inner.cfg.admin_url,
    };
    let link = format!("{base}/auth/magic?token={token}");
    let mail = ever_ops_plugin_notify::magic_link_mail(
        &email,
        &link,
        &state.inner.cfg.brand_name,
        ever_ops_auth::MAGIC_LINK_TTL_MINUTES,
    );
    if let Err(err) = state.inner.mail.send(&mail).await {
        tracing::error!(error = %err, provider = state.inner.mail.provider(), "sign-in mail not sent");
        return Err(Problem::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "mail_unavailable",
            "The sign-in e-mail could not be sent",
        ));
    }
    state.inner.metrics.form("sign_in", "accepted");
    Ok((
        StatusCode::ACCEPTED,
        Json(Accepted {
            status: "accepted",
            delivered: Some(state.inner.mail.delivers()),
        }),
    ))
}

/// `POST /v1/auth/magic-link/redeem` body.
#[derive(Debug, Deserialize, Serialize, ToSchema)]
pub(crate) struct RedeemRequest {
    /// The token from the e-mailed link.
    token: String,
    /// `web` (default) or `admin`.
    #[serde(default)]
    origin: Option<String>,
}

/// A new session (the web server keeps the token in its HTTP-only cookie; the API sets none).
#[derive(Debug, Serialize, ToSchema)]
pub(crate) struct SessionView {
    /// The session token (`ops_sess_…`), shown once.
    token: String,
    /// Absolute expiry (30 days on `web`, 12 hours on `admin`).
    #[schema(format = DateTime)]
    expires_at: String,
    /// The signed-in user.
    user_id: Uuid,
    /// Whether this sign-in created the account.
    new_user: bool,
}

/// `POST /v1/auth/magic-link/redeem` answer.
#[derive(Debug, Serialize, ToSchema)]
pub(crate) struct Redeemed {
    /// The session.
    session: SessionView,
}

/// Trades a sign-in link for a session.
#[utoipa::path(post, path = "/v1/auth/magic-link/redeem", tag = "auth", request_body = RedeemRequest,
    responses((status = 200, body = Redeemed), (status = 401, body = Problem), (status = 429, body = Problem)))]
pub(crate) async fn redeem_magic_link(
    State(state): State<ApiState>,
    Peer(peer): Peer,
    headers: HeaderMap,
    Body(body): Body<RedeemRequest>,
) -> Result<Json<Redeemed>, Problem> {
    let ip = state.client_ip(&headers, peer);
    if !state.inner.ip_limiter.allow(&ip) {
        return Err(rate_limited());
    }
    let origin = origin_of(body.origin.as_deref())?;
    let ua = headers
        .get(header::USER_AGENT)
        .and_then(|v| v.to_str().ok());
    let session = match ever_ops_auth::redeem_magic_link(
        &state.inner.sys,
        body.token.trim(),
        origin,
        ua,
        Some(&ip),
    )
    .await
    {
        Ok(session) => {
            state.inner.metrics.signin("magic_link", "success");
            session
        }
        Err(err) => {
            state.inner.metrics.signin("magic_link", "failure");
            return Err(err.into());
        }
    };
    let expires_at = session
        .expires_at
        .format(&time::format_description::well_known::Rfc3339)
        .map_err(|e| Problem::internal(&e))?;
    Ok(Json(Redeemed {
        session: SessionView {
            token: session.token,
            expires_at,
            user_id: session.user_id,
            new_user: session.new_user,
        },
    }))
}

/// Revokes the current session.
#[utoipa::path(post, path = "/v1/auth/sign-out", tag = "auth", security(("session" = [])),
    responses((status = 204, description = "Signed out"), (status = 401, body = Problem)))]
pub(crate) async fn sign_out(
    State(state): State<ApiState>,
    me: SignedIn,
) -> Result<StatusCode, Problem> {
    ever_ops_auth::revoke_session(&state.inner.sys, &me.token).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// `POST /v1/auth/oidc/{issuer}/authorize` body (the web server's start step).
#[derive(Debug, Deserialize, Serialize, ToSchema)]
pub(crate) struct OidcAuthorizeRequest {
    /// `web` (default) or `admin`: whose issuer list and client.
    #[serde(default)]
    origin: Option<String>,
    /// A same-origin path to land on after sign-in (default `/hello`; anything else becomes it).
    #[serde(default)]
    return_to: Option<String>,
    /// Ask the issuer to authenticate the person again (`prompt=login`; step-up). Staff sign-in always does.
    #[serde(default)]
    reauth: bool,
}

/// Where to send the browser, and the sealed attempt its server keeps.
#[derive(Debug, Serialize, ToSchema)]
pub(crate) struct OidcAuthorization {
    /// The issuer's authorization URL (code flow, PKCE S256, `state`, `nonce`).
    authorize_url: String,
    /// The sealed attempt (state, nonce, PKCE verifier, return path): the web server keeps it in an
    /// HttpOnly cookie until the callback and hands it back to [`oidc_exchange`].
    state_cookie: String,
    /// The attempt's lifetime in seconds (the cookie's `Max-Age`).
    max_age_s: i64,
}

fn signin_label(state: &ApiState, origin: Origin, issuer: &str) -> Option<&'static str> {
    state
        .inner
        .sign_in
        .issuer(origin, issuer)
        .map(ever_ops_auth::issuers::OidcIssuer::metric_label)
}

/// Starts an OIDC sign-in with `issuer` (one of the origin's configured issuers).
#[utoipa::path(post, path = "/v1/auth/oidc/{issuer}/authorize", tag = "auth", request_body = OidcAuthorizeRequest,
    params(("issuer" = String, Path, description = "`ever_id` or `rauthy`, as listed for the origin in `EVER_OPS_OIDC_ISSUERS` / `EVER_OPS_OIDC_ADMIN_ISSUERS`")),
    responses((status = 200, body = OidcAuthorization), (status = 404, body = Problem), (status = 422, body = Problem),
              (status = 429, body = Problem), (status = 503, body = Problem)))]
pub(crate) async fn oidc_authorize(
    State(state): State<ApiState>,
    Peer(peer): Peer,
    headers: HeaderMap,
    Path(issuer): Path<String>,
    Body(body): Body<OidcAuthorizeRequest>,
) -> Result<Json<OidcAuthorization>, Problem> {
    let ip = state.client_ip(&headers, peer);
    if !state.inner.oidc_limiter.allow(&ip) {
        return Err(rate_limited());
    }
    let origin = origin_of(body.origin.as_deref())?;
    let auth = state
        .inner
        .oidc
        .authorize(origin, &issuer, body.return_to.as_deref(), body.reauth)
        .await
        .inspect_err(|err| {
            if matches!(err, ever_ops_auth::AuthError::OidcUnavailable(_)) {
                tracing::warn!(issuer = %issuer, error = %err, "OIDC sign-in could not start");
            }
        })?;
    Ok(Json(OidcAuthorization {
        authorize_url: auth.url,
        state_cookie: auth.state_cookie,
        max_age_s: auth.max_age_s,
    }))
}

/// `POST /v1/auth/oidc/{issuer}/exchange` body (the web server's callback step).
#[derive(Debug, Deserialize, Serialize, ToSchema)]
pub(crate) struct OidcExchangeRequest {
    /// `web` (default) or `admin`: must be the origin the attempt started on.
    #[serde(default)]
    origin: Option<String>,
    /// `code` from the callback query.
    code: String,
    /// `state` from the callback query.
    state: String,
    /// The sealed attempt from the state cookie.
    state_cookie: String,
}

/// `POST /v1/auth/oidc/{issuer}/exchange` answer.
#[derive(Debug, Serialize, ToSchema)]
pub(crate) struct OidcSignedIn {
    /// The session (same shape as the magic link's).
    session: SessionView,
    /// The same-origin path to land on.
    return_to: String,
}

/// Finishes an OIDC sign-in: checks the attempt, redeems the code (`client_secret_basic` + PKCE),
/// verifies the ID token and the e-mail, links the subject to a user and opens the session.
#[utoipa::path(post, path = "/v1/auth/oidc/{issuer}/exchange", tag = "auth", request_body = OidcExchangeRequest,
    params(("issuer" = String, Path, description = "`ever_id` or `rauthy`: the issuer the attempt started with")),
    responses((status = 200, body = OidcSignedIn), (status = 401, body = Problem), (status = 403, body = Problem),
              (status = 404, body = Problem), (status = 409, body = Problem), (status = 422, body = Problem),
              (status = 429, body = Problem), (status = 503, body = Problem)))]
pub(crate) async fn oidc_exchange(
    State(state): State<ApiState>,
    Peer(peer): Peer,
    headers: HeaderMap,
    Path(issuer): Path<String>,
    Body(body): Body<OidcExchangeRequest>,
) -> Result<Json<OidcSignedIn>, Problem> {
    let ip = state.client_ip(&headers, peer);
    if !state.inner.oidc_limiter.allow(&ip) {
        return Err(rate_limited());
    }
    let origin = origin_of(body.origin.as_deref())?;
    let label = signin_label(&state, origin, &issuer);
    let ua = headers
        .get(header::USER_AGENT)
        .and_then(|v| v.to_str().ok());
    let signed_in = async {
        let (who, return_to) = state
            .inner
            .oidc
            .exchange(
                origin,
                &issuer,
                body.code.trim(),
                &body.state,
                &body.state_cookie,
            )
            .await?;
        let session =
            ever_ops_auth::sign_in_federated(&state.inner.sys, &who, origin, ua, Some(&ip)).await?;
        Ok::<_, ever_ops_auth::AuthError>((session, return_to))
    }
    .await;
    let (session, return_to) = match signed_in {
        Ok(done) => {
            if let Some(label) = label {
                state.inner.metrics.signin(label, "success");
            }
            done
        }
        Err(err) => {
            if let Some(label) = label {
                state.inner.metrics.signin(label, "failure");
            }
            // the error names the failed check, never a code, token or secret
            tracing::info!(issuer = %issuer, origin = origin.as_db(), error = %err, "OIDC sign-in refused");
            return Err(err.into());
        }
    };
    let expires_at = session
        .expires_at
        .format(&time::format_description::well_known::Rfc3339)
        .map_err(|e| Problem::internal(&e))?;
    Ok(Json(OidcSignedIn {
        session: SessionView {
            token: session.token,
            expires_at,
            user_id: session.user_id,
            new_user: session.new_user,
        },
        return_to,
    }))
}

/// The user part of `/v1/me`.
#[derive(Debug, Serialize, ToSchema)]
pub(crate) struct UserRef {
    /// Id.
    id: Uuid,
    /// E-mail.
    email: String,
    /// Display name.
    display_name: String,
}

/// `GET /v1/me` (read by the web servers).
#[derive(Debug, Serialize, ToSchema)]
pub(crate) struct Me {
    /// The signed-in person.
    user: UserRef,
    /// Their customer organizations.
    orgs: Vec<ever_ops_domain_identities::OrgCard>,
    /// Their providers.
    providers: Vec<ever_ops_domain_providers::ProviderCard>,
    /// Their Ever Ops staff scopes.
    staff_scopes: Vec<String>,
}

/// Who I am, my organizations and providers (read through row-level security).
#[utoipa::path(get, path = "/v1/me", tag = "auth", security(("session" = [])),
    responses((status = 200, body = Me), (status = 401, body = Problem)))]
pub(crate) async fn me(
    State(state): State<ApiState>,
    signed_in: SignedIn,
) -> Result<Json<Me>, Problem> {
    let principal = &signed_in.ctx.principal;
    let mut tx = ever_ops_db::tenant_tx(&state.inner.app, &principal.scope).await?;
    let orgs = ever_ops_domain_identities::my_orgs(&mut tx).await?;
    let providers: Vec<_> = ever_ops_domain_providers::visible(&mut tx)
        .await?
        .into_iter()
        .filter(|p| principal.scope.provider_ids.contains(&p.id))
        .collect();
    tx.commit().await?;
    Ok(Json(Me {
        user: UserRef {
            id: principal.user_id,
            email: principal.email.clone(),
            display_name: principal.display_name.clone(),
        },
        orgs,
        providers,
        staff_scopes: principal.staff_scopes.clone(),
    }))
}

/// Liveness and build.
#[derive(Debug, Serialize, ToSchema)]
pub(crate) struct Health {
    /// `ok` | `degraded`.
    status: &'static str,
    /// `ever-ops`.
    service: &'static str,
    /// Package version.
    version: &'static str,
    /// Build sha.
    build: &'static str,
    /// `hosted` | `selfhost`.
    mode: String,
    /// The roles this process serves.
    roles: Vec<&'static str>,
    /// `ok` | `unreachable`.
    db: &'static str,
}

/// Liveness, build sha and database reachability.
#[utoipa::path(get, path = "/healthz", tag = "meta",
    responses((status = 200, body = Health), (status = 503, body = Health)))]
pub(crate) async fn healthz(State(state): State<ApiState>) -> impl IntoResponse {
    let db = ever_ops_db::ping(&state.inner.app).await.is_ok();
    let status = if db {
        StatusCode::OK
    } else {
        StatusCode::SERVICE_UNAVAILABLE
    };
    (
        status,
        Json(Health {
            status: if db { "ok" } else { "degraded" },
            service: "ever-ops",
            version: ever_ops_core::VERSION,
            build: ever_ops_core::BUILD_SHA,
            mode: state.inner.cfg.mode.to_string(),
            roles: state.inner.roles.iter().map(|r| r.as_str()).collect(),
            db: if db { "ok" } else { "unreachable" },
        }),
    )
}

/// The build sha as plain text (boot smokes compare it).
#[utoipa::path(get, path = "/healthz/version", tag = "meta",
    responses((status = 200, description = "Build sha", content_type = "text/plain", body = String)))]
pub(crate) async fn healthz_version() -> &'static str {
    ever_ops_core::BUILD_SHA
}

/// Sign-in methods on this instance.
#[derive(Debug, Serialize, ToSchema)]
pub(crate) struct AuthMethods {
    /// Magic link available.
    magic_link: bool,
    /// Whether mail is delivered at all.
    mail_delivers: bool,
    /// The customer app's OIDC issuers, in button order (`EVER_OPS_OIDC_ISSUERS`).
    oidc: Vec<String>,
    /// The staff origin's OIDC issuers, in button order (`EVER_OPS_OIDC_ADMIN_ISSUERS`).
    oidc_admin: Vec<String>,
}

/// `GET /v1/meta`.
#[derive(Debug, Serialize, ToSchema)]
pub(crate) struct Meta {
    /// `ever-ops`.
    service: &'static str,
    /// Package version.
    version: &'static str,
    /// Build sha.
    build: &'static str,
    /// `hosted` | `selfhost`.
    mode: String,
    /// Brand name (`Ever Ops` hosted, the agency's on self-host).
    brand: String,
    /// Feature flags and their state.
    flags: std::collections::BTreeMap<String, bool>,
    /// Sign-in methods.
    auth: AuthMethods,
    /// Always `false`: Ever Ops has no commerce (Now-vs-Ops boundary).
    commerce: bool,
}

/// Instance mode, flags, sign-in methods (the apps' build chip).
#[utoipa::path(get, path = "/v1/meta", tag = "meta", responses((status = 200, body = Meta)))]
pub(crate) async fn meta(State(state): State<ApiState>) -> Json<Meta> {
    Json(Meta {
        service: "ever-ops",
        version: ever_ops_core::VERSION,
        build: ever_ops_core::BUILD_SHA,
        mode: state.inner.cfg.mode.to_string(),
        brand: state.inner.cfg.brand_name.clone(),
        flags: state
            .inner
            .host
            .flag_states()
            .into_iter()
            .map(|(n, on)| (n.to_owned(), on))
            .collect(),
        auth: AuthMethods {
            magic_link: state.inner.sign_in.magic_link,
            mail_delivers: state.inner.mail.delivers(),
            oidc: state
                .inner
                .sign_in
                .oidc
                .iter()
                .map(|i| i.id.clone())
                .collect(),
            oidc_admin: state
                .inner
                .sign_in
                .admin_oidc
                .iter()
                .map(|i| i.id.clone())
                .collect(),
        },
        commerce: false,
    })
}

/// `?surface=` of `/v1/openapi.json`.
#[derive(Debug, Deserialize, utoipa::IntoParams)]
pub(crate) struct SurfaceQuery {
    /// `public` | `client` | `provider` | `staff` | `auth` | `hooks` (default: every operation).
    surface: Option<String>,
}

/// This instance's OpenAPI 3.1 document (hosted-only routes whose flag is off are absent).
#[utoipa::path(get, path = "/v1/openapi.json", tag = "meta", params(SurfaceQuery),
    responses((status = 200, description = "OpenAPI 3.1", content_type = "application/json", body = Object)))]
pub(crate) async fn openapi_json(
    State(state): State<ApiState>,
    Query(q): Query<SurfaceQuery>,
) -> Json<serde_json::Value> {
    Json(crate::openapi::surface(
        &state.openapi(),
        q.surface.as_deref(),
    ))
}

/// The session routes.
pub(crate) fn routes() -> OpenApiRouter<ApiState> {
    OpenApiRouter::new()
        .routes(routes!(healthz))
        .routes(routes!(healthz_version))
        .routes(routes!(meta))
        .routes(routes!(openapi_json))
        .routes(routes!(request_magic_link))
        .routes(routes!(redeem_magic_link))
        .routes(routes!(sign_out))
        .routes(routes!(oidc_authorize))
        .routes(routes!(oidc_exchange))
        .routes(routes!(me))
}
