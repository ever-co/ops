// SPDX-License-Identifier: Apache-2.0
//! Provider onboarding over HTTP (onboarding §10A; api-spec §5A.1, §5A.3, §5A.6,
//! §6.9; testing-strategy T14): the public application with its e-mail check, the staff desk
//! (applications, decline, payout-account verification, activation), and the provider's own steps
//! (agreement, payout account, operators and their certifications, agent releases from
//! `agent.lock.json`, the checklist). **A second agency goes through all of it without anybody touching
//! the database** — the e2e proof is `crates/integration-tests/tests/api_onboarding.rs` and
//! `tools/e2e/onboard-agency.mjs` against a running stack.
//!
//! No route accepts a price (Now-vs-Ops): the agreement covers operations, the payout account is where
//! Ever Ops pays what Ever Now remits, and an agent release drops the manifest's listing proposal.

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use ever_ops_db::events::{ActorKind, Audit};
use ever_ops_domain_catalog::releases::{
    Certification, NewCertification, NewRelease, OperatorView, ReleaseDef,
};
use ever_ops_domain_providers::onboarding::{
    Acceptance, Application, ApplicationView, Checklist, Invitation, InvitationAccepted,
    InvitationView, LegalRequirement, NewPayoutAccount, OnboardingError, PayoutAccount,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use utoipa::ToSchema;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;

use crate::caller::{ProviderCaller, SignedIn, StaffCaller};
use crate::idempotency::{self, Claim, IdempotencyKey};
use crate::problem::Problem;
use crate::routes::{Body, Page};
use crate::{ApiState, Peer};

impl From<OnboardingError> for Problem {
    fn from(err: OnboardingError) -> Self {
        match err {
            OnboardingError::Invalid(field, code, msg) => Self::invalid(field, code, msg),
            OnboardingError::NotFound => Self::not_found(),
            OnboardingError::TokenInvalid => Self::new(
                StatusCode::GONE,
                "token_invalid",
                "This link is invalid, used or expired",
            ),
            OnboardingError::State(msg) => {
                Self::new(StatusCode::CONFLICT, "invalid_state", "Not in this state").detail(msg)
            }
            OnboardingError::Incomplete(open) => Self::new(
                StatusCode::CONFLICT,
                "onboarding_incomplete",
                "Onboarding is not complete",
            )
            .with("checks", open),
            OnboardingError::Db(e) => Self::internal(&e),
        }
    }
}

fn token_hash(token: &str) -> Vec<u8> {
    Sha256::digest(token.as_bytes()).to_vec()
}

/// What a client sees after posting an application (nothing about whether the e-mail exists).
#[derive(Debug, Serialize, ToSchema)]
pub(crate) struct Received {
    /// Always `true`.
    received: bool,
}

/// Applications per IP (an IPv6 address counts by its /64) per day (rate limits, no captcha).
const APPLICATIONS_PER_IP_PER_DAY: i64 = 5;

/// The address a limit counts by: an IPv4 address, or an IPv6 address's /64 (one host often holds a
/// whole /64).
fn ip_bucket(ip: &str) -> String {
    match ip.parse::<std::net::IpAddr>() {
        Ok(std::net::IpAddr::V6(v6)) => {
            let s = v6.segments();
            format!("{:x}:{:x}:{:x}:{:x}::/64", s[0], s[1], s[2], s[3])
        }
        Ok(v4) => v4.to_string(),
        Err(_) => ip.to_owned(),
    }
}

/// The keyed hash the per-IP limit stores (HMAC under a key derived from `EVER_OPS_TOTP_KEY`; without it —
/// a self-hosted instance without second factors, whose provider portal is closed anyway — a key that
/// lives as long as the process). Never the address itself, and not reversible from the source code.
fn ip_hash(state: &ApiState, ip: &str) -> Vec<u8> {
    use hmac::Mac as _;
    static PROCESS_KEY: std::sync::OnceLock<[u8; 32]> = std::sync::OnceLock::new();
    let key = state.inner.cfg.totp_key.as_ref().map_or_else(
        || {
            *PROCESS_KEY.get_or_init(|| {
                use rand::RngCore as _;
                let mut k = [0_u8; 32];
                rand::rng().fill_bytes(&mut k);
                k
            })
        },
        |k| k.derive("ever-ops:provider-application:ip"),
    );
    let mut mac = <hmac::Hmac<Sha256> as hmac::Mac>::new_from_slice(&key)
        .unwrap_or_else(|_| unreachable!("HMAC takes any key length"));
    mac.update(ip_bucket(ip).as_bytes());
    mac.finalize().into_bytes().to_vec()
}

/// Applies to operate on Ever Ops as a provider (from day one). Honeypot, the in-process limiter, 5
/// applications per IP (/64) per day counted in the database under a per-address lock, one unconfirmed
/// application per work e-mail, and a verification link to it: only a confirmed application reaches Ever Ops
/// staff. The answer is always `202` for a well-formed request (nothing about the address leaks).
#[utoipa::path(post, path = "/v1/public/provider-applications", tag = "public", request_body = Application,
    responses((status = 202, body = Received), (status = 422, body = Problem), (status = 429, body = Problem),
              (status = 503, body = Problem)))]
