//! The one error shape of the platform APIs (spec 014 decision 13; provisioning spec §2A.1, §3.4;
//! inference-gateway spec §3.2): RFC 9457 `application/problem+json` with `code`, `retryable` and,
//! where listed, `scope`, `reason`, `pjob_id`, `backend` and `target_id`.

use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

/// The media type every error is answered with.
pub const PROBLEM_JSON: &str = "application/problem+json";

/// Every `code` the platform APIs answer with, and its status and retryability (PS §3.4, plus
/// `not_implemented`, spec 014 decision 9, and the Inference API's `class_unusable`, IG §4.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum Code {
    /// 401: no valid caller certificate (or the fake's caller header).
    Unauthorized,
    /// 403: the caller is authenticated but not registered for this API, or the route is outside
    /// its scopes.
    Forbidden,
    /// 404: no such resource **for this caller** (another caller's tenant answers this too).
    NotFound,
    /// 409: an operation is in progress (retryable), or a `version` precondition failed.
    Conflict,
    /// 409: the same `Idempotency-Key` with a different request (a caller bug).
    IdempotencyMismatch,
    /// 422: the request is malformed.
    InvalidRequest,
    /// 422: the pinned or channel image is missing for the target's format.
    ImageNotFound,
    /// 422: the target policy refuses the placement (`reason` says why).
    PolicyDenied,
    /// 422: the Inference API's policy leaves a task class without a usable model.
    ClassUnusable,
    /// 423: protected (`reason`: `export_not_verified`, `second_approval_required`, `legal_hold`,
    /// `delete_protection`, `machines_on_target`).
    Protected,
    /// 429: a quota (`scope`: `tenant`, `target` or `global`).
    QuotaExceeded,
    /// 429: slow down (`Retry-After`).
    RateLimited,
    /// 500.
    Internal,
    /// 501: the backend can never do this.
    Unsupported,
    /// 501: the installation's backend does not implement this operation yet (spec 014 decision 9).
    NotImplemented,
    /// 502: Ever One's credential to the target was refused.
    TargetUnauthorized,
    /// 503: no capacity on any candidate target (`Retry-After: 300`).
    CapacityUnavailable,
    /// 503: the backend is unavailable.
    ProviderUnavailable,
    /// 504: the backend did not finish in time.
    Timeout,
}

impl Code {
    /// Every code, for tests and documents.
    pub const ALL: [Self; 19] = [
        Self::Unauthorized,
        Self::Forbidden,
        Self::NotFound,
        Self::Conflict,
        Self::IdempotencyMismatch,
        Self::InvalidRequest,
        Self::ImageNotFound,
        Self::PolicyDenied,
        Self::ClassUnusable,
        Self::Protected,
        Self::QuotaExceeded,
        Self::RateLimited,
        Self::Internal,
        Self::Unsupported,
        Self::NotImplemented,
        Self::TargetUnauthorized,
        Self::CapacityUnavailable,
        Self::ProviderUnavailable,
        Self::Timeout,
    ];

