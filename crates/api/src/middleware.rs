// SPDX-License-Identifier: Apache-2.0
//! Cross-cutting response rules (api-spec §1.4, §1.5, §1.9):
//!
//! - **`X-Request-Id`** on every response: the proxy's id when it is well-formed, else a new ULID;
//!   a problem body gets the same id (`request_id`) and the request path (`instance`).
//! - **ETags** on successful JSON GETs: a strong ETag over the body; `If-None-Match` → `304`.
//! - **Caching**: `/v1/public/*` GETs are `public, max-age=60, stale-while-revalidate=300`; every
//!   other response is `private, no-store` (customer, provider and staff data is never cached by
//!   a shared cache).

use axum::body::{Body, to_bytes};
use axum::extract::Request;
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::middleware::Next;
use axum::response::Response;
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use sha2::{Digest, Sha256};

/// The request id of the current request (a request extension).
#[derive(Debug, Clone)]
pub(crate) struct RequestId(pub(crate) String);

const MAX_BODY: usize = 8 * 1024 * 1024;

fn well_formed(id: &str) -> bool {
    (8..=64).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
}

/// A strong ETag over `body`.
pub(crate) fn etag_of(body: &[u8]) -> String {
    let digest = Sha256::digest(body);
    format!("\"{}\"", URL_SAFE_NO_PAD.encode(&digest[..18]))
}

fn if_none_match_hits(headers: &HeaderMap, etag: &str) -> bool {
    headers
        .get(header::IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| {
            v.split(',')
                .any(|t| t.trim().trim_start_matches("W/") == etag || t.trim() == "*")
        })
}

/// The one response middleware of the API router.
pub(crate) async fn responses(mut req: Request, next: Next) -> Response {
    let id = req
        .headers()
        .get("x-request-id")
        .and_then(|v| v.to_str().ok())
        .filter(|v| well_formed(v))
        .map_or_else(|| ulid::Ulid::new().to_string(), ToOwned::to_owned);
    req.extensions_mut().insert(RequestId(id.clone()));
    let method = req.method().clone();
    let path = req.uri().path().to_owned();
    let conditional = req.headers().clone();
    let res = next.run(req).await;
    let (mut parts, body) = res.into_parts();
    let content_type = parts
        .headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .to_owned();
    let public = path.starts_with("/v1/public/");

    let body = if content_type.starts_with("application/problem+json") {
        match to_bytes(body, MAX_BODY).await {
            Ok(bytes) => match serde_json::from_slice::<serde_json::Value>(&bytes) {
                Ok(serde_json::Value::Object(mut map)) => {
                    map.insert("request_id".to_owned(), id.clone().into());
                    map.entry("instance").or_insert_with(|| path.clone().into());
                    let out = serde_json::to_vec(&map).unwrap_or_else(|_| bytes.to_vec());
                    parts.headers.remove(header::CONTENT_LENGTH);
                    Body::from(out)
                }
                _ => Body::from(bytes),
            },
            Err(_) => Body::empty(),
        }
    } else if (method == Method::GET || method == Method::HEAD)
        && parts.status == StatusCode::OK
        && content_type.starts_with("application/json")
    {
        match to_bytes(body, MAX_BODY).await {
            Ok(bytes) => {
                let etag = etag_of(&bytes);
                if let Ok(v) = HeaderValue::from_str(&etag) {
                    parts.headers.insert(header::ETAG, v);
                }
                if if_none_match_hits(&conditional, &etag) {
                    parts.status = StatusCode::NOT_MODIFIED;
                    parts.headers.remove(header::CONTENT_LENGTH);
                    parts.headers.remove(header::CONTENT_TYPE);
                    Body::empty()
                } else {
                    Body::from(bytes)
                }
            }
            Err(_) => Body::empty(),
        }
    } else {
        body
    };

    let cache = if public && (method == Method::GET || method == Method::HEAD) {
        "public, max-age=60, stale-while-revalidate=300"
    } else {
        "private, no-store"
    };
    parts
        .headers
        .entry(header::CACHE_CONTROL)
        .or_insert(HeaderValue::from_static(cache));
    if let Ok(v) = HeaderValue::from_str(&id) {
        parts.headers.insert("x-request-id", v);
    }
    Response::from_parts(parts, body)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_ids_and_etags() {
        assert!(well_formed("01JC0000000000000000000000"));
        assert!(!well_formed("short"));
        assert!(!well_formed("bad id with spaces"));
        let tag = etag_of(b"{}");
        assert!(tag.starts_with('"') && tag.ends_with('"'));
        let mut h = HeaderMap::new();
        h.insert(
            header::IF_NONE_MATCH,
            HeaderValue::from_str(&format!("W/{tag}, \"x\""))
                .unwrap_or(HeaderValue::from_static("")),
        );
        assert!(if_none_match_hits(&h, &tag));
        assert!(!if_none_match_hits(&HeaderMap::new(), &tag));
    }
}
