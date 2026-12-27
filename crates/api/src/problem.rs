// SPDX-License-Identifier: Apache-2.0
//! `application/problem+json` errors (RFC 9457, api-spec §1.5): a stable machine `code` from the
//! closed catalogue, the `type` URI derived from it, an optional `detail`, field `errors[]`, and
//! code-specific members (`scope`, `current_rev`, `reauth_url` …). `request_id` and `instance` are
//! filled in by the request-id middleware, which sees the request this problem answers.

use axum::Json;
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde::Serialize;
use serde_json::{Map, Value};
use utoipa::ToSchema;

/// The base of every problem `type` URI.
pub const PROBLEM_BASE: &str = "https://ops-app.ever.co/problems/";

/// One invalid field (`errors[]`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct FieldError {
    /// The field (dotted path for nested members, or a header name).
    pub field: String,
    /// `required`, `too_long`, `email_invalid`, `url_invalid`, `enum_invalid`, `out_of_range`, `taken` …
    pub code: String,
    /// A sentence for a person.
    pub message: String,
}

/// A problem response.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct Problem {
    /// `https://ops-app.ever.co/problems/<code>`.
    #[serde(rename = "type")]
    pub kind: String,
    /// Human summary.
    pub title: String,
    /// HTTP status.
    #[serde(serialize_with = "status_code")]
    #[schema(value_type = u16)]
    pub status: StatusCode,
    /// Stable machine code (`not_found`, `scope_missing`, `stale` …).
    #[schema(value_type = String)]
    pub code: &'static str,
    /// What happened, for a person (never a secret or another tenant's data).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// The request path this problem answers (set by the middleware).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub instance: Option<String>,
    /// `X-Request-Id` of the request (set by the middleware).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
    /// Field errors (`validation`).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub errors: Vec<FieldError>,
    /// Code-specific members (`scope`, `current_rev`, `reauth_url`, `state` …).
    #[serde(flatten)]
    #[schema(ignore)]
    pub extra: Map<String, Value>,
}

#[allow(clippy::trivially_copy_pass_by_ref)]
fn status_code<S: serde::Serializer>(status: &StatusCode, s: S) -> Result<S::Ok, S::Error> {
    s.serialize_u16(status.as_u16())
}

impl Problem {
    /// A problem with a status, code and title.
    pub fn new(status: StatusCode, code: &'static str, title: impl Into<String>) -> Self {
        Self {
            kind: format!("{PROBLEM_BASE}{code}"),
            title: title.into(),
            status,
            code,
            detail: None,
            instance: None,
            request_id: None,
            errors: Vec::new(),
            extra: Map::new(),
        }
    }

    /// Adds a detail sentence.
    #[must_use]
    pub fn detail(mut self, detail: impl Into<String>) -> Self {
        self.detail = Some(detail.into());
        self
    }

    /// Adds a code-specific member.
    #[must_use]
    pub fn with(mut self, key: &str, value: impl Into<Value>) -> Self {
        self.extra.insert(key.to_owned(), value.into());
        self
    }

    /// 404 — also what another tenant's resource looks like (T6, T10).
    pub fn not_found() -> Self {
        Self::new(StatusCode::NOT_FOUND, "not_found", "Not found")
    }

    /// 404 for a route whose feature flag is off (testing-strategy §6.6 step 5).
    pub fn feature_disabled(flag: &str) -> Self {
        Self::new(
            StatusCode::NOT_FOUND,
            "feature_disabled",
            format!("Feature `{flag}` is disabled"),
        )
    }

    /// 401: no or invalid credential.
    pub fn unauthorized() -> Self {
        Self::new(StatusCode::UNAUTHORIZED, "unauthenticated", "Sign in first")
    }

    /// 403: the role does not allow it.
    pub fn forbidden(detail: impl Into<String>) -> Self {
        Self::new(StatusCode::FORBIDDEN, "forbidden", "Not allowed").detail(detail)
    }

    /// 403: a scope is missing (`{scope}`).
    pub fn scope_missing(scope: &str) -> Self {
        Self::new(StatusCode::FORBIDDEN, "scope_missing", "A scope is missing").with("scope", scope)
    }

    /// 403: an API key on a session-only route.
    pub fn key_not_allowed() -> Self {
        Self::new(
            StatusCode::FORBIDDEN,
            "key_not_allowed",
            "This route needs a signed-in person, not an API key",
        )
    }

