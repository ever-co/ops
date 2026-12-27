// SPDX-License-Identifier: Apache-2.0
//! Webhook endpoints of a customer organization or a provider (api-spec §5.5, §5A.1): registered with a URL that
//! passes the SSRF guard and the events of the owner's vocabulary, a signing secret shown once (sealed in the
//! database under `EVER_OPS_CONNECTORS_KEK`), disabled — never deleted — and a delivery log.
//!
//! The endpoint reads and writes run in the caller's tenant transaction (row-level security on
//! `webhook_endpoints`); the delivery log is the worker's table, read on the system pool for an endpoint the
//! caller was shown first.

use ever_ops_auth::sealed::SealKey;
use ever_ops_db::events::WebhookOwner;
use serde::{Deserialize, Serialize};
use sqlx::postgres::PgRow;
use sqlx::{PgConnection, Row};
use time::OffsetDateTime;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::guard::{self, GuardError};
use crate::{CUSTOMER_EVENTS, Net, PROVIDER_EVENTS};

/// The least time between two test events of one endpoint.
pub const TEST_INTERVAL_SECS: i64 = 30;

/// Active endpoints one owner may have.
pub const MAX_ACTIVE_ENDPOINTS: i64 = 10;

/// Failures of an endpoint operation.
#[derive(Debug, thiserror::Error)]
pub enum EndpointError {
    /// No such endpoint of this owner.
    #[error("not found")]
    NotFound,
    /// A field is refused: `(field, code, message)`.
    #[error("{2}")]
    Invalid(&'static str, &'static str, String),
    /// The owner has [`MAX_ACTIVE_ENDPOINTS`] active endpoints.
    #[error("at most 10 active webhook endpoints")]
    Limit,
    /// The secret cannot be sealed.
    #[error("cannot seal the signing secret")]
    Seal,
    /// The database.
    #[error(transparent)]
    Db(#[from] sqlx::Error),
}

/// An endpoint (never its secret).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct Endpoint {
    /// Id.
    pub id: Uuid,
    /// Where deliveries go (https).
    pub url: String,
    /// The events it receives.
    pub events: Vec<String>,
    /// `active` | `disabled`.
    pub status: String,
    /// Failed attempts since the last delivered one.
    pub consecutive_failures: i32,
    /// Registered.
    #[serde(with = "time::serde::rfc3339")]
    #[schema(value_type = String, format = DateTime)]
    pub created_at: OffsetDateTime,
    /// Disabled.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(with = "time::serde::rfc3339::option")]
    #[schema(value_type = Option<String>, format = DateTime)]
    pub disabled_at: Option<OffsetDateTime>,
    /// `owner` | `dead_deliveries` (5 dead deliveries in a row).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub disabled_reason: Option<String>,
}

/// `POST …/webhook-endpoints` — `{url, events[]}`.
#[derive(Debug, Clone, Deserialize, Serialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct NewEndpoint {
    /// An `https` URL whose host is public.
    pub url: String,
    /// Events of the owner's vocabulary (customer: api-spec §5.5; provider: §5A.1).
    pub events: Vec<String>,
}

/// One delivery of an event to an endpoint.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct Delivery {
    /// Id.
    pub id: i64,
    /// The event id (`webhook-id`, the same on every attempt).
    pub event_id: String,
    /// The event type.
    pub event_type: String,
    /// Attempts made.
    pub attempts: i32,
    /// The last answer's HTTP status (absent when there was none).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_status: Option<i32>,
    /// Why the last attempt failed without an answer (network, timeout, the SSRF guard).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
    /// `pending` | `delivered` | `retrying` | `given_up`.
    pub state: String,
    /// Queued.
    #[serde(with = "time::serde::rfc3339")]
    #[schema(value_type = String, format = DateTime)]
    pub created_at: OffsetDateTime,
    /// The next attempt.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(with = "time::serde::rfc3339::option")]
    #[schema(value_type = Option<String>, format = DateTime)]
    pub next_attempt_at: Option<OffsetDateTime>,
    /// Delivered (a 2xx answer).
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(with = "time::serde::rfc3339::option")]
    #[schema(value_type = Option<String>, format = DateTime)]
    pub delivered_at: Option<OffsetDateTime>,
}