    /// The wire name.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Unauthorized => "unauthorized",
            Self::Forbidden => "forbidden",
            Self::NotFound => "not_found",
            Self::Conflict => "conflict",
            Self::IdempotencyMismatch => "idempotency_mismatch",
            Self::InvalidRequest => "invalid_request",
            Self::ImageNotFound => "image_not_found",
            Self::PolicyDenied => "policy_denied",
            Self::ClassUnusable => "class_unusable",
            Self::Protected => "protected",
            Self::QuotaExceeded => "quota_exceeded",
            Self::RateLimited => "rate_limited",
            Self::Internal => "internal",
            Self::Unsupported => "unsupported",
            Self::NotImplemented => "not_implemented",
            Self::TargetUnauthorized => "target_unauthorized",
            Self::CapacityUnavailable => "capacity_unavailable",
            Self::ProviderUnavailable => "provider_unavailable",
            Self::Timeout => "timeout",
        }
    }

    /// The HTTP status.
    #[must_use]
    pub const fn status(self) -> u16 {
        match self {
            Self::Unauthorized => 401,
            Self::Forbidden => 403,
            Self::NotFound => 404,
            Self::Conflict | Self::IdempotencyMismatch => 409,
            Self::InvalidRequest
            | Self::ImageNotFound
            | Self::PolicyDenied
            | Self::ClassUnusable => 422,
            Self::Protected => 423,
            Self::QuotaExceeded | Self::RateLimited => 429,
            Self::Internal => 500,
            Self::Unsupported | Self::NotImplemented => 501,
            Self::TargetUnauthorized => 502,
            Self::CapacityUnavailable | Self::ProviderUnavailable => 503,
            Self::Timeout => 504,
        }
    }

    /// Whether the same request may be retried (PS §3.4).
    #[must_use]
    pub const fn retryable(self) -> bool {
        matches!(
            self,
            Self::Conflict
                | Self::RateLimited
                | Self::Internal
                | Self::CapacityUnavailable
                | Self::ProviderUnavailable
                | Self::Timeout
        )
    }

    /// A short title.
    #[must_use]
    pub const fn title(self) -> &'static str {
        match self {
            Self::Unauthorized => "Caller not authenticated",
            Self::Forbidden => "Forbidden",
            Self::NotFound => "Not found",
            Self::Conflict => "Conflict",
            Self::IdempotencyMismatch => "Idempotency key reused with another request",
            Self::InvalidRequest => "Invalid request",
            Self::ImageNotFound => "Image not found",
            Self::PolicyDenied => "Refused by the target policy",
            Self::ClassUnusable => "A task class has no usable model",
            Self::Protected => "Protected",
            Self::QuotaExceeded => "Quota exceeded",
            Self::RateLimited => "Rate limited",
            Self::Internal => "Internal error",
            Self::Unsupported => "Unsupported by the backend",
            Self::NotImplemented => "Not implemented yet",
            Self::TargetUnauthorized => "Target refused Ever One's credential",
            Self::CapacityUnavailable => "No capacity",
            Self::ProviderUnavailable => "Backend unavailable",
            Self::Timeout => "Backend timeout",
        }
    }

    /// The code for a wire name.
    #[must_use]
    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|c| c.as_str() == name)
    }
}

/// The `reason` of a `422 policy_denied` (PS §3.4).
pub mod policy_reason {
    /// The explicit backend, or every candidate's, is outside `allowed_backends`.
    pub const BACKEND_NOT_ALLOWED: &str = "backend_not_allowed";
    /// The explicit target is outside `allowed_targets`.
    pub const TARGET_NOT_ALLOWED: &str = "target_not_allowed";
    /// The residency is not allowed or no target serves it.
    pub const RESIDENCY: &str = "residency";
    /// No target in the allowed regions.
    pub const REGION: &str = "region";
    /// No candidate within the cost ceiling.
    pub const COST_CEILING: &str = "cost_ceiling";
    /// No target admits the tenant.
    pub const TARGET_ADMISSION: &str = "target_admission";
    /// No target offers the effective isolation.
    pub const ISOLATION: &str = "isolation";
}

/// An error answer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct Problem {
    /// `urn:ever-one:platform:<code>`.
    #[serde(rename = "type")]
    pub kind: String,
    /// A short summary of the code.
    pub title: String,
    /// The HTTP status.
    pub status: u16,
    /// What happened, for a human. Never a secret or another tenant's data.
    pub detail: String,
    /// The machine-readable code.
    pub code: Code,
    /// Whether the same request may be retried.
    pub retryable: bool,
    /// `quota_exceeded`: `tenant`, `target` or `global`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<String>,
    /// `policy_denied`, `protected`, `conflict`: why.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// `conflict`: the running job.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pjob_id: Option<String>,
    /// `not_implemented`, `unsupported`: the backend.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backend: Option<String>,
    /// `not_implemented`, `quota_exceeded {scope: target}`: the target.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_id: Option<String>,
}

impl Problem {
    /// A problem of `code` with `detail`.
    pub fn new(code: Code, detail: impl Into<String>) -> Self {
        Self {
            kind: format!("urn:ever-one:platform:{}", code.as_str()),
            title: code.title().to_owned(),
            status: code.status(),
            detail: detail.into(),
            code,
            retryable: code.retryable(),
            scope: None,
            reason: None,
            pjob_id: None,
            backend: None,
            target_id: None,
        }
    }

    /// Sets `scope`.
    #[must_use]
    pub fn scope(mut self, scope: impl Into<String>) -> Self {
        self.scope = Some(scope.into());
        self
    }

    /// Sets `reason`.
    #[must_use]
    pub fn reason(mut self, reason: impl Into<String>) -> Self {
        self.reason = Some(reason.into());
        self
    }

