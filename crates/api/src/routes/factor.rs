// SPDX-License-Identifier: Apache-2.0
//! The second factor (api-spec §3): `/v1/provider/2fa/*` for provider members and
//! `/v1/staff/2fa/*` for Ever Ops staff — enrol → confirm (recovery codes, once) → present (stamps
//! this session) or present a recovery code. Every attempt reserves one of five slots per person
//! per 15 minutes before its code is checked (a success gives the slot back), so five wrong codes —
//! sent one by one or all at once — lock the person for the rest of the window (`423 locked`;
//! in-process counter, the self-host fallback of §1.8). Each operation and its audit row are one
//! transaction.

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use ever_ops_auth::SessionContext;
use ever_ops_db::events::{ActorKind, Audit};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use crate::ApiState;
use crate::caller::{SignedIn, StaffSession};
use crate::problem::Problem;
use crate::routes::Body;

/// `enrol` answer (shown once).
#[derive(Debug, Serialize, ToSchema)]
pub(crate) struct Enrolment {
    /// `otpauth://totp/…` for an authenticator app.
    otpauth_uri: String,
    /// The base32 secret, for manual entry.
    secret: String,
}

/// A TOTP code.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct CodeBody {
    /// Six digits.
    code: String,
}

/// A recovery code.
#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct RecoveryBody {
    /// One of the ten codes handed out at confirmation.
    recovery_code: String,
}

/// `confirm` answer (shown once).
#[derive(Debug, Serialize, ToSchema)]
pub(crate) struct RecoveryCodes {
    /// Ten one-time recovery codes.
    recovery_codes: Vec<String>,
}

/// `present` / `recovery` answer.
#[derive(Debug, Serialize, ToSchema)]
pub(crate) struct Presented {
    /// When the factor was stamped on this session.
    #[schema(format = DateTime)]
    presented_at: String,
}

fn totp_key(state: &ApiState) -> Result<&ever_ops_auth::totp::TotpKey, Problem> {
    state.inner.cfg.totp_key.as_ref().ok_or_else(|| {
        Problem::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "upstream_unavailable",
            "Second factors are not configured (EVER_OPS_TOTP_KEY)",
        )
    })
}

fn lock_key(ctx: &SessionContext) -> String {
    format!("totp:{}", ctx.principal.user_id)
}

fn locked() -> Problem {
    Problem::new(
        StatusCode::LOCKED,
        "locked",
        "Too many wrong codes; try again in 15 minutes",
    )
}

/// What a factor operation records.
struct Recorded<'a> {
    staff: bool,
    action: &'a str,
    request_id: Option<&'a str>,
}

/// Runs one factor check in a system-pool transaction with its audit row, under the lockout.
///
/// The attempt is **reserved before** the code is checked (an atomic slot of the 5-per-15-minutes
/// window), so parallel guesses cannot all slip past the counter; a success gives its slot back.
async fn guarded<T, F>(
    state: &ApiState,
    ctx: &SessionContext,
    record: Option<Recorded<'_>>,
    run: F,
) -> Result<T, Problem>
where
    F: for<'c> FnOnce(
        &'c mut sqlx::PgConnection,
    ) -> std::pin::Pin<
        Box<dyn std::future::Future<Output = Result<T, ever_ops_auth::AuthError>> + Send + 'c>,
    >,
{
    let key = lock_key(ctx);
    if !state.inner.totp_failures.allow(&key) {
        return Err(locked());
    }
    let mut tx = state.inner.sys.begin().await?;
    match run(&mut tx).await {
        Ok(value) => {
            if let Some(r) = record {
                ever_ops_db::events::audit(
                    &mut tx,
                    &Audit {
                        org_id: None,
                        provider_id: None,
                        actor_kind: if r.staff {
                            ActorKind::Staff
                        } else {
                            ActorKind::ProviderMember
                        },
                        actor_id: format!("user:{}", ctx.principal.user_id),
                        scope: None,
                        action: r.action,
                        target_kind: "user",
                        target_id: ctx.principal.user_id.to_string(),
                        before: None,
                        after: None,
                        request_id: r.request_id,
                    },
                )
                .await?;
            }
            tx.commit().await?;
            state.inner.totp_failures.refund(&key);
            Ok(value)
        }
        Err(ever_ops_auth::AuthError::InvalidCode) => {
            Err(Problem::from(ever_ops_auth::AuthError::InvalidCode))
        }
        Err(e) => {
            state.inner.totp_failures.refund(&key);
            Err(e.into())
        }
    }
}