#[allow(
    clippy::too_many_lines,
    reason = "the public form's guards in order: limiter, honeypot, rules, per-address lock, mail"
)]
pub(crate) async fn apply(
    State(state): State<ApiState>,
    Peer(peer): Peer,
    headers: HeaderMap,
    Body(app): Body<Application>,
) -> Result<(StatusCode, Json<Received>), Problem> {
    let accepted = || Ok((StatusCode::ACCEPTED, Json(Received { received: true })));
    let ip = state.client_ip(&headers, peer);
    // the in-process limiter first: a flood never reaches the database (the system pool is small)
    if !state.inner.ip_limiter.allow(&ip_bucket(&ip)) {
        state
            .inner
            .metrics
            .form("provider_application", "rate_limited");
        return Err(Problem::new(
            StatusCode::TOO_MANY_REQUESTS,
            "rate_limited",
            "Too many requests",
        ));
    }
    if app.is_bot() {
        tracing::info!("honeypot filled: provider application dropped");
        state.inner.metrics.form("provider_application", "honeypot");
        return accepted();
    }
    app.check()?;
    let email = ever_ops_auth::normalise_email(&app.work_email).map_err(|_| {
        Problem::invalid(
            "work_email",
            "email_invalid",
            "work_email is not an e-mail address",
        )
    })?;
    let ip_hash = ip_hash(&state, &ip);
    let token = ever_ops_auth::tokens::Token::new("cma_");
    {
        let mut sys = state.inner.sys.begin().await?;
        // one request per address at a time: the count and the insert cannot interleave
        sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended(encode($1, 'hex'), 0))")
            .bind(&ip_hash)
            .execute(&mut *sys)
            .await?;
        let recent: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM provider_applications WHERE request_ip_hash = $1 AND created_at > now() - interval '1 day'",
        )
        .bind(&ip_hash)
        .fetch_one(&mut *sys)
        .await?;
        if recent >= APPLICATIONS_PER_IP_PER_DAY {
            state
                .inner
                .metrics
                .form("provider_application", "rate_limited");
            return Err(Problem::new(
                StatusCode::TOO_MANY_REQUESTS,
                "rate_limited",
                "Too many applications from here today",
            ));
        }
        // an address with an unconfirmed, live application gets no second mail (no mail bombing)
        let pending: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM provider_applications WHERE work_email = $1::citext AND status = 'new' \
               AND email_verified_at IS NULL AND verify_expires_at > now())",
        )
        .bind(&email)
        .fetch_one(&mut *sys)
        .await?;
        if pending {
            state
                .inner
                .metrics
                .form("provider_application", "unverified");
            return accepted();
        }
        let id = ever_ops_domain_providers::onboarding::submit(
            &mut sys,
            &app,
            &email,
            &token.sha256,
            &ip_hash,
        )
        .await?;
        ever_ops_db::events::emit(
            &mut sys,
            "platform:provider_applications",
            "provider.applied",
            &json!({ "application": id }),
        )
        .await?;
        sys.commit().await?;
    }
    // the mail goes after the commit: no database connection waits on the mail provider
    let link = format!(
        "{}/provider/apply/verify?token={}",
        state.inner.cfg.public_url, token.raw
    );
    let brand = &state.inner.cfg.brand_name;
    let mail = ever_ops_notifier_api::Mail {
        to: email,
        subject: format!("Confirm your provider application to {brand}"),
        text: format!(
            "Hello,\n\nconfirm your agency's application to operate on {brand}:\n\n{link}\n\n\
             The link works once and expires in 48 hours. Ever Ops staff review confirmed applications within two \
             business days. If you did not apply, ignore this e-mail.\n"
        ),
        html: None,
    };
    if let Err(err) = state.inner.mail.send(&mail).await {
        tracing::error!(error = %err, "provider application mail not sent");
        return Err(Problem::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "mail_unavailable",
            "The confirmation e-mail could not be sent",
        ));
    }
    state.inner.metrics.form("provider_application", "accepted");
    accepted()
}

/// `POST /v1/public/provider-applications/verify`.
#[derive(Debug, Deserialize, Serialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct VerifyApplication {
    /// The token from the confirmation link.
    token: String,
}

/// Confirmed.
#[derive(Debug, Serialize, ToSchema)]
pub(crate) struct Verified {
    /// Always `true`.
    verified: bool,
}

/// Confirms an application's work e-mail (once; the link expires after 48 hours): the application
/// reaches Ever Ops staff.
#[utoipa::path(post, path = "/v1/public/provider-applications/verify", tag = "public", request_body = VerifyApplication,
    responses((status = 200, body = Verified), (status = 410, body = Problem), (status = 422, body = Problem)))]
pub(crate) async fn verify_application(
    State(state): State<ApiState>,
    Body(body): Body<VerifyApplication>,
) -> Result<Json<Verified>, Problem> {
    let mut sys = state.inner.sys.begin().await?;
    let id =
        ever_ops_domain_providers::onboarding::verify(&mut sys, &token_hash(&body.token)).await?;
    ever_ops_db::events::emit(
        &mut sys,
        "platform:provider_applications",
        "provider.application_confirmed",
        &json!({ "application": id }),
    )
    .await?;
    sys.commit().await?;
    Ok(Json(Verified { verified: true }))
}

