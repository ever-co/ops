// SPDX-License-Identifier: Apache-2.0
//! The activation door of an Ever Now purchase (api-spec §5.1 `GET /activate/{token}` and
//! `POST /activate/{token}/redeem`; integrations-spec §1.7; `docs/specs/now-sync-spec.md` §4).
//!
//! A sale on Ever Now creates a placeholder organization (`pending_claim`), an engagement and its hours; the
//! buyer is mailed `https://<app>/activate/<token>`. The page reads the **preview** without a session (who
//! operates what, the start, the hours — never a price, and the address only masked), the buyer signs in (magic
//! link or Ever ID), and the **redemption** makes the placeholder theirs and answers where to land.
//!
//! The token is the credential: 256 random bits, stored as a SHA-256 only, valid 14 days, redeemed once. An
//! unknown token answers `404 handoff_invalid` and never says whether it existed.

use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use ever_ops_domain_engagements::purchases::{Activated, ActivationError, ActivationPreview};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use crate::ApiState;
use crate::caller::SignedIn;
use crate::problem::Problem;

impl From<ActivationError> for Problem {
    fn from(e: ActivationError) -> Self {
        match e {
            ActivationError::Unknown => Self::new(
                StatusCode::NOT_FOUND,
                "handoff_invalid",
                "This activation link is not valid",
            ),
            ActivationError::Expired => Self::new(
                StatusCode::GONE,
                "expired",
                "This activation link expired: ask the provider for a new one",
            ),
            ActivationError::AlreadyRedeemed => Self::new(
                StatusCode::CONFLICT,
                "invalid_state",
                "This activation link was used already: sign in with the account that used it",
            )
            .with("state", "redeemed"),
            ActivationError::Cancelled => Self::new(
                StatusCode::CONFLICT,
                "invalid_state",
                "This purchase was cancelled on Ever Now",
            )
            .with("state", "cancelled"),
            ActivationError::Db(err) => err.into(),
        }
    }
}

/// What an activation link is for, before anybody signs in: the provider, the agent / team / person, the
/// booked start, the hours bought, and the link's `state` (`ready` | `redeemed` | `expired` | `cancelled`).
/// No price, and the buyer's address only masked.
#[utoipa::path(get, path = "/v1/activate/{token}", tag = "activation",
    params(("token" = String, Path, description = "the token of the e-mailed link")),
    responses((status = 200, body = ActivationPreview), (status = 404, body = Problem)))]
pub(crate) async fn preview(
    State(state): State<ApiState>,
    Path(token): Path<String>,
) -> Result<Json<ActivationPreview>, Problem> {
    Ok(Json(
        ever_ops_domain_engagements::purchases::activation_preview(&state.inner.sys, &token)
            .await?,
    ))
}

/// Redeems an activation link for the signed-in person: the organization the purchase created becomes theirs
/// (they are its owner) and the answer says where to land (`/engagements/<id>/overview`). Once: the same person
/// asking again gets the same answer; anybody else gets `409 invalid_state {state: redeemed}`. `410 expired`
/// after 14 days.
#[utoipa::path(post, path = "/v1/activate/{token}/redeem", tag = "activation", security(("session" = [])),
    params(("token" = String, Path, description = "the token of the e-mailed link")),
    responses((status = 200, body = Activated), (status = 401, body = Problem), (status = 404, body = Problem),
              (status = 409, body = Problem), (status = 410, body = Problem)))]
pub(crate) async fn redeem(
    State(state): State<ApiState>,
    me: SignedIn,
    Path(token): Path<String>,
) -> Result<Json<Activated>, Problem> {
    if me.ctx.origin != ever_ops_auth::Origin::Web {
        return Err(Problem::forbidden(
            "Activate with a customer session, not a staff one",
        ));
    }
    Ok(Json(
        ever_ops_domain_engagements::purchases::redeem_activation(
            &state.inner.sys,
            &token,
            me.ctx.principal.user_id,
        )
        .await?,
    ))
}

/// The activation operations.
pub(crate) fn routes() -> OpenApiRouter<ApiState> {
    OpenApiRouter::new()
        .routes(routes!(preview))
        .routes(routes!(redeem))
}
