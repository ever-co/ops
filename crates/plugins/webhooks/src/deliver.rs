// SPDX-License-Identifier: Apache-2.0
//! The worker's two webhook jobs: `webhook.fan_out` (an event on an owner's webhook topic → one delivery per active
//! endpoint subscribed to it) and `webhook.deliver` (one attempt of one delivery). Both run on the system pool.
//!
//! A delivery's body is built from the outbox row, which never changes, so every attempt sends the same bytes
//! under the same `webhook-id`; only `webhook-timestamp` and the signature are new. The provider's slug replaces the
//! `provider_id` the publisher recorded. A failed attempt — no answer, a non-2xx answer, or a URL the guard refuses
//! now — schedules the next one after [`crate::RETRY_AFTER_SECS`]; after the last it gives up. A disabled endpoint's
//! pending deliveries give up at their next attempt.

use ever_ops_auth::sealed::SealKey;
use ever_ops_db::events::WebhookOwner;
use serde_json::{Map, Value, json};
use sqlx::{PgPool, Row};
use time::OffsetDateTime;
use uuid::Uuid;

use crate::{JOB_DELIVER, Net, Outgoing, RETRY_AFTER_SECS, TEST_EVENT, guard};

/// What the worker needs to deliver.
#[derive(Clone)]
pub struct DeliverySettings {
    /// The connectors key the signing secrets are sealed under.
    pub kek: SealKey,
    /// `EVER_OPS_WEBHOOKS_ALLOW_HOSTS` (self-host only; empty by default).
    pub allow_hosts: Vec<String>,
}

impl std::fmt::Debug for DeliverySettings {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DeliverySettings")
            .field("allow_hosts", &self.allow_hosts)
            .finish_non_exhaustive()
    }
}

/// How a job failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JobFailure {
    /// Try the job again later (the database).
    Retry(String),
    /// The job cannot run (a malformed payload): parked for staff.
    Park(String),
}

impl From<sqlx::Error> for JobFailure {
    fn from(e: sqlx::Error) -> Self {
        Self::Retry(e.to_string())
    }
}

/// The owner an outbox topic names (`webhooks:org:<id>`, `webhooks:provider:<id>`).
#[must_use]
pub fn owner_of_topic(topic: &str) -> Option<WebhookOwner> {
    let (kind, id) = topic.strip_prefix("webhooks:")?.split_once(':')?;
    let id = Uuid::parse_str(id).ok()?;
    match kind {
        "org" => Some(WebhookOwner::Org(id)),
        "provider" => Some(WebhookOwner::Provider(id)),
        _ => None,
    }
}

/// `webhook.fan_out {outbox}`: one delivery (and one `webhook.deliver` job) per active endpoint of the event's owner
/// subscribed to its type — or, for [`TEST_EVENT`], to the one endpoint it names. Idempotent: a delivery exists once
/// per endpoint and event. Returns how many deliveries it queued.
///
/// # Errors
/// [`JobFailure`].
pub async fn fan_out(sys: &PgPool, payload: &Value) -> Result<usize, JobFailure> {
    let outbox = payload["outbox"]
        .as_str()
        .ok_or_else(|| JobFailure::Park("payload has no outbox id".to_owned()))?;
    let Some(r) = sqlx::query("SELECT topic, event_type, data FROM ops_outbox WHERE id = $1")
        .bind(outbox)
        .fetch_optional(sys)
        .await?
    else {
        return Err(JobFailure::Park(format!("no outbox event {outbox}")));
    };
    let topic: String = r.try_get("topic")?;
    let event: String = r.try_get("event_type")?;
    let data: Value = r.try_get("data")?;
    let owner = owner_of_topic(&topic)
        .ok_or_else(|| JobFailure::Park(format!("`{topic}` is not a webhook topic")))?;
    let (org, provider) = match owner {
        WebhookOwner::Org(o) => (Some(o), None),
        WebhookOwner::Provider(p) => (None, Some(p)),
    };
    let only: Option<Uuid> = if event == TEST_EVENT {
        Some(
            data["endpoint_id"]
                .as_str()
                .and_then(|s| Uuid::parse_str(s).ok())
                .ok_or_else(|| JobFailure::Park("a test event names no endpoint".to_owned()))?,
        )
    } else {
        None
    };
    let mut tx = sys.begin().await?;
    let endpoints: Vec<Uuid> = sqlx::query_scalar(
        "SELECT id FROM webhook_endpoints WHERE status = 'active' \
           AND (org_id = $1 OR provider_id = $2) \
           AND (CASE WHEN $4::uuid IS NULL THEN $3 = ANY (events) ELSE id = $4 END) \
         ORDER BY id",
    )
    .bind(org)
    .bind(provider)
    .bind(&event)
    .bind(only)
    .fetch_all(&mut *tx)
    .await?;
    let mut queued = 0;
    for endpoint in endpoints {
        let delivery: Option<i64> = sqlx::query_scalar(
            "INSERT INTO webhook_deliveries (endpoint_id, outbox_id, event_type, next_attempt_at) \
             VALUES ($1, $2, $3, now()) ON CONFLICT (endpoint_id, outbox_id) DO NOTHING RETURNING id",
        )
        .bind(endpoint)
        .bind(outbox)
        .bind(&event)
        .fetch_optional(&mut *tx)
        .await?;
        if let Some(id) = delivery {
            sqlx::query("INSERT INTO ops_job (kind, payload) VALUES ($1, $2)")
                .bind(JOB_DELIVER)
                .bind(json!({ "delivery": id, "attempt": 0 }))
                .execute(&mut *tx)
                .await?;
            queued += 1;
        }
    }
    tx.commit().await?;
    Ok(queued)
}

