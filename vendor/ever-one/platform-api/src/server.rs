//! Server-side helpers (feature `axum`) the real service and `platform-fake` share: the problem
//! response, the caller and header extractors, and body parsing that answers `422` in the
//! contract's shape instead of axum's plain-text rejection.

use axum::extract::FromRequestParts;
use axum::http::request::Parts;
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::caller::{CallerIdentity, IDEMPOTENCY_HEADER, SUBJECT_HEADER, valid_subject};
use crate::ids::valid_idempotency_key;
use crate::problem::{Code, PROBLEM_JSON, Problem};

impl IntoResponse for Problem {
    fn into_response(self) -> Response {
        let status = StatusCode::from_u16(self.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
        let retry_after = match self.code {
            Code::CapacityUnavailable => Some("300"),
            Code::RateLimited | Code::Conflict | Code::ProviderUnavailable => Some("5"),
            _ => None,
        };
        let body = serde_json::to_vec(&self).unwrap_or_default();
        let mut response = (status, body).into_response();
        response
            .headers_mut()
            .insert(header::CONTENT_TYPE, HeaderValue::from_static(PROBLEM_JSON));
        if let Some(seconds) = retry_after {
            response
                .headers_mut()
                .insert(header::RETRY_AFTER, HeaderValue::from_static(seconds));
        }
        response
    }
}

/// A JSON answer with a status.
pub fn json<T: Serialize>(status: StatusCode, body: &T) -> Response {
    match serde_json::to_vec(body) {
        Ok(bytes) => {
            let mut response = (status, bytes).into_response();
            response.headers_mut().insert(
                header::CONTENT_TYPE,
                HeaderValue::from_static("application/json"),
            );
            response
        }
        Err(_) => Problem::internal().into_response(),
    }
}

/// Parses a request body, answering `422 invalid_request` (with serde's message) on failure.
///
/// # Errors
/// `422 invalid_request`.
pub fn parse_body<T: DeserializeOwned>(body: &[u8]) -> Result<T, Problem> {
    let body = if body.is_empty() {
        b"{}".as_slice()
    } else {
        body
    };
    serde_json::from_slice(body)
        .map_err(|e| Problem::invalid(format!("the body is not valid: {e}")))
}

/// The authenticated caller (the platform listener or the fake put it into the extensions).
/// Missing → `401 unauthorized`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Caller(pub CallerIdentity);

impl Caller {
    fn from_parts(parts: &Parts) -> Result<Self, Problem> {
        parts
            .extensions
            .get::<CallerIdentity>()
            .cloned()
            .map(Self)
            .ok_or_else(|| {
                Problem::unauthorized(
                    "a client certificate from Ever One's caller CA is required (spec 014 decision 6)",
                )
            })
    }
}

impl<S: Send + Sync> FromRequestParts<S> for Caller {
    type Rejection = Problem;

    fn from_request_parts(
        parts: &mut Parts,
        _state: &S,
    ) -> impl Future<Output = Result<Self, Self::Rejection>> + Send {
        std::future::ready(Self::from_parts(parts))
    }
}

/// The `Idempotency-Key` of a mutating request. Missing or malformed → `422 invalid_request`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IdempotencyKey(pub String);

impl IdempotencyKey {
    fn from_parts(parts: &Parts) -> Result<Self, Problem> {
        let key = parts
            .headers
            .get(IDEMPOTENCY_HEADER)
            .and_then(|v| v.to_str().ok())
            .ok_or_else(|| {
                Problem::invalid("the Idempotency-Key header is required on every mutating request")
            })?;
        if !valid_idempotency_key(key) {
            return Err(Problem::invalid(
                "Idempotency-Key must be 1–64 printable ASCII characters",
            ));
        }
        Ok(Self(key.to_owned()))
    }
}

impl<S: Send + Sync> FromRequestParts<S> for IdempotencyKey {
    type Rejection = Problem;

    fn from_request_parts(
        parts: &mut Parts,
        _state: &S,
    ) -> impl Future<Output = Result<Self, Self::Rejection>> + Send {
        std::future::ready(Self::from_parts(parts))
    }
}

/// The caller's human subject (`X-Caller-Subject`), recorded in the audit trail; optional.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Subject(pub Option<String>);

impl Subject {
    fn from_parts(parts: &Parts) -> Result<Self, Problem> {
        let Some(value) = parts.headers.get(SUBJECT_HEADER) else {
            return Ok(Self(None));
        };
        let subject = value
            .to_str()
            .ok()
            .filter(|s| valid_subject(s))
            .ok_or_else(|| {
                Problem::invalid("X-Caller-Subject must be 1–128 printable characters")
            })?;
        Ok(Self(Some(subject.to_owned())))
    }
}

impl<S: Send + Sync> FromRequestParts<S> for Subject {
    type Rejection = Problem;

    fn from_request_parts(
        parts: &mut Parts,
        _state: &S,
    ) -> impl Future<Output = Result<Self, Self::Rejection>> + Send {
        std::future::ready(Self::from_parts(parts))
    }
}

/// The `404 not_found` an unknown route of a platform API answers with.
#[must_use]
pub fn route_not_found() -> Problem {
    Problem::not_found("no such route in this API version")
}

#[cfg(test)]
mod tests {
    use axum::body::Body;
    use axum::http::{Request, StatusCode, header};
    use axum::response::IntoResponse as _;

    use super::{Caller, IdempotencyKey, parse_body};
    use crate::caller::CallerIdentity;
    use crate::problem::Problem;
    use axum::extract::FromRequestParts as _;

    #[tokio::test]
    async fn problems_answer_as_problem_json() {
        let response =
            Problem::new(crate::problem::Code::CapacityUnavailable, "full").into_response();
        assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(
            response.headers()[header::CONTENT_TYPE],
            "application/problem+json"
        );
        assert_eq!(response.headers()[header::RETRY_AFTER], "300");
    }

    #[tokio::test]
    async fn extractors_refuse_in_the_contract_shape() {
        let (mut parts, _body) = Request::builder()
            .body(Body::empty())
            .expect("request")
            .into_parts();
        let refused = Caller::from_request_parts(&mut parts, &())
            .await
            .expect_err("no caller");
        assert_eq!(refused.status, 401);
        parts.extensions.insert(CallerIdentity {
            caller: "ever-ops".into(),
            env: "dev".into(),
        });
        assert!(Caller::from_request_parts(&mut parts, &()).await.is_ok());
        let missing = IdempotencyKey::from_request_parts(&mut parts, &())
            .await
            .expect_err("no key");
        assert_eq!(missing.code.as_str(), "invalid_request");
        let bad: Result<serde_json::Value, _> = parse_body(b"{not json");
        assert_eq!(bad.expect_err("422").status, 422);
    }
}