fn rfc3339(t: time::OffsetDateTime) -> String {
    t.format(&time::format_description::well_known::Rfc3339)
        .unwrap_or_default()
}

async fn enrol(state: &ApiState, ctx: &SessionContext) -> Result<Json<Enrolment>, Problem> {
    let key = totp_key(state)?.clone();
    let (user, email, brand) = (
        ctx.principal.user_id,
        ctx.principal.email.clone(),
        state.inner.cfg.brand_name.clone(),
    );
    let e = guarded(state, ctx, None, move |c| {
        Box::pin(async move { ever_ops_auth::totp::enrol(c, &key, user, &email, &brand).await })
    })
    .await?;
    Ok(Json(Enrolment {
        otpauth_uri: e.otpauth_uri,
        secret: e.secret,
    }))
}

async fn confirm(
    state: &ApiState,
    ctx: &SessionContext,
    code: &str,
    staff: bool,
    rid: Option<&str>,
) -> Result<Json<RecoveryCodes>, Problem> {
    let key = totp_key(state)?.clone();
    let (user, session, code) = (ctx.principal.user_id, ctx.session_id, code.to_owned());
    let record = Recorded {
        staff,
        action: if staff {
            "staff.factor_enrolled"
        } else {
            "provider.factor_enrolled"
        },
        request_id: rid,
    };
    let codes = guarded(state, ctx, Some(record), move |c| {
        Box::pin(async move { ever_ops_auth::totp::confirm(c, &key, user, session, &code).await })
    })
    .await?;
    Ok(Json(RecoveryCodes {
        recovery_codes: codes,
    }))
}

async fn present(
    state: &ApiState,
    ctx: &SessionContext,
    code: &str,
) -> Result<Json<Presented>, Problem> {
    let key = totp_key(state)?.clone();
    let (user, session, code) = (ctx.principal.user_id, ctx.session_id, code.to_owned());
    let at = guarded(state, ctx, None, move |c| {
        Box::pin(async move { ever_ops_auth::totp::present(c, &key, user, session, &code).await })
    })
    .await?;
    Ok(Json(Presented {
        presented_at: rfc3339(at),
    }))
}

async fn recover(
    state: &ApiState,
    ctx: &SessionContext,
    code: &str,
    staff: bool,
    rid: Option<&str>,
) -> Result<Json<Presented>, Problem> {
    let (user, session, code) = (ctx.principal.user_id, ctx.session_id, code.to_owned());
    let record = Recorded {
        staff,
        action: if staff {
            "staff.recovery_code_used"
        } else {
            "provider.recovery_code_used"
        },
        request_id: rid,
    };
    let at = guarded(state, ctx, Some(record), move |c| {
        Box::pin(async move { ever_ops_auth::totp::recover(c, user, session, &code).await })
    })
    .await?;
    Ok(Json(Presented {
        presented_at: rfc3339(at),
    }))
}

fn provider_member(me: &SignedIn) -> Result<(), Problem> {
    if me.ctx.principal.provider_roles.is_empty() {
        Err(Problem::new(
            StatusCode::FORBIDDEN,
            "not_provider_member",
            "You are not a member of any provider",
        ))
    } else {
        Ok(())
    }
}

/// Starts enrolment of a provider member's TOTP factor (again, while unconfirmed).
#[utoipa::path(post, path = "/v1/provider/2fa/enrol", tag = "provider", security(("session" = [])),
    responses((status = 200, body = Enrolment), (status = 403, body = Problem), (status = 409, body = Problem),
              (status = 503, body = Problem)))]
pub(crate) async fn provider_enrol(
    State(state): State<ApiState>,
    me: SignedIn,
) -> Result<Json<Enrolment>, Problem> {
    provider_member(&me)?;
    enrol(&state, &me.ctx).await
}

/// Confirms enrolment with a first code; returns ten recovery codes once.
#[utoipa::path(post, path = "/v1/provider/2fa/confirm", tag = "provider", security(("session" = [])), request_body = CodeBody,
    responses((status = 200, body = RecoveryCodes), (status = 401, body = Problem), (status = 403, body = Problem),
              (status = 409, body = Problem), (status = 423, body = Problem)))]
pub(crate) async fn provider_confirm(
    State(state): State<ApiState>,
    me: SignedIn,
    Body(b): Body<CodeBody>,
) -> Result<Json<RecoveryCodes>, Problem> {
    provider_member(&me)?;
    confirm(&state, &me.ctx, &b.code, false, me.request_id.as_deref()).await
}