// ── staff ───────────────────────────────────────────────────────────────────────────────────────

/// `?status=&include_unverified=`.
#[derive(Debug, Deserialize, utoipa::IntoParams)]
pub(crate) struct ApplicationFilter {
    /// `new` | `invited` | `declined` | `withdrawn`.
    status: Option<String>,
    /// Also applications whose e-mail is not confirmed yet.
    include_unverified: Option<bool>,
}

struct StaffAudit<'a> {
    provider: Option<Uuid>,
    scope: &'static str,
    action: &'a str,
    target_kind: &'a str,
    target: String,
    after: Option<Value>,
}

async fn staff_audit(
    sys: &mut sqlx::PgConnection,
    caller: &StaffCaller,
    a: StaffAudit<'_>,
) -> Result<(), Problem> {
    ever_ops_db::events::audit(
        sys,
        &Audit {
            org_id: None,
            provider_id: a.provider,
            actor_kind: ActorKind::Staff,
            actor_id: caller.principal_id(),
            scope: Some(a.scope),
            action: a.action,
            target_kind: a.target_kind,
            target_id: a.target,
            before: None,
            after: a.after,
            request_id: caller.request_id.as_deref(),
        },
    )
    .await?;
    Ok(())
}

/// The application desk (`platform.providers.read`): confirmed applications by default.
#[utoipa::path(get, path = "/v1/staff/provider-applications", tag = "staff", security(("staff_session" = [])),
    params(ApplicationFilter),
    responses((status = 200, body = Page<ApplicationView>), (status = 403, body = Problem)))]
pub(crate) async fn list_applications(
    State(state): State<ApiState>,
    caller: StaffCaller,
    Query(f): Query<ApplicationFilter>,
) -> Result<Json<Page<ApplicationView>>, Problem> {
    caller.require("platform.providers.read")?;
    let mut sys = state.inner.sys.acquire().await?;
    let list = ever_ops_domain_providers::onboarding::staff_applications(
        &mut sys,
        f.status.as_deref(),
        f.include_unverified.unwrap_or(false),
    )
    .await?;
    let audit = StaffAudit {
        provider: None,
        scope: "platform.providers.read",
        action: "staff.applications.listed",
        target_kind: "provider_application",
        target: "*".to_owned(),
        after: None,
    };
    staff_audit(&mut sys, &caller, audit).await?;
    Ok(Json(Page::all(list)))
}

/// One application (`platform.providers.read`).
#[utoipa::path(get, path = "/v1/staff/provider-applications/{id}", tag = "staff", security(("staff_session" = [])),
    params(("id" = Uuid, Path)),
    responses((status = 200, body = ApplicationView), (status = 403, body = Problem), (status = 404, body = Problem)))]
pub(crate) async fn get_application(
    State(state): State<ApiState>,
    caller: StaffCaller,
    Path(id): Path<Uuid>,
) -> Result<Json<ApplicationView>, Problem> {
    caller.require("platform.providers.read")?;
    let mut sys = state.inner.sys.acquire().await?;
    let app = ever_ops_domain_providers::onboarding::staff_application(&mut sys, id).await?;
    let audit = StaffAudit {
        provider: None,
        scope: "platform.providers.read",
        action: "staff.application.read",
        target_kind: "provider_application",
        target: id.to_string(),
        after: None,
    };
    staff_audit(&mut sys, &caller, audit).await?;
    Ok(Json(app))
}

/// `POST …/decline`.
#[derive(Debug, Deserialize, Serialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct Decline {
    /// The reason the applicant reads.
    reason: String,
}

/// Declines a new application (`platform.providers.write`); the applicant is told why.
#[utoipa::path(post, path = "/v1/staff/provider-applications/{id}/decline", tag = "staff", security(("staff_session" = [])),
    params(("id" = Uuid, Path)), request_body = Decline,
    responses((status = 200, body = ApplicationView), (status = 403, body = Problem), (status = 404, body = Problem),
              (status = 409, body = Problem), (status = 422, body = Problem)))]
pub(crate) async fn decline_application(
    State(state): State<ApiState>,
    caller: StaffCaller,
    Path(id): Path<Uuid>,
    Body(body): Body<Decline>,
) -> Result<Json<ApplicationView>, Problem> {
    caller.require("platform.providers.write")?;
    let mut sys = state.inner.sys.begin().await?;
    let app = ever_ops_domain_providers::onboarding::staff_decline(
        &mut sys,
        id,
        caller.ctx.principal.user_id,
        &body.reason,
    )
    .await?;
    let audit = StaffAudit {
        provider: None,
        scope: "platform.providers.write",
        action: "provider.application_declined",
        target_kind: "provider_application",
        target: id.to_string(),
        after: Some(json!({ "reason": body.reason })),
    };
    staff_audit(&mut sys, &caller, audit).await?;
    sys.commit().await?;
    // the reason is mailed only to a confirmed address (an unconfirmed one may not be the applicant's)
    if let Some(email) = app.work_email.as_ref().filter(|_| app.email_verified) {
        let mail = ever_ops_notifier_api::Mail {
            to: email.clone(),
            subject: format!(
                "Your provider application to {}",
                state.inner.cfg.brand_name
            ),
            text: format!(
                "Hello,\n\nwe cannot onboard {} at this time:\n\n{}\n",
                app.agency_name,
                body.reason.trim()
            ),
            html: None,
        };
        if let Err(err) = state.inner.mail.send(&mail).await {
            tracing::warn!(error = %err, "decline mail not sent");
        }
    }
    Ok(Json(app))
}