/// The owner filter of a query: `(column, tenant function, id)`.
fn owner_filter(owner: WebhookOwner) -> (&'static str, &'static str, Uuid) {
    match owner {
        WebhookOwner::Org(id) => ("org_id", "app_org_ids", id),
        WebhookOwner::Provider(id) => ("provider_id", "app_provider_ids", id),
    }
}

const COLUMNS: &str =
    "id, url, events, status, consecutive_failures, created_at, disabled_at, disabled_reason";

fn row(r: &PgRow) -> Result<Endpoint, sqlx::Error> {
    Ok(Endpoint {
        id: r.try_get("id")?,
        url: r.try_get("url")?,
        events: r.try_get("events")?,
        status: r.try_get("status")?,
        consecutive_failures: r.try_get("consecutive_failures")?,
        created_at: r.try_get("created_at")?,
        disabled_at: r.try_get("disabled_at")?,
        disabled_reason: r.try_get("disabled_reason")?,
    })
}

/// The owner's endpoints, newest first.
///
/// # Errors
/// Database failures.
pub async fn list(
    conn: &mut PgConnection,
    owner: WebhookOwner,
) -> Result<Vec<Endpoint>, EndpointError> {
    let (col, func, id) = owner_filter(owner);
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "/* tenancy: {{col}} is org_id or provider_id, {{func}} its app_*_ids() */ \
         SELECT {COLUMNS} FROM webhook_endpoints WHERE {col} = $1 AND {col} = ANY ({func}()) \
         ORDER BY created_at DESC, id LIMIT 100"
    )))
    .bind(id)
    .fetch_all(&mut *conn)
    .await?;
    Ok(rows.iter().map(row).collect::<Result<_, _>>()?)
}

/// One endpoint of the owner.
///
/// # Errors
/// [`EndpointError::NotFound`], database failures.
pub async fn get(
    conn: &mut PgConnection,
    owner: WebhookOwner,
    endpoint: Uuid,
) -> Result<Endpoint, EndpointError> {
    let (col, func, id) = owner_filter(owner);
    let r = sqlx::query(sqlx::AssertSqlSafe(format!(
        "/* tenancy: {{col}} is org_id or provider_id, {{func}} its app_*_ids() */ \
         SELECT {COLUMNS} FROM webhook_endpoints WHERE id = $2 AND {col} = $1 AND {col} = ANY ({func}())"
    )))
    .bind(id)
    .bind(endpoint)
    .fetch_optional(&mut *conn)
    .await?
    .ok_or(EndpointError::NotFound)?;
    Ok(row(&r)?)
}

/// The associated data a secret is sealed under: it opens only on its own endpoint row.
#[must_use]
pub fn secret_aad(endpoint: Uuid) -> Vec<u8> {
    format!("webhook_endpoint:{endpoint}|signing_secret").into_bytes()
}

fn invalid(field: &'static str, code: &'static str, msg: impl Into<String>) -> EndpointError {
    EndpointError::Invalid(field, code, msg.into())
}

fn guard_error(e: &GuardError) -> EndpointError {
    let code = match e {
        GuardError::NotHttps => "https_required",
        GuardError::NotPublic(_) => "not_public",
        GuardError::Credentials => "credentials",
        GuardError::TooLong => "too_long",
        GuardError::Malformed | GuardError::Unresolved(_) => "invalid",
    };
    invalid("url", code, e.to_string())
}

/// Checks the events against the owner's vocabulary; returns them sorted, without duplicates.
///
/// # Errors
/// [`EndpointError::Invalid`].
pub fn check_events(owner: WebhookOwner, events: &[String]) -> Result<Vec<String>, EndpointError> {
    let vocabulary: &[&str] = match owner {
        WebhookOwner::Org(_) => &CUSTOMER_EVENTS,
        WebhookOwner::Provider(_) => &PROVIDER_EVENTS,
    };
    if events.is_empty() {
        return Err(invalid("events", "required", "name at least one event"));
    }
    if let Some(bad) = events.iter().find(|e| !vocabulary.contains(&e.as_str())) {
        return Err(invalid(
            "events",
            "enum_invalid",
            format!(
                "`{bad}` is not an event of this surface ({})",
                vocabulary.join(", ")
            ),
        ));
    }
    let mut v = events.to_vec();
    v.sort();
    v.dedup();
    Ok(v)
}