/// Presents a code on this session (opens the 12 h provider window).
#[utoipa::path(post, path = "/v1/provider/2fa/present", tag = "provider", security(("session" = [])), request_body = CodeBody,
    responses((status = 200, body = Presented), (status = 401, body = Problem), (status = 403, body = Problem),
              (status = 423, body = Problem)))]
pub(crate) async fn provider_present(
    State(state): State<ApiState>,
    me: SignedIn,
    Body(b): Body<CodeBody>,
) -> Result<Json<Presented>, Problem> {
    provider_member(&me)?;
    present(&state, &me.ctx, &b.code).await
}

/// Presents a one-time recovery code instead.
#[utoipa::path(post, path = "/v1/provider/2fa/recovery", tag = "provider", security(("session" = [])), request_body = RecoveryBody,
    responses((status = 200, body = Presented), (status = 401, body = Problem), (status = 403, body = Problem),
              (status = 423, body = Problem)))]
pub(crate) async fn provider_recovery(
    State(state): State<ApiState>,
    me: SignedIn,
    Body(b): Body<RecoveryBody>,
) -> Result<Json<Presented>, Problem> {
    provider_member(&me)?;
    recover(
        &state,
        &me.ctx,
        &b.recovery_code,
        false,
        me.request_id.as_deref(),
    )
    .await
}

/// Starts enrolment of a staff member's TOTP factor.
#[utoipa::path(post, path = "/v1/staff/2fa/enrol", tag = "staff", security(("staff_session" = [])),
    responses((status = 200, body = Enrolment), (status = 403, body = Problem), (status = 409, body = Problem),
              (status = 503, body = Problem)))]
pub(crate) async fn staff_enrol(
    State(state): State<ApiState>,
    s: StaffSession,
) -> Result<Json<Enrolment>, Problem> {
    enrol(&state, &s.ctx).await
}

/// Confirms a staff member's enrolment; returns ten recovery codes once.
#[utoipa::path(post, path = "/v1/staff/2fa/confirm", tag = "staff", security(("staff_session" = [])), request_body = CodeBody,
    responses((status = 200, body = RecoveryCodes), (status = 401, body = Problem), (status = 403, body = Problem),
              (status = 409, body = Problem), (status = 423, body = Problem)))]
pub(crate) async fn staff_confirm(
    State(state): State<ApiState>,
    s: StaffSession,
    Body(b): Body<CodeBody>,
) -> Result<Json<RecoveryCodes>, Problem> {
    confirm(&state, &s.ctx, &b.code, true, s.request_id.as_deref()).await
}

/// Presents a staff code on this session (every staff action needs it).
#[utoipa::path(post, path = "/v1/staff/2fa/present", tag = "staff", security(("staff_session" = [])), request_body = CodeBody,
    responses((status = 200, body = Presented), (status = 401, body = Problem), (status = 403, body = Problem),
              (status = 423, body = Problem)))]
pub(crate) async fn staff_present(
    State(state): State<ApiState>,
    s: StaffSession,
    Body(b): Body<CodeBody>,
) -> Result<Json<Presented>, Problem> {
    present(&state, &s.ctx, &b.code).await
}

/// Presents a staff recovery code.
#[utoipa::path(post, path = "/v1/staff/2fa/recovery", tag = "staff", security(("staff_session" = [])), request_body = RecoveryBody,
    responses((status = 200, body = Presented), (status = 401, body = Problem), (status = 403, body = Problem),
              (status = 423, body = Problem)))]
pub(crate) async fn staff_recovery(
    State(state): State<ApiState>,
    s: StaffSession,
    Body(b): Body<RecoveryBody>,
) -> Result<Json<Presented>, Problem> {
    recover(
        &state,
        &s.ctx,
        &b.recovery_code,
        true,
        s.request_id.as_deref(),
    )
    .await
}

/// The second-factor routes.
pub(crate) fn routes() -> OpenApiRouter<ApiState> {
    OpenApiRouter::new()
        .routes(routes!(provider_enrol))
        .routes(routes!(provider_confirm))
        .routes(routes!(provider_present))
        .routes(routes!(provider_recovery))
        .routes(routes!(staff_enrol))
        .routes(routes!(staff_confirm))
        .routes(routes!(staff_present))
        .routes(routes!(staff_recovery))
}