async fn provider_id_of(state: &ApiState, slug: &str) -> Result<Uuid, Problem> {
    let mut sys = state.inner.sys.acquire().await?;
    let found = ever_ops_domain_providers::profile::resolve_slug(&mut sys, slug).await?;
    found.map(|(id, _, _)| id).ok_or_else(Problem::not_found)
}

/// A provider's onboarding checklist (`platform.providers.read`).
#[utoipa::path(get, path = "/v1/staff/providers/{slug}/onboarding", tag = "staff", security(("staff_session" = [])),
    params(("slug" = String, Path)),
    responses((status = 200, body = Checklist), (status = 403, body = Problem), (status = 404, body = Problem)))]
pub(crate) async fn staff_checklist(
    State(state): State<ApiState>,
    caller: StaffCaller,
    Path(slug): Path<String>,
) -> Result<Json<Checklist>, Problem> {
    caller.require("platform.providers.read")?;
    let provider = provider_id_of(&state, &slug).await?;
    let mut sys = state.inner.sys.acquire().await?;
    let list = ever_ops_domain_providers::onboarding::checklist(&mut sys, provider).await?;
    let audit = StaffAudit {
        provider: Some(provider),
        scope: "platform.providers.read",
        action: "staff.onboarding.read",
        target_kind: "provider",
        target: provider.to_string(),
        after: None,
    };
    staff_audit(&mut sys, &caller, audit).await?;
    Ok(Json(list))
}

/// Verifies a provider's payout account (`platform.providers.write`): a staff check of the stub
/// record (Stripe Connect's own verification is not built yet).
#[utoipa::path(post, path = "/v1/staff/providers/{slug}/payout-accounts/{id}/verify", tag = "staff",
    security(("staff_session" = [])), params(("slug" = String, Path), ("id" = Uuid, Path)),
    responses((status = 200, body = PayoutAccount), (status = 403, body = Problem), (status = 404, body = Problem)))]
pub(crate) async fn verify_payout_account(
    State(state): State<ApiState>,
    caller: StaffCaller,
    Path((slug, id)): Path<(String, Uuid)>,
) -> Result<Json<PayoutAccount>, Problem> {
    caller.require("platform.providers.write")?;
    let provider = provider_id_of(&state, &slug).await?;
    let mut sys = state.inner.sys.begin().await?;
    let account =
        ever_ops_domain_providers::onboarding::staff_verify_payout_account(&mut sys, provider, id)
            .await?;
    let audit = StaffAudit {
        provider: Some(provider),
        scope: "platform.providers.write",
        action: "payout_account.verified",
        target_kind: "payout_account",
        target: id.to_string(),
        after: None,
    };
    staff_audit(&mut sys, &caller, audit).await?;
    ever_ops_db::events::emit(
        &mut sys,
        &format!("provider:{provider}"),
        "payout_account.verified",
        &json!({ "id": id }),
    )
    .await?;
    sys.commit().await?;
    Ok(Json(account))
}

/// Activates a provider (`platform.providers.write`) once every required onboarding step is done:
/// agreement accepted, payout account verified (or an internal provider), a certified operator, an
/// approved catalogue entry (api-spec §6.9). `409 onboarding_incomplete {checks}` otherwise.
#[utoipa::path(post, path = "/v1/staff/providers/{slug}/activate", tag = "staff", security(("staff_session" = [])),
    params(("slug" = String, Path)),
    responses((status = 200, body = Checklist), (status = 403, body = Problem), (status = 404, body = Problem),
              (status = 409, body = Problem)))]
pub(crate) async fn activate(
    State(state): State<ApiState>,
    caller: StaffCaller,
    Path(slug): Path<String>,
) -> Result<Json<Checklist>, Problem> {
    caller.require("platform.providers.write")?;
    let provider = provider_id_of(&state, &slug).await?;
    let mut sys = state.inner.sys.begin().await?;
    let list = ever_ops_domain_providers::onboarding::staff_activate(&mut sys, provider).await?;
    // an active provider's listed accounts resume
    ever_ops_domain_catalog::evernow::enqueue_provider(&mut sys, provider).await?;
    let audit = StaffAudit {
        provider: Some(provider),
        scope: "platform.providers.write",
        action: "provider.activated",
        target_kind: "provider",
        target: provider.to_string(),
        after: Some(json!({ "status": "active" })),
    };
    staff_audit(&mut sys, &caller, audit).await?;
    ever_ops_db::events::emit(
        &mut sys,
        &format!("provider:{provider}"),
        "provider.activated",
        &json!({ "slug": slug }),
    )
    .await?;
    sys.commit().await?;
    Ok(Json(list))
}

// ── the provider's own steps ────────────────────────────────────────────────────────────────────