/// Checks a registration before any transaction opens: the URL passes the SSRF guard, and when its host resolves
/// now, every address must be public (a host that does not resolve yet is accepted: every delivery checks again);
/// the events belong to the owner's vocabulary.
///
/// # Errors
/// [`EndpointError::Invalid`].
pub async fn check_target(
    owner: WebhookOwner,
    body: &NewEndpoint,
    allow_hosts: &[String],
    net: &dyn Net,
) -> Result<(), EndpointError> {
    let target = guard::check_url(&body.url, allow_hosts).map_err(|e| guard_error(&e))?;
    if target.literal.is_none()
        && !target.allowed
        && let Ok(addrs) = net.resolve(&target.host, target.port).await
    {
        guard::check_addrs(&target, &addrs).map_err(|e| guard_error(&e))?;
    }
    check_events(owner, &body.events)?;
    Ok(())
}

/// Registers an endpoint (after [`check_target`]) and returns it with its signing secret (`whsec_…`, shown once).
/// The owner's registrations are serialised (an advisory lock), so the limit of active endpoints holds.
///
/// # Errors
/// [`EndpointError`].
pub async fn create(
    conn: &mut PgConnection,
    owner: WebhookOwner,
    created_by: Uuid,
    body: &NewEndpoint,
    kek: &SealKey,
    allow_hosts: &[String],
) -> Result<(Endpoint, String), EndpointError> {
    let target = guard::check_url(&body.url, allow_hosts).map_err(|e| guard_error(&e))?;
    let events = check_events(owner, &body.events)?;
    let (col, func, id) = owner_filter(owner);
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext($1))")
        .bind(format!("webhook_endpoints:{col}:{id}"))
        .execute(&mut *conn)
        .await?;
    let active: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "/* tenancy: {{col}} is org_id or provider_id, {{func}} its app_*_ids() */ \
         SELECT count(*) FROM webhook_endpoints WHERE {col} = $1 AND {col} = ANY ({func}()) AND status = 'active'"
    )))
    .bind(id)
    .fetch_one(&mut *conn)
    .await?;
    if active >= MAX_ACTIVE_ENDPOINTS {
        return Err(EndpointError::Limit);
    }
    let endpoint = Uuid::new_v4();
    let mut random = [0u8; 32];
    rand::RngCore::fill_bytes(&mut rand::rng(), &mut random);
    let secret = ever_ops_evernow_api::webhook::new_secret(&random);
    let sealed = kek
        .seal(&secret_aad(endpoint), secret.as_bytes())
        .map_err(|_| EndpointError::Seal)?;
    let mut stored = hex::decode(&sealed.nonce).map_err(|_| EndpointError::Seal)?;
    stored.extend(hex::decode(&sealed.ct).map_err(|_| EndpointError::Seal)?);
    let (org, provider) = match owner {
        WebhookOwner::Org(o) => (Some(o), None),
        WebhookOwner::Provider(p) => (None, Some(p)),
    };
    let r = sqlx::query(sqlx::AssertSqlSafe(format!(
        "INSERT INTO webhook_endpoints (id, org_id, provider_id, url, events, secret_ciphertext, kek_version, created_by) \
         VALUES ($1, $2, $3, $4, $5, $6, 1, $7) RETURNING {COLUMNS}"
    )))
    .bind(endpoint)
    .bind(org)
    .bind(provider)
    .bind(target.url.as_str())
    .bind(&events)
    .bind(&stored)
    .bind(created_by)
    .fetch_one(&mut *conn)
    .await?;
    Ok((row(&r)?, secret))
}

/// Opens an endpoint's sealed signing secret (`nonce ‖ ciphertext`).
///
/// # Errors
/// A tampered or foreign ciphertext, or the wrong key.
pub fn open_secret(kek: &SealKey, endpoint: Uuid, stored: &[u8]) -> Result<String, String> {
    if stored.len() <= 24 {
        return Err("the sealed secret is truncated".to_owned());
    }
    let (nonce, ct) = stored.split_at(24);
    let plain = kek
        .open(
            &secret_aad(endpoint),
            &ever_ops_auth::sealed::Sealed {
                ct: hex::encode(ct),
                nonce: hex::encode(nonce),
            },
        )
        .map_err(|e| e.to_string())?;
    String::from_utf8(plain).map_err(|_| "the secret is not text".to_owned())
}

