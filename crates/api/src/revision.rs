// SPDX-License-Identifier: Apache-2.0
//! `If-Match` for revisioned resources (api-spec §1.9): a write sends the revision it read
//! (`"<rev>"`, as the `rev` field and the `ETag`-style quoted value); a missing header is
//! `428 precondition_required`, a stale one `409 stale {current_rev}` (raised by the domain update).

use axum::extract::FromRequestParts;
use axum::http::header;
use axum::http::request::Parts;

use crate::problem::Problem;

/// The revision the client read.
pub(crate) struct IfMatch(pub(crate) String);

impl<S: Send + Sync> FromRequestParts<S> for IfMatch {
    type Rejection = Problem;

    fn from_request_parts(
        parts: &mut Parts,
        _: &S,
    ) -> impl std::future::Future<Output = Result<Self, Self::Rejection>> + Send {
        std::future::ready(Self::parse(parts))
    }
}

impl IfMatch {
    fn parse(parts: &Parts) -> Result<Self, Problem> {
        let raw = parts
            .headers
            .get(header::IF_MATCH)
            .and_then(|v| v.to_str().ok())
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .ok_or_else(Problem::precondition_required)?;
        Ok(Self(
            raw.trim_start_matches("W/").trim_matches('"').to_owned(),
        ))
    }
}