/// What an attempt came to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Attempt {
    /// A 2xx answer.
    Delivered(u16),
    /// Failed; the next attempt is queued.
    Retrying {
        /// The answer's status, if there was one.
        status: Option<u16>,
        /// Why.
        error: Option<String>,
    },
    /// Failed for the last time, or the endpoint is disabled.
    GaveUp {
        /// The answer's status, if there was one.
        status: Option<u16>,
        /// Why.
        error: Option<String>,
    },
    /// Delivered or given up before (a re-run job).
    AlreadySettled,
}

/// The body every attempt of a delivery sends: `{type, timestamp, data}` with the provider's slug in `data`.
fn body(sys_slug: Option<String>, event: &str, at: OffsetDateTime, data: &Value) -> Vec<u8> {
    let mut d: Map<String, Value> = data.as_object().cloned().unwrap_or_default();
    d.remove("provider_id");
    if let Some(slug) = sys_slug {
        d.insert("provider".to_owned(), Value::String(slug));
    }
    let timestamp = at
        .format(&time::format_description::well_known::Rfc3339)
        .unwrap_or_default();
    serde_json::to_vec(&json!({ "type": event, "timestamp": timestamp, "data": d }))
        .unwrap_or_default()
}

/// Dead deliveries in a row after which an endpoint is disabled (integrations-spec §2A.4).
pub const DISABLE_AFTER_DEAD: i64 = 5;

