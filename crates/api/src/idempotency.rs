// SPDX-License-Identifier: Apache-2.0
//! `Idempotency-Key` (api-spec §1.7): required on POSTs that create something or record a decision.
//!
//! The key is claimed **inside the handler's own transaction** (`api_idempotency`), before the
//! domain change, and the answer is stored in the same transaction: a replay with the same body
//! gets the stored answer back with `Idempotent-Replayed: true`, another body under the same key
//! is `422 idempotency_key_reused`, and a concurrent duplicate waits on the key's row lock until
//! the first commits, then replays. A rolled-back attempt leaves nothing behind. Kept 24 h;
//!an expired key is reused in place.

use axum::Json;
use axum::extract::FromRequestParts;
use axum::http::request::Parts;
use axum::http::{HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use serde::Serialize;
use sha2::{Digest, Sha256};
use sqlx::{PgConnection, Row};

use crate::problem::Problem;

/// The `Idempotency-Key` header (required by the routes that take this extractor).
pub(crate) struct IdempotencyKey(pub(crate) String);

impl<S: Send + Sync> FromRequestParts<S> for IdempotencyKey {
    type Rejection = Problem;

    fn from_request_parts(
        parts: &mut Parts,
        _: &S,
    ) -> impl std::future::Future<Output = Result<Self, Self::Rejection>> + Send {
        std::future::ready(Self::parse(parts))
    }
}

impl IdempotencyKey {
    fn parse(parts: &Parts) -> Result<Self, Problem> {
        let Some(raw) = parts.headers.get("idempotency-key") else {
            return Err(Problem::invalid(
                "Idempotency-Key",
                "required",
                "Send an Idempotency-Key header (16–64 url-safe characters)",
            ));
        };
        let key = raw.to_str().unwrap_or_default().trim();
        let ok = (16..=64).contains(&key.len())
            && key
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
        if ok {
            Ok(Self(key.to_owned()))
        } else {
            Err(Problem::invalid(
                "Idempotency-Key",
                "out_of_range",
                "Idempotency-Key must be 16–64 url-safe characters",
            ))
        }
    }
}

/// What a claim found.
pub(crate) enum Claim {
    /// The key is ours: do the work, then [`store`].
    Fresh,
    /// A finished earlier attempt: answer this.
    Replay(Response),
}

fn hash_of<B: Serialize>(body: &B) -> [u8; 32] {
    let bytes = serde_json::to_vec(body).unwrap_or_default();
    Sha256::digest(bytes).into()
}

/// Claims `(principal, key)` for `operation` with the request body's hash (in the caller's
/// transaction).
pub(crate) async fn claim<B: Serialize>(
    conn: &mut PgConnection,
    principal: &str,
    key: &IdempotencyKey,
    operation: &str,
    body: &B,
) -> Result<Claim, Problem> {
    let hash = hash_of(body);
    let inserted = sqlx::query(
        "INSERT INTO api_idempotency (principal, idempotency_key, operation, request_sha256) VALUES ($1, $2, $3, $4) \
         ON CONFLICT (principal, idempotency_key) DO UPDATE \
           SET operation = EXCLUDED.operation, request_sha256 = EXCLUDED.request_sha256, status = NULL, \
               response = NULL, created_at = now(), expires_at = now() + interval '24 hours' \
           WHERE api_idempotency.expires_at < now() \
         RETURNING principal",
    )
    .bind(principal)
    .bind(&key.0)
    .bind(operation)
    .bind(hash.as_slice())
    .fetch_optional(&mut *conn)
    .await?;
    if inserted.is_some() {
        return Ok(Claim::Fresh);
    }
    let row = sqlx::query(
        "SELECT operation, request_sha256, status, response FROM api_idempotency \
         WHERE principal = $1 AND idempotency_key = $2",
    )
    .bind(principal)
    .bind(&key.0)
    .fetch_one(&mut *conn)
    .await?;
    let stored_op: String = row.try_get("operation")?;
    let stored_hash: Vec<u8> = row.try_get("request_sha256")?;
    if stored_op != operation || stored_hash != hash {
        return Err(Problem::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "idempotency_key_reused",
            "This Idempotency-Key was used for another request",
        ));
    }
    let status: Option<i16> = row.try_get("status")?;
    let Some(status) =
        status.and_then(|s| StatusCode::from_u16(u16::try_from(s).unwrap_or(500)).ok())
    else {
        return Err(Problem::new(
            StatusCode::CONFLICT,
            "idempotency_in_progress",
            "The same request is still running",
        ));
    };
    let body: Option<serde_json::Value> = row.try_get("response")?;
    let mut res = match body {
        Some(json) => (status, Json(json)).into_response(),
        None => status.into_response(),
    };
    // A stored refusal (a lapsed approval's `410`) replays as the problem it was.
    if status.is_client_error() || status.is_server_error() {
        res.headers_mut().insert(
            axum::http::header::CONTENT_TYPE,
            HeaderValue::from_static("application/problem+json"),
        );
    }
    res.headers_mut()
        .insert("idempotent-replayed", HeaderValue::from_static("true"));
    Ok(Claim::Replay(res))
}

/// Stores the answer of a [`Claim::Fresh`] key (same transaction, before commit).
pub(crate) async fn store<B: Serialize>(
    conn: &mut PgConnection,
    principal: &str,
    key: &IdempotencyKey,
    status: StatusCode,
    body: &B,
) -> Result<(), Problem> {
    let json = serde_json::to_value(body).map_err(|e| Problem::internal(&e))?;
    sqlx::query("UPDATE api_idempotency SET status = $3, response = $4 WHERE principal = $1 AND idempotency_key = $2")
        .bind(principal)
        .bind(&key.0)
        .bind(i16::try_from(status.as_u16()).unwrap_or(500))
        .bind(json)
        .execute(conn)
        .await?;
    Ok(())
}