/// Claims the right to send a test event: `false` when the endpoint's last test is under [`TEST_INTERVAL_SECS`] old.
///
/// # Errors
/// Database failures.
pub async fn claim_test(
    conn: &mut PgConnection,
    owner: WebhookOwner,
    endpoint: Uuid,
) -> Result<bool, EndpointError> {
    let (col, func, id) = owner_filter(owner);
    let claimed: Option<Uuid> = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "/* tenancy: {{col}} is org_id or provider_id, {{func}} its app_*_ids() */ \
         UPDATE webhook_endpoints SET last_tested_at = now() \
         WHERE id = $2 AND {col} = $1 AND {col} = ANY ({func}()) \
           AND (last_tested_at IS NULL OR last_tested_at < now() - $3 * interval '1 second') RETURNING id"
    )))
    .bind(id)
    .bind(endpoint)
    .bind(TEST_INTERVAL_SECS)
    .fetch_optional(&mut *conn)
    .await?;
    Ok(claimed.is_some())
}

/// Disables an endpoint (idempotent; pending deliveries give up at their next attempt).
///
/// # Errors
/// [`EndpointError::NotFound`], database failures.
pub async fn disable(
    conn: &mut PgConnection,
    owner: WebhookOwner,
    endpoint: Uuid,
) -> Result<Endpoint, EndpointError> {
    let (col, func, id) = owner_filter(owner);
    sqlx::query(sqlx::AssertSqlSafe(format!(
        "/* tenancy: {{col}} is org_id or provider_id, {{func}} its app_*_ids() */ \
         UPDATE webhook_endpoints SET status = 'disabled', disabled_at = now(), disabled_reason = 'owner' \
         WHERE id = $2 AND {col} = $1 AND {col} = ANY ({func}()) AND status = 'active'"
    )))
    .bind(id)
    .bind(endpoint)
    .execute(&mut *conn)
    .await?;
    get(conn, owner, endpoint).await
}

/// The newest 100 deliveries of an endpoint (system pool: the caller was shown the endpoint first).
///
/// # Errors
/// Database failures.
pub async fn deliveries(
    sys: &mut PgConnection,
    endpoint: Uuid,
) -> Result<Vec<Delivery>, EndpointError> {
    let rows = sqlx::query(
        "/* tenancy: worker table keyed by an endpoint the caller's tenant transaction returned */ \
         SELECT id, outbox_id, event_type, attempts, last_status, last_error, created_at, next_attempt_at, \
                delivered_at, given_up_at \
         FROM webhook_deliveries WHERE endpoint_id = $1 ORDER BY id DESC LIMIT 100",
    )
    .bind(endpoint)
    .fetch_all(&mut *sys)
    .await?;
    rows.iter()
        .map(|r| -> Result<Delivery, sqlx::Error> {
            let delivered_at: Option<OffsetDateTime> = r.try_get("delivered_at")?;
            let given_up: Option<OffsetDateTime> = r.try_get("given_up_at")?;
            let attempts: i32 = r.try_get("attempts")?;
            let state = if delivered_at.is_some() {
                "delivered"
            } else if given_up.is_some() {
                "given_up"
            } else if attempts > 0 {
                "retrying"
            } else {
                "pending"
            };
            Ok(Delivery {
                id: r.try_get("id")?,
                event_id: r.try_get("outbox_id")?,
                event_type: r.try_get("event_type")?,
                attempts,
                last_status: r.try_get("last_status")?,
                last_error: r.try_get("last_error")?,
                state: state.to_owned(),
                created_at: r.try_get("created_at")?,
                next_attempt_at: if state == "delivered" || state == "given_up" {
                    None
                } else {
                    r.try_get("next_attempt_at")?
                },
                delivered_at,
            })
        })
        .collect::<Result<_, _>>()
        .map_err(Into::into)
}