async fn provider_record(
    tx: &mut sqlx::PgConnection,
    caller: &ProviderCaller,
    scope: &'static str,
    action: &str,
    target_kind: &str,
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
            scope: Some(scope),
            action,
            target_kind,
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

/// The provider's onboarding checklist (any member): what is done, what Ever Ops staff wait for.
#[utoipa::path(get, path = "/v1/provider/{provider}/onboarding", tag = "provider",
    security(("session" = []), ("provider_key" = [])), params(("provider" = String, Path)),
    responses((status = 200, body = Checklist), (status = 403, body = Problem)))]
pub(crate) async fn checklist(
    State(state): State<ApiState>,
    caller: ProviderCaller,
) -> Result<Json<Checklist>, Problem> {
    let mut tx = ever_ops_db::tenant_tx(&state.inner.app, &caller.scope).await?;
    let list =
        ever_ops_domain_providers::onboarding::checklist(&mut tx, caller.provider_id).await?;
    tx.commit().await?;
    Ok(Json(list))
}

/// The documents the provider accepts (Ever Ops's operations terms; selling terms are Ever Now's). Owners
/// only — the people who accept them; other members see the
/// agreement step on the onboarding checklist.
#[utoipa::path(get, path = "/v1/provider/{provider}/legal/requirements", tag = "provider",
    security(("session" = [])), params(("provider" = String, Path)),
    responses((status = 200, body = Page<LegalRequirement>), (status = 403, body = Problem)))]
pub(crate) async fn legal_requirements(
    State(state): State<ApiState>,
    caller: ProviderCaller,
) -> Result<Json<Page<LegalRequirement>>, Problem> {
    caller.require_owner()?;
    let mut tx = ever_ops_db::tenant_tx(&state.inner.app, &caller.scope).await?;
    let list =
        ever_ops_domain_providers::onboarding::requirements(&mut tx, caller.provider_id).await?;
    tx.commit().await?;
    Ok(Json(Page::all(list)))
}

/// Accepts the current provider agreement (a `provider_owner` in person, never a key; append-only).
#[utoipa::path(post, path = "/v1/provider/{provider}/legal/acceptances", tag = "provider",
    security(("session" = [])), params(("provider" = String, Path)), request_body = Acceptance,
    responses((status = 201, body = LegalRequirement), (status = 403, body = Problem), (status = 409, body = Problem),
              (status = 422, body = Problem)))]
pub(crate) async fn accept_legal(
    State(state): State<ApiState>,
    caller: ProviderCaller,
    Body(body): Body<Acceptance>,
) -> Result<(StatusCode, Json<LegalRequirement>), Problem> {
    caller.require_writable()?;
    let user = caller.require_owner()?.user_id;
    let mut tx = ever_ops_db::tenant_tx(&state.inner.app, &caller.scope).await?;
    let accepted =
        ever_ops_domain_providers::onboarding::accept(&mut tx, caller.provider_id, user, &body)
            .await?;
    provider_record(
        &mut tx,
        &caller,
        "provider.settings.write",
        "provider.agreement_accepted",
        "legal_version",
        format!("{}@{}", body.kind, body.version),
        json!({ "kind": body.kind, "version": body.version }),
    )
    .await?;
    tx.commit().await?;
    Ok((StatusCode::CREATED, Json(accepted)))
}

/// The provider's payout accounts (status only — bank details never come back).
#[utoipa::path(get, path = "/v1/provider/{provider}/payout-accounts", tag = "provider",
    security(("session" = []), ("provider_key" = [])), params(("provider" = String, Path)),
    responses((status = 200, body = Page<PayoutAccount>), (status = 403, body = Problem)))]
pub(crate) async fn list_payout_accounts(
    State(state): State<ApiState>,
    caller: ProviderCaller,
) -> Result<Json<Page<PayoutAccount>>, Problem> {
    caller.require("provider.payouts.read")?;
    let mut tx = ever_ops_db::tenant_tx(&state.inner.app, &caller.scope).await?;
    let list =
        ever_ops_domain_providers::onboarding::payout_accounts(&mut tx, caller.provider_id).await?;
    tx.commit().await?;
    Ok(Json(Page::all(list)))
}

/// Adds the account Ever Ops pays the provider on (what Ever Now remits for its sales, minus Ever One
/// usage at cost): a **stub** record (`rail = bank`, no bank details; Ever Ops staff verify it) —
/// Stripe Connect onboarding is not built yet. Owner or billing, in person.
#[utoipa::path(post, path = "/v1/provider/{provider}/payout-accounts", tag = "provider",
    security(("session" = [])), params(("provider" = String, Path)), request_body = NewPayoutAccount,
    responses((status = 201, body = PayoutAccount), (status = 403, body = Problem), (status = 422, body = Problem)))]