    /// Sets `pjob_id`.
    #[must_use]
    pub fn pjob(mut self, pjob_id: impl Into<String>) -> Self {
        self.pjob_id = Some(pjob_id.into());
        self
    }

    /// Sets `backend` and `target_id`.
    #[must_use]
    pub fn on_target(mut self, backend: impl Into<String>, target_id: impl Into<String>) -> Self {
        self.backend = Some(backend.into());
        self.target_id = Some(target_id.into());
        self
    }

    /// `401 unauthorized`.
    pub fn unauthorized(detail: impl Into<String>) -> Self {
        Self::new(Code::Unauthorized, detail)
    }

    /// `403 forbidden`.
    pub fn forbidden(detail: impl Into<String>) -> Self {
        Self::new(Code::Forbidden, detail)
    }

    /// `404 not_found`.
    pub fn not_found(detail: impl Into<String>) -> Self {
        Self::new(Code::NotFound, detail)
    }

    /// `422 invalid_request`.
    pub fn invalid(detail: impl Into<String>) -> Self {
        Self::new(Code::InvalidRequest, detail)
    }

    /// `422 policy_denied {reason}`.
    pub fn policy_denied(reason: &str, detail: impl Into<String>) -> Self {
        Self::new(Code::PolicyDenied, detail).reason(reason)
    }

    /// `429 quota_exceeded {scope}`.
    pub fn quota(scope: &str, detail: impl Into<String>) -> Self {
        Self::new(Code::QuotaExceeded, detail).scope(scope)
    }

    /// `501 not_implemented` for an operation on a target whose backend does not have it yet.
    #[must_use]
    pub fn not_implemented(operation: &str, backend: &str, target_id: &str) -> Self {
        Self::new(
            Code::NotImplemented,
            format!(
                "the {backend} backend of this installation does not implement `{operation}` yet \
                 (target `{target_id}`); spec 014 decision 9"
            ),
        )
        .on_target(backend, target_id)
    }

    /// `501 not_implemented` for a route this installation does not serve yet.
    #[must_use]
    pub fn route_not_implemented(route: &str, epic: &str) -> Self {
        Self::new(
            Code::NotImplemented,
            format!("`{route}` is not implemented by this installation yet ({epic})"),
        )
    }

    /// `500 internal` (the detail is logged, never sent).
    #[must_use]
    pub fn internal() -> Self {
        Self::new(Code::Internal, "internal error")
    }
}

impl std::fmt::Display for Problem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} {}: {}", self.status, self.code.as_str(), self.detail)
    }
}

impl std::error::Error for Problem {}

#[cfg(test)]
mod tests {
    use super::{Code, Problem};

    /// The PS §3.4 table (and spec 014's additions), row by row.
    #[test]
    fn codes_match_the_spec_table() {
        let table: Vec<(&str, u16, bool)> = Code::ALL
            .iter()
            .map(|c| (c.as_str(), c.status(), c.retryable()))
            .collect();
        assert_eq!(
            table,
            vec![
                ("unauthorized", 401, false),
                ("forbidden", 403, false),
                ("not_found", 404, false),
                ("conflict", 409, true),
                ("idempotency_mismatch", 409, false),
                ("invalid_request", 422, false),
                ("image_not_found", 422, false),
                ("policy_denied", 422, false),
                ("class_unusable", 422, false),
                ("protected", 423, false),
                ("quota_exceeded", 429, false),
                ("rate_limited", 429, true),
                ("internal", 500, true),
                ("unsupported", 501, false),
                ("not_implemented", 501, false),
                ("target_unauthorized", 502, false),
                ("capacity_unavailable", 503, true),
                ("provider_unavailable", 503, true),
                ("timeout", 504, true),
            ]
        );
        for code in Code::ALL {
            assert_eq!(Code::parse(code.as_str()), Some(code));
        }
    }

    #[test]
    fn a_problem_serialises_with_its_extension_members() {
        let p = Problem::quota("tenant", "max_machines 0 reached");
        let json = serde_json::to_value(&p).expect("json");
        assert_eq!(json["type"], "urn:ever-one:platform:quota_exceeded");
        assert_eq!(json["status"], 429);
        assert_eq!(json["code"], "quota_exceeded");
        assert_eq!(json["retryable"], false);
        assert_eq!(json["scope"], "tenant");
        assert!(json.get("reason").is_none(), "absent members are omitted");
        let back: Problem = serde_json::from_value(json).expect("round trip");
        assert_eq!(back, p);
    }
}