/// `webhook.deliver {delivery, attempt}`: one attempt. A job whose attempt number is not the delivery's next one is
/// stale (a re-run after a crash, or a duplicate) and does nothing, so one delivery never runs two retry chains.
///
/// # Errors
/// [`JobFailure`] for the database or a malformed payload; a failed attempt is an [`Attempt`], not an error.
#[allow(
    clippy::too_many_lines,
    reason = "load, guard, sign, send and record one attempt in the order the spec states them"
)]
pub async fn deliver(
    sys: &PgPool,
    settings: &DeliverySettings,
    net: &dyn Net,
    payload: &Value,
) -> Result<Attempt, JobFailure> {
    let id = payload["delivery"]
        .as_i64()
        .ok_or_else(|| JobFailure::Park("payload has no delivery id".to_owned()))?;
    let Some(r) = sqlx::query(
        "/* tenancy: worker job; the delivery's endpoint carries the tenant */ \
         SELECT d.endpoint_id, d.outbox_id, d.event_type, d.attempts, d.delivered_at IS NOT NULL AS delivered, \
                d.given_up_at IS NOT NULL AS gave_up, e.url, e.status, e.secret_ciphertext, e.provider_id, \
                o.data, o.created_at AS event_at \
         FROM webhook_deliveries d JOIN webhook_endpoints e ON e.id = d.endpoint_id \
           JOIN ops_outbox o ON o.id = d.outbox_id \
         WHERE d.id = $1",
    )
    .bind(id)
    .fetch_optional(sys)
    .await?
    else {
        return Err(JobFailure::Park(format!("no delivery {id}")));
    };
    let attempts: i32 = r.try_get("attempts")?;
    let expected = payload["attempt"]
        .as_i64()
        .and_then(|a| i32::try_from(a).ok())
        .unwrap_or(attempts);
    if r.try_get::<bool, _>("delivered")?
        || r.try_get::<bool, _>("gave_up")?
        || expected != attempts
    {
        return Ok(Attempt::AlreadySettled);
    }
    let endpoint: Uuid = r.try_get("endpoint_id")?;
    let event_id: String = r.try_get("outbox_id")?;
    let event: String = r.try_get("event_type")?;
    let data: Value = r.try_get("data")?;
    let event_at: OffsetDateTime = r.try_get("event_at")?;
    if r.try_get::<String, _>("status")? != "active" {
        let error = "the endpoint is disabled";
        let recorded = record(
            sys,
            id,
            endpoint,
            attempts,
            None,
            Some(error),
            Ending::Disabled,
        )
        .await?;
        return Ok(if recorded {
            Attempt::GaveUp {
                status: None,
                error: Some(error.to_owned()),
            }
        } else {
            Attempt::AlreadySettled
        });
    }
    let url: String = r.try_get("url")?;
    let sealed: Vec<u8> = r.try_get("secret_ciphertext")?;
    // the provider's slug: the endpoint's own provider, or the one the event names
    let provider: Option<Uuid> = data["provider_id"]
        .as_str()
        .and_then(|s| Uuid::parse_str(s).ok())
        .or(r.try_get("provider_id")?);
    let slug: Option<String> = match provider {
        Some(p) => {
            sqlx::query_scalar("SELECT slug::text FROM providers WHERE id = $1")
                .bind(p)
                .fetch_optional(sys)
                .await?
        }
        None => None,
    };

    let attempt = async {
        let secret = crate::endpoints::open_secret(&settings.kek, endpoint, &sealed)
            .map_err(|e| format!("cannot open the signing secret: {e}"))?;
        let target =
            guard::check_url(&url, &settings.allow_hosts).map_err(|e| format!("refused: {e}"))?;
        let addrs = match target.literal {
            Some(ip) => vec![std::net::SocketAddr::new(ip, target.port)],
            None => net
                .resolve(&target.host, target.port)
                .await
                .map_err(|_| format!("the host does not resolve ({})", target.host))?,
        };
        let addrs = guard::check_addrs(&target, &addrs).map_err(|e| format!("refused: {e}"))?;
        let bytes = body(slug, &event, event_at, &data);
        let ts = OffsetDateTime::now_utc().unix_timestamp();
        let signature = ever_ops_evernow_api::webhook::sign(&secret, &event_id, ts, &bytes)
            .map_err(|e| format!("cannot sign: {e}"))?;
        net.post(Outgoing {
            url: &target.url,
            host: &target.host,
            addr: addrs[0],
            headers: vec![
                ("content-type", "application/json".to_owned()),
                ("webhook-id", event_id.clone()),
                ("webhook-timestamp", ts.to_string()),
                ("webhook-signature", signature),
            ],
            body: &bytes,
        })
        .await
    };
    // the lookup and the request each have their own 5 s; the whole attempt never outlives both
    let limit = std::time::Duration::from_secs(2 * crate::ATTEMPT_TIMEOUT_SECS + 1);
    let outcome: Result<u16, String> = tokio::time::timeout(limit, attempt)
        .await
        .unwrap_or_else(|_| Err("timed out".to_owned()));

    let last = usize::try_from(attempts).unwrap_or(usize::MAX) >= RETRY_AFTER_SECS.len();
    match outcome {
        Ok(status) if (200..300).contains(&status) => {
            let mut tx = sys.begin().await?;
            let done = sqlx::query(
                "UPDATE webhook_deliveries SET attempts = attempts + 1, last_attempt_at = now(), last_status = $2, \
                   last_error = NULL, delivered_at = now(), next_attempt_at = NULL \
                 WHERE id = $1 AND attempts = $3 AND delivered_at IS NULL AND given_up_at IS NULL",
            )
            .bind(id)
            .bind(i32::from(status))
            .bind(attempts)
            .execute(&mut *tx)
            .await?
            .rows_affected();
            if done == 0 {
                return Ok(Attempt::AlreadySettled);
            }
            sqlx::query(
                "/* tenancy: worker job keyed by the delivery's endpoint */ \
                 UPDATE webhook_endpoints SET consecutive_failures = 0 WHERE id = $1",
            )
            .bind(endpoint)
            .execute(&mut *tx)
            .await?;
            tx.commit().await?;
            Ok(Attempt::Delivered(status))
        }
        Ok(status) => {
            let error = format!("answered {status}");
            let ending = if last { Ending::Dead } else { Ending::Retry };
            let recorded = record(
                sys,
                id,
                endpoint,
                attempts,
                Some(status),
                Some(&error),
                ending,
            )
            .await?;
            Ok(if recorded {
                settled(last, Some(status), None)
            } else {
                Attempt::AlreadySettled
            })
        }
        Err(error) => {
            let ending = if last { Ending::Dead } else { Ending::Retry };
            let recorded = record(sys, id, endpoint, attempts, None, Some(&error), ending).await?;
            Ok(if recorded {
                settled(last, None, Some(error))
            } else {
                Attempt::AlreadySettled
            })
        }
    }
}

fn settled(last: bool, status: Option<u16>, error: Option<String>) -> Attempt {
    if last {
        Attempt::GaveUp { status, error }
    } else {
        Attempt::Retrying { status, error }
    }
}

