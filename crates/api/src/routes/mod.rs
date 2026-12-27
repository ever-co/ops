// SPDX-License-Identifier: Apache-2.0
//! The `api` role's operations, one module per surface; each returns an `OpenApiRouter` so the
//! router and the OpenAPI document are built from the same `#[utoipa::path]` declarations (no
//! route can exist without its operation, nor an operation without its route).

pub(crate) mod activation;
pub(crate) mod approvals;
pub(crate) mod catalog;
pub(crate) mod client;
pub(crate) mod connections;
pub(crate) mod engagements;
pub(crate) mod ever_now;
pub(crate) mod factor;
pub(crate) mod gate;
pub(crate) mod lifecycle;
pub(crate) mod mcp;
pub(crate) mod offboarding;
pub(crate) mod onboarding;
pub(crate) mod platform_events;
pub(crate) mod provider;
pub(crate) mod public;
pub(crate) mod realtime;
pub(crate) mod session;
pub(crate) mod staff;
pub(crate) mod time_logs;
pub(crate) mod usage;
pub(crate) mod webhooks_out;
pub(crate) mod work;

use axum::extract::rejection::JsonRejection;
use axum::extract::{FromRequest, Request};
use axum::http::StatusCode;
use serde::Serialize;
use serde::de::DeserializeOwned;
use utoipa::ToSchema;
use utoipa_axum::router::OpenApiRouter;

use crate::ApiState;
use crate::problem::Problem;

/// A page of items (api-spec §1.6). These lists are bounded by tenant, so they answer one page.
#[derive(Debug, Serialize, ToSchema)]
pub(crate) struct Page<T: ToSchema> {
    /// The items.
    pub(crate) items: Vec<T>,
    /// The cursor of the next page (absent on the last page).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) next_cursor: Option<String>,
}

impl<T: ToSchema> Page<T> {
    /// Every item, one page.
    pub(crate) fn all(items: Vec<T>) -> Self {
        Self {
            items,
            next_cursor: None,
        }
    }
}

/// A JSON request body whose rejections are problems: malformed JSON `400 bad_request`, a body that
/// does not fit (unknown field, wrong type — e.g. a price where none is accepted) `422 validation`,
/// a wrong content type `415`.
pub(crate) struct Body<T>(pub(crate) T);

impl<T: DeserializeOwned, S: Send + Sync> FromRequest<S> for Body<T> {
    type Rejection = Problem;

    async fn from_request(req: Request, state: &S) -> Result<Self, Self::Rejection> {
        match axum::Json::<T>::from_request(req, state).await {
            Ok(axum::Json(v)) => Ok(Self(v)),
            Err(JsonRejection::JsonDataError(e)) => {
                Err(Problem::invalid("body", "enum_invalid", e.body_text()))
            }
            Err(JsonRejection::JsonSyntaxError(e)) => {
                Err(
                    Problem::new(StatusCode::BAD_REQUEST, "bad_request", "Malformed JSON")
                        .detail(e.body_text()),
                )
            }
            Err(JsonRejection::MissingJsonContentType(_)) => Err(Problem::new(
                StatusCode::UNSUPPORTED_MEDIA_TYPE,
                "unsupported_media_type",
                "Send application/json",
            )),
            Err(e) if e.status() == StatusCode::PAYLOAD_TOO_LARGE => Err(Problem::new(
                StatusCode::PAYLOAD_TOO_LARGE,
                "payload_too_large",
                "The body is larger than this operation accepts",
            )),
            Err(e) => Err(
                Problem::new(StatusCode::BAD_REQUEST, "bad_request", "Unreadable body")
                    .detail(e.body_text()),
            ),
        }
    }
}

/// Every operation of the `api` role.
pub(crate) fn api() -> OpenApiRouter<ApiState> {
    OpenApiRouter::new()
        .merge(session::routes())
        .merge(client::routes())
        .merge(provider::routes())
        .merge(catalog::routes())
        .merge(public::routes())
        .merge(factor::routes())
        .merge(staff::routes())
        .merge(engagements::routes())
        .merge(gate::routes())
        .merge(lifecycle::routes())
        .merge(approvals::routes())
        .merge(work::routes())
        .merge(time_logs::routes())
        .merge(usage::routes())
        .merge(onboarding::routes())
        .merge(ever_now::routes())
        .merge(activation::routes())
        .merge(offboarding::routes())
        .merge(mcp::routes())
        .merge(webhooks_out::routes())
        .merge(realtime::routes())
        .merge(platform_events::routes())
        .merge(connections::routes())
}