pub(crate) async fn add_payout_account(
    State(state): State<ApiState>,
    caller: ProviderCaller,
    Body(body): Body<NewPayoutAccount>,
) -> Result<(StatusCode, Json<PayoutAccount>), Problem> {
    caller.require("provider.payouts.manage")?;
    caller.require_writable()?;
    caller.person()?;
    let mut tx = ever_ops_db::tenant_tx(&state.inner.app, &caller.scope).await?;
    let account = ever_ops_domain_providers::onboarding::add_payout_account(
        &mut tx,
        caller.provider_id,
        &body,
    )
    .await?;
    provider_record(
        &mut tx,
        &caller,
        "provider.payouts.manage",
        "payout_account.added",
        "payout_account",
        account.id.to_string(),
        json!({ "rail": account.rail, "stub": account.stub }),
    )
    .await?;
    tx.commit().await?;
    Ok((StatusCode::CREATED, Json(account)))
}

/// Invites a member by e-mail (`provider.members.manage`, in person): a one-time link (7 days) is mailed;
/// **nothing changes for that account until the invitee accepts it in their own session**
/// (`POST /v1/provider/invitations/accept`). Naming a catalogue `person` makes the account that person on
/// acceptance (an operator drives agents as them). A role is granted only by someone who holds its
/// scopes (an owner may grant any invitable role); nobody invites themselves; owners are not invited.
#[utoipa::path(post, path = "/v1/provider/{provider}/invitations", tag = "provider",
    security(("session" = [])), params(("provider" = String, Path)), request_body = Invitation,
    responses((status = 201, body = InvitationView), (status = 403, body = Problem), (status = 409, body = Problem),
              (status = 422, body = Problem)))]
pub(crate) async fn invite(
    State(state): State<ApiState>,
    caller: ProviderCaller,
    Body(body): Body<Invitation>,
) -> Result<(StatusCode, Json<InvitationView>), Problem> {
    caller.require("provider.members.manage")?;
    caller.require_writable()?;
    let me = caller.person()?;
    let email = ever_ops_auth::normalise_email(&body.email).map_err(|_| {
        Problem::invalid("email", "email_invalid", "email is not an e-mail address")
    })?;
    if email.eq_ignore_ascii_case(&me.email) {
        return Err(Problem::invalid(
            "email",
            "enum_invalid",
            "you cannot invite yourself",
        ));
    }
    // an admin grants only what it holds itself (billing's payouts, an operator's attach stay the owner's to give)
    let owner = me
        .provider_roles_in(caller.provider_id)
        .contains(&"provider_owner");
    if !owner {
        let roles: Vec<&str> = body.roles.iter().map(String::as_str).collect();
        let granted = crate::caller::scopes_of_roles(&roles);
        if let Some(scope) = granted.iter().find(|s| !caller.scopes.contains(*s)) {
            return Err(Problem::new(
                StatusCode::FORBIDDEN,
                "role_not_grantable",
                "Only a provider owner grants a role with scopes you do not hold",
            )
            .detail(format!("the roles carry `{scope}`")));
        }
    }
    let token = ever_ops_auth::tokens::Token::new("cmi_");
    let mut tx = ever_ops_db::tenant_tx(&state.inner.app, &caller.scope).await?;
    let view = ever_ops_domain_providers::onboarding::invite(
        &mut tx,
        caller.provider_id,
        me.user_id,
        &email,
        &token.sha256,
        &body,
    )
    .await?;
    provider_record(
        &mut tx,
        &caller,
        "provider.members.manage",
        "member.invited",
        "provider_invitation",
        view.id.to_string(),
        json!({ "roles": view.roles, "person": view.person }),
    )
    .await?;
    tx.commit().await?;
    let cfg = &state.inner.cfg;
    let mail = ever_ops_notifier_api::Mail {
        to: email,
        subject: format!("You are invited to a provider on {}", cfg.brand_name),
        text: format!(
            "Hello,\n\nyou are invited as {roles} of a provider on {brand}. Sign in with this e-mail address and \
             accept the invitation (a one-time link, valid {days} days):\n\n{url}/provider/invitations/accept?token={token}\n\n\
             If you did not expect it, ignore this e-mail.\n",
            roles = view.roles.join(", "),
            brand = cfg.brand_name,
            days = ever_ops_domain_providers::onboarding::INVITATION_DAYS,
            url = cfg.public_url,
            token = token.raw,
        ),
        html: None,
    };
    if let Err(err) = state.inner.mail.send(&mail).await {
        tracing::warn!(error = %err, "invitation mail not sent");
    }
    Ok((StatusCode::CREATED, Json(view)))
}

/// `POST /v1/provider/invitations/accept`.
#[derive(Debug, Deserialize, Serialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct AcceptInvitation {
    /// The token from the invitation link.
    token: String,
}

/// Accepts a provider invitation in the invitee's own `web` session (signed in with the invited address):
/// the memberships are created and, when the invitation names a catalogue person, the account becomes that
/// person. Once; `410 token_invalid` for an unknown, used or expired link or another account.
#[utoipa::path(post, path = "/v1/provider/invitations/accept", tag = "provider", security(("session" = [])),
    request_body = AcceptInvitation,
    responses((status = 200, body = InvitationAccepted), (status = 401, body = Problem), (status = 403, body = Problem),
              (status = 409, body = Problem), (status = 410, body = Problem)))]