/// How a failed attempt ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Ending {
    /// Try again after the schedule.
    Retry,
    /// The last attempt failed: the delivery is dead.
    Dead,
    /// The endpoint was disabled: give up without counting a failure.
    Disabled,
}

/// Records a failed attempt — the next one after the schedule (a new `webhook.deliver` job numbered after it), or
/// the end — only if no other run recorded this attempt first (`false` then). A dead delivery that makes
/// [`DISABLE_AFTER_DEAD`] in a row disables the endpoint.
async fn record(
    sys: &PgPool,
    id: i64,
    endpoint: Uuid,
    attempts: i32,
    status: Option<u16>,
    error: Option<&str>,
    ending: Ending,
) -> Result<bool, JobFailure> {
    let give_up = ending != Ending::Retry;
    let wait = usize::try_from(attempts)
        .ok()
        .and_then(|a| RETRY_AFTER_SECS.get(a))
        .copied()
        .unwrap_or(0);
    let mut tx = sys.begin().await?;
    let changed = sqlx::query(
        "UPDATE webhook_deliveries SET attempts = attempts + 1, last_attempt_at = now(), last_status = $2, \
           last_error = $3, \
           next_attempt_at = CASE WHEN $4 THEN NULL ELSE now() + $5 * interval '1 second' END, \
           given_up_at = CASE WHEN $4 THEN now() END \
         WHERE id = $1 AND attempts = $6 AND delivered_at IS NULL AND given_up_at IS NULL",
    )
    .bind(id)
    .bind(status.map(i32::from))
    .bind(error.map(|e| e.chars().take(500).collect::<String>()))
    .bind(give_up)
    .bind(wait)
    .bind(attempts)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    if changed == 0 {
        return Ok(false);
    }
    if ending != Ending::Disabled {
        sqlx::query(
            "/* tenancy: worker job keyed by the delivery's endpoint */ \
             UPDATE webhook_endpoints SET consecutive_failures = consecutive_failures + 1 WHERE id = $1",
        )
        .bind(endpoint)
        .execute(&mut *tx)
        .await?;
    }
    match ending {
        Ending::Retry => {
            sqlx::query(
                "INSERT INTO ops_job (kind, payload, run_at) VALUES ($1, $2, now() + $3 * interval '1 second')",
            )
            .bind(JOB_DELIVER)
            .bind(json!({ "delivery": id, "attempt": attempts + 1 }))
            .bind(wait)
            .execute(&mut *tx)
            .await?;
        }
        Ending::Dead => {
            // the endpoint's last DISABLE_AFTER_DEAD settled deliveries all dead: it is disabled
            sqlx::query(
                "/* tenancy: worker job keyed by the delivery's endpoint */ \
                 UPDATE webhook_endpoints SET status = 'disabled', disabled_at = now(), disabled_reason = 'dead_deliveries' \
                 WHERE id = $1 AND status = 'active' \
                   AND (SELECT count(*) FILTER (WHERE given_up_at IS NOT NULL) FROM ( \
                          SELECT given_up_at FROM webhook_deliveries \
                          WHERE endpoint_id = $1 AND (delivered_at IS NOT NULL OR given_up_at IS NOT NULL) \
                          ORDER BY id DESC LIMIT $2) last) >= $2",
            )
            .bind(endpoint)
            .bind(DISABLE_AFTER_DEAD)
            .execute(&mut *tx)
            .await?;
        }
        Ending::Disabled => {}
    }
    tx.commit().await?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn topics_name_their_owner() {
        let id = Uuid::new_v4();
        assert_eq!(
            owner_of_topic(&format!("webhooks:org:{id}")),
            Some(WebhookOwner::Org(id))
        );
        assert_eq!(
            owner_of_topic(&format!("webhooks:provider:{id}")),
            Some(WebhookOwner::Provider(id))
        );
        assert_eq!(owner_of_topic(&format!("org:{id}")), None);
        assert_eq!(owner_of_topic("webhooks:org:nope"), None);
        assert_eq!(owner_of_topic(&format!("webhooks:staff:{id}")), None);
    }

    #[test]
    fn the_body_carries_the_slug_not_the_id() {
        let at =
            OffsetDateTime::from_unix_timestamp(1_800_000_000).unwrap_or_else(|_| unreachable!());
        let b = body(
            Some("demo-agency".to_owned()),
            "approval.decided",
            at,
            &json!({ "approval_id": "a1", "provider_id": "p1" }),
        );
        let v: Value = serde_json::from_slice(&b).unwrap_or_default();
        assert_eq!(v["type"], "approval.decided");
        assert_eq!(v["timestamp"], "2027-01-15T08:00:00Z");
        assert_eq!(v["data"]["provider"], "demo-agency");
        assert!(v["data"].get("provider_id").is_none());
    }
}