    /// 422: one invalid field.
    pub fn invalid(field: &str, code: &str, message: impl Into<String>) -> Self {
        let mut p = Self::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "validation",
            "Validation failed",
        );
        p.detail = Some("1 field is invalid".to_owned());
        p.errors.push(FieldError {
            field: field.to_owned(),
            code: code.to_owned(),
            message: message.into(),
        });
        p
    }

    /// 403: a customer action that needs a recent sign-in (api-spec §1.3 step-up: `auth_time` ≤ 15
    /// min) — `{reauth_url}` signs the person in again and comes back.
    pub fn reauth_required() -> Self {
        Self::new(
            StatusCode::FORBIDDEN,
            "reauth_required",
            "Sign in again to confirm this change",
        )
        .detail("this change needs a sign-in from the last 15 minutes")
        .with("reauth_url", "/signin?reauth=1")
    }

    /// 409: `If-Match` is not the current revision (`{current_rev}`).
    pub fn stale(current_rev: &str) -> Self {
        Self::new(StatusCode::CONFLICT, "stale", "Somebody changed this first")
            .with("current_rev", current_rev)
    }

    /// 428: a write to a revisioned resource without `If-Match`.
    pub fn precondition_required() -> Self {
        Self::new(
            StatusCode::PRECONDITION_REQUIRED,
            "precondition_required",
            "Send If-Match with the current revision",
        )
    }

    /// 500 without leaking internals (the cause is logged).
    pub fn internal(err: &dyn std::fmt::Display) -> Self {
        tracing::error!(error = %err, "internal error");
        Self::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal",
            "Something went wrong",
        )
    }
}

impl IntoResponse for Problem {
    fn into_response(self) -> Response {
        let status = self.status;
        let mut res = (status, Json(self)).into_response();
        res.headers_mut().insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/problem+json"),
        );
        res
    }
}

impl From<sqlx::Error> for Problem {
    fn from(err: sqlx::Error) -> Self {
        Self::internal(&err)
    }
}

impl From<ever_ops_db::DbError> for Problem {
    fn from(err: ever_ops_db::DbError) -> Self {
        Self::internal(&err)
    }
}

impl From<ever_ops_auth::AuthError> for Problem {
    fn from(err: ever_ops_auth::AuthError) -> Self {
        use ever_ops_auth::AuthError as E;
        match err {
            // `invalid_email` stays the sign-in code the web maps to copy (@ever-ops/messages).
            E::InvalidEmail => {
                let mut p = Self::invalid("email", "email_invalid", err.to_string());
                p.code = "invalid_email";
                p.kind = format!("{PROBLEM_BASE}invalid_email");
                p
            }
            E::RateLimited => Self::new(
                StatusCode::TOO_MANY_REQUESTS,
                "rate_limited",
                err.to_string(),
            ),
            E::InvalidLink => Self::new(StatusCode::UNAUTHORIZED, "invalid_link", err.to_string()),
            E::NoSession => Self::unauthorized(),
            E::OidcIssuerUnknown(_) => Self::not_found().detail(err.to_string()),
            E::OidcState => Self::new(
                StatusCode::UNAUTHORIZED,
                "oidc_state_invalid",
                err.to_string(),
            ),
            E::OidcRejected(_) => {
                Self::new(StatusCode::UNAUTHORIZED, "oidc_rejected", err.to_string())
            }
            E::OidcUnavailable(_) => Self::new(
                StatusCode::SERVICE_UNAVAILABLE,
                "upstream_unavailable",
                "The identity provider is unavailable; try again shortly",
            ),
            E::EmailUnverified => {
                Self::new(StatusCode::FORBIDDEN, "email_unverified", err.to_string())
            }
            E::IdentityLinkConflict => Self::new(
                StatusCode::CONFLICT,
                "identity_link_conflict",
                err.to_string(),
            ),
            E::NotStaff => Self::new(StatusCode::FORBIDDEN, "not_staff", err.to_string()),
            E::FactorEnrolled => {
                Self::new(StatusCode::CONFLICT, "factor_enrolled", err.to_string())
            }
            E::FactorNotEnrolled => Self::new(
                StatusCode::FORBIDDEN,
                "factor_not_enrolled",
                err.to_string(),
            ),
            E::InvalidCode => Self::new(StatusCode::UNAUTHORIZED, "invalid_code", err.to_string()),
            E::TotpUnavailable => Self::new(
                StatusCode::SERVICE_UNAVAILABLE,
                "upstream_unavailable",
                err.to_string(),
            ),
            E::Db(e) => Self::internal(&e),
        }
    }
}

impl From<ever_ops_domain_identities::orgs::UpdateError> for Problem {
    fn from(err: ever_ops_domain_identities::orgs::UpdateError) -> Self {
        use ever_ops_domain_identities::orgs::UpdateError as E;
        match err {
            E::NotFound => Self::not_found(),
            E::Stale(rev) => Self::stale(&rev),
            E::Invalid("slug", "taken") => Self::invalid("slug", "taken", "This slug is taken"),
            E::Invalid(field, code) => Self::invalid(field, code, format!("{field} is not valid")),
            E::Db(e) => Self::internal(&e),
        }
    }
}

impl From<ever_ops_domain_providers::profile::UpdateError> for Problem {
    fn from(err: ever_ops_domain_providers::profile::UpdateError) -> Self {
        use ever_ops_domain_providers::profile::UpdateError as E;
        match err {
            E::NotFound => Self::not_found(),
            E::Stale(rev) => Self::stale(&rev),
            E::Invalid("slug", "taken") => Self::invalid("slug", "taken", "This slug is taken"),
            E::Invalid(field, code) => Self::invalid(field, code, format!("{field} is not valid")),
            E::Db(e) => Self::internal(&e),
        }
    }
}