pub(crate) async fn accept_invitation(
    State(state): State<ApiState>,
    me: SignedIn,
    Body(body): Body<AcceptInvitation>,
) -> Result<Json<InvitationAccepted>, Problem> {
    if me.ctx.origin != ever_ops_auth::Origin::Web {
        return Err(Problem::forbidden("staff sessions do not join providers"));
    }
    let hash = Sha256::digest(body.token.as_bytes()).to_vec();
    let user = me.ctx.principal.user_id;
    let mut sys = state.inner.sys.begin().await?;
    let accepted = ever_ops_domain_providers::onboarding::accept_invitation(
        &mut sys,
        &hash,
        user,
        &me.ctx.principal.email,
    )
    .await?;
    ever_ops_db::events::audit(
        &mut sys,
        &Audit {
            org_id: None,
            provider_id: None,
            actor_kind: ActorKind::User,
            actor_id: format!("user:{user}"),
            scope: None,
            action: "member.joined",
            target_kind: "provider",
            target_id: accepted.provider.clone(),
            before: None,
            after: Some(json!({ "roles": accepted.roles, "person": accepted.person })),
            request_id: me.request_id.as_deref(),
        },
    )
    .await?;
    sys.commit().await?;
    Ok(Json(accepted))
}

/// Certifies an operator (a person of this provider) for one of its operated agents
/// (`provider.operators.manage`; per agent, not per team).
#[utoipa::path(post, path = "/v1/provider/{provider}/operators/{person}/certifications", tag = "provider",
    security(("session" = []), ("provider_key" = [])), params(("provider" = String, Path), ("person" = String, Path)),
    request_body = NewCertification,
    responses((status = 201, body = Certification), (status = 403, body = Problem), (status = 404, body = Problem),
              (status = 409, body = Problem), (status = 422, body = Problem)))]
pub(crate) async fn certify(
    State(state): State<ApiState>,
    caller: ProviderCaller,
    Path((_p, person)): Path<(String, String)>,
    Body(body): Body<NewCertification>,
) -> Result<(StatusCode, Json<Certification>), Problem> {
    caller.require("provider.operators.manage")?;
    caller.require_writable()?;
    let mut tx = ever_ops_db::tenant_tx(&state.inner.app, &caller.scope).await?;
    let c = ever_ops_domain_catalog::releases::certify(
        &mut tx,
        caller.provider_id,
        caller.acting_user(),
        &person,
        &body,
    )
    .await?;
    ever_ops_domain_catalog::evernow::enqueue_for_slug(
        &mut tx,
        caller.provider_id,
        "agent",
        &c.agent,
    )
    .await?;
    provider_record(
        &mut tx,
        &caller,
        "provider.operators.manage",
        "operator.certified",
        "person",
        person.clone(),
        json!({ "person": c.person, "agent": c.agent }),
    )
    .await?;
    tx.commit().await?;
    Ok((StatusCode::CREATED, Json(c)))
}

/// Revokes a certification (kept with `revoked_at`); refused while the person drives that agent.
#[utoipa::path(delete, path = "/v1/provider/{provider}/operators/{person}/certifications/{agent}", tag = "provider",
    security(("session" = []), ("provider_key" = [])),
    params(("provider" = String, Path), ("person" = String, Path), ("agent" = String, Path)),
    responses((status = 200, body = Certification), (status = 403, body = Problem), (status = 404, body = Problem),
              (status = 409, body = Problem)))]
pub(crate) async fn decertify(
    State(state): State<ApiState>,
    caller: ProviderCaller,
    Path((_p, person, agent)): Path<(String, String, String)>,
) -> Result<Json<Certification>, Problem> {
    caller.require("provider.operators.manage")?;
    caller.require_writable()?;
    let mut tx = ever_ops_db::tenant_tx(&state.inner.app, &caller.scope).await?;
    let c = ever_ops_domain_catalog::releases::revoke(&mut tx, caller.provider_id, &person, &agent)
        .await?;
    ever_ops_domain_catalog::evernow::enqueue_for_slug(
        &mut tx,
        caller.provider_id,
        "agent",
        &c.agent,
    )
    .await?;
    provider_record(
        &mut tx,
        &caller,
        "provider.operators.manage",
        "operator.decertified",
        "person",
        person.clone(),
        json!({ "person": c.person, "agent": c.agent }),
    )
    .await?;
    tx.commit().await?;
    Ok(Json(c))
}

/// Registers an agent release from its `agent.lock.json` (`provider.releases.manage`; the agent repo's
/// CI may use a provider key). 🔁 The lock's manifest is validated against `agent.v1.json`; its
/// `managed` must match the catalogue (`422 managed_mismatch`); a version is registered once
/// (immutable, `409`); the manifest's listing proposal (`pricing.rate_cents`) is **not stored** —
/// prices are Ever Now's.
#[utoipa::path(post, path = "/v1/provider/{provider}/releases", tag = "provider",
    security(("session" = []), ("provider_key" = [])),
    params(("provider" = String, Path), ("Idempotency-Key" = String, Header)), request_body = NewRelease,
    responses((status = 201, body = ReleaseDef), (status = 403, body = Problem), (status = 404, body = Problem),
              (status = 409, body = Problem), (status = 422, body = Problem)))]
pub(crate) async fn register_release(
    State(state): State<ApiState>,
    caller: ProviderCaller,
    key: IdempotencyKey,
    Body(body): Body<NewRelease>,
) -> Result<Response, Problem> {
    caller.require("provider.releases.manage")?;
    caller.require_writable()?;
    let principal = caller.principal_id();
    let slug: String = {
        let mut sys = state.inner.sys.acquire().await?;
        sqlx::query_scalar("/* tenancy: the caller's own provider */ SELECT slug::text FROM providers WHERE id = $1")
            .bind(caller.provider_id)
            .fetch_one(&mut *sys)
            .await?
    };
    let mut tx = ever_ops_db::tenant_tx(&state.inner.app, &caller.scope).await?;
    let op = format!("POST /v1/provider/{}/releases", caller.provider_id);
    if let Claim::Replay(res) = idempotency::claim(&mut tx, &principal, &key, &op, &body).await? {
        return Ok(res);
    }
    let release =
        ever_ops_domain_catalog::releases::register(&mut tx, caller.provider_id, &slug, &body)
            .await?;
    // a new current release changes what the agent's Ever Now account shows (and whether it may stay live)
    ever_ops_domain_catalog::evernow::enqueue_for_slug(
        &mut tx,
        caller.provider_id,
        "agent",
        &release.agent,
    )
    .await?;
    provider_record(
        &mut tx,
        &caller,
        "provider.releases.manage",
        "catalog.release.published",
        "agent_release",
        release.id.to_string(),
        json!({ "agent": release.agent, "version": release.version, "channel": release.channel }),
    )
    .await?;
    idempotency::store(&mut tx, &principal, &key, StatusCode::CREATED, &release).await?;
    tx.commit().await?;
    Ok((StatusCode::CREATED, Json(release)).into_response())
}

/// An agent's releases, newest first.
#[utoipa::path(get, path = "/v1/provider/{provider}/catalog/agents/{slug}/releases", tag = "provider",
    security(("session" = []), ("provider_key" = [])), params(("provider" = String, Path), ("slug" = String, Path)),
    responses((status = 200, body = Page<ReleaseDef>), (status = 403, body = Problem), (status = 404, body = Problem)))]
pub(crate) async fn list_releases(
    State(state): State<ApiState>,
    caller: ProviderCaller,
    Path((_p, slug)): Path<(String, String)>,
) -> Result<Json<Page<ReleaseDef>>, Problem> {
    let mut tx = ever_ops_db::tenant_tx(&state.inner.app, &caller.scope).await?;
    let list = ever_ops_domain_catalog::releases::list(&mut tx, caller.provider_id, &slug).await?;
    tx.commit().await?;
    Ok(Json(Page::all(list)))
}

/// Every release of the provider's agents, newest first (the portal's `/releases`, admin-spec §4A.3).
#[utoipa::path(get, path = "/v1/provider/{provider}/releases", tag = "provider",
    security(("session" = []), ("provider_key" = [])), params(("provider" = String, Path)),
    responses((status = 200, body = Page<ReleaseDef>), (status = 403, body = Problem)))]
pub(crate) async fn list_all_releases(
    State(state): State<ApiState>,
    caller: ProviderCaller,
) -> Result<Json<Page<ReleaseDef>>, Problem> {
    let mut tx = ever_ops_db::tenant_tx(&state.inner.app, &caller.scope).await?;
    let list = ever_ops_domain_catalog::releases::list_all(&mut tx, caller.provider_id).await?;
    tx.commit().await?;
    Ok(Json(Page::all(list)))
}

/// The provider's operators with their live certifications (any member; api-spec §5A.3
/// `GET /operators`; load figures arrive with the operator console).
#[utoipa::path(get, path = "/v1/provider/{provider}/operators", tag = "provider",
    security(("session" = []), ("provider_key" = [])), params(("provider" = String, Path)),
    responses((status = 200, body = Page<OperatorView>), (status = 403, body = Problem)))]
pub(crate) async fn list_operators(
    State(state): State<ApiState>,
    caller: ProviderCaller,
) -> Result<Json<Page<OperatorView>>, Problem> {
    let mut tx = ever_ops_db::tenant_tx(&state.inner.app, &caller.scope).await?;
    let list = ever_ops_domain_catalog::releases::operators(&mut tx, caller.provider_id).await?;
    tx.commit().await?;
    Ok(Json(Page::all(list)))
}

/// The onboarding operations.
pub(crate) fn routes() -> OpenApiRouter<ApiState> {
    OpenApiRouter::new()
        .routes(routes!(apply))
        .routes(routes!(verify_application))
        .routes(routes!(list_applications))
        .routes(routes!(get_application))
        .routes(routes!(decline_application))
        .routes(routes!(staff_checklist))
        .routes(routes!(verify_payout_account))
        .routes(routes!(activate))
        .routes(routes!(checklist))
        .routes(routes!(legal_requirements))
        .routes(routes!(accept_legal))
        .routes(routes!(list_payout_accounts, add_payout_account))
        .routes(routes!(invite))
        .routes(routes!(accept_invitation))
        .routes(routes!(certify))
        .routes(routes!(decertify))
        .routes(routes!(register_release, list_all_releases))
        .routes(routes!(list_operators))
        .routes(routes!(list_releases))
}
