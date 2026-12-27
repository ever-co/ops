// SPDX-License-Identifier: Apache-2.0
//! Ever One's events in (api-spec §8A, provisioning-spec §2A.4, inference-gateway-spec §3.2).
//!
//! Ever One delivers each event at least once, two ways: **pushed** to `POST /internal/platform-events` (the `api`
//! role, cluster only: Ever One's service token **and** its Ed25519 signature over the body) and readable by cursor —
//! the worker **pulls** `GET /v1/events?after=` and `GET /control/v1/events?after=` over Ever Ops's caller mTLS
//! ([`pull`]). Both paths call [`store`]:
//!
//! - the event must belong to the tenant it names: `tenant_id` is an Ever Ops provider, the instance (and the machine,
//!   when Ever Ops mirrors it) belongs to that provider and the client to the instance's org — anything else is
//!   refused (nothing is stored: one tenant's event never touches another's rows);
//! - it lands once in `webhook_inbox` (source `ever_one`, keyed `ever_one:<event id>`, so a push and a pull of the
//!   same event, or a redelivery, store it once) with the job `platform.handle_event`.
//!
//! [`handle`] applies the events **in order per instance** (else per machine, else per tenant): under an advisory lock
//! on that reference, every pending event of it is applied in `(at, id)` order, each in its own savepoint, and
//! acknowledged in the same transaction. An event that must wait (its machine not mirrored yet, Ever One's machine view
//! not read yet) or fails stops the reference there and the job retries; after [`GIVE_UP_ATTEMPTS`] it is acknowledged
//! with its reason and a needs-a-look item, so one event never blocks the others for good. Every write that an older
//! event could overwrite is guarded by the event's time (`at`): the machine mirror's state, the certificate serial, the
//! verified export — a late event never rolls a newer fact back. What each event does is [`apply`]'s table.

use std::collections::{BTreeMap, BTreeSet};

use ever_ops_platform_api::{Event, EventStream, MachineView, PlatformError, Provisioner};
use serde_json::{Value, json};
use sqlx::{Acquire, PgConnection, PgPool, Row};
use time::{Duration, OffsetDateTime};
use uuid::Uuid;

use crate::provision::JobError;

/// The worker job that applies a stored event.
pub const JOB_HANDLE: &str = "platform.handle_event";

/// The largest pushed event (bytes).
pub const MAX_EVENT_BYTES: usize = 64 * 1024;

/// Pages read per stream per pull (100 events a page at Ever One).
pub const PULL_PAGES: usize = 10;

/// Job attempts after which an event that keeps waiting or failing is acknowledged with its reason and an item
/// (about seven hours of the queue's backoff).
pub const GIVE_UP_ATTEMPTS: i32 = 12;

/// How far ahead of Ever Ops's clock an event's `at` is believed (a later `at` counts as now + this).
const FUTURE_SKEW: Duration = Duration::minutes(5);

/// Why an event is refused before it is stored.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Refusal {
    /// Not an event of the contract (`field`, why).
    #[error("{0}: {1}")]
    Invalid(&'static str, String),
    /// It names a tenant, instance, machine or client that do not belong together (why).
    #[error("tenant mismatch: {0}")]
    TenantMismatch(String),
}

/// Failures of [`store`].
#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    /// Refused (nothing stored).
    #[error(transparent)]
    Refused(#[from] Refusal),
    /// Database failure.
    #[error(transparent)]
    Db(#[from] sqlx::Error),
}

/// A short printable token (`id`, `type`, ids): 1–`max` characters, no control character.
fn token(field: &'static str, s: &str, max: usize) -> Result<(), Refusal> {
    if s.is_empty() || s.chars().count() > max || s.chars().any(char::is_control) {
        return Err(Refusal::Invalid(
            field,
            format!("must be 1–{max} printable characters"),
        ));
    }
    Ok(())
}

/// The contract's shape rules Ever Ops relies on.
///
/// # Errors
/// The first rule the event breaks.
pub fn check(e: &Event) -> Result<(), Refusal> {
    token("id", &e.id, 128)?;
    token("type", &e.kind, 64)?;
    let well_formed = e.kind.split('.').count() >= 2
        && e.kind.split('.').all(|p| {
            !p.is_empty()
                && p.bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
        });
    if !well_formed {
        return Err(Refusal::Invalid(
            "type",
            "must look like `machine.running`".to_owned(),
        ));
    }
    token("tenant_id", &e.tenant_id, 64)?;
    for (field, v) in [
        ("machine_id", &e.machine_id),
        ("instance_id", &e.instance_id),
        ("client_id", &e.client_id),
        ("target_id", &e.target_id),
        ("pjob_id", &e.pjob_id),
        ("batch_id", &e.batch_id),
    ] {
        if let Some(v) = v {
            token(field, v, 128)?;
        }
    }
    if !(e.data.is_object() || e.data.is_null()) {
        return Err(Refusal::Invalid("data", "must be an object".to_owned()));
    }
    if e.labels.len() > 32 {
        return Err(Refusal::Invalid("labels", "at most 32".to_owned()));
    }
    Ok(())
}

/// Replaces NUL (which Postgres refuses in `jsonb` and `text`) in every string of a JSON value, keys included.
fn without_nul(v: &mut Value) {
    const FFFD: &str = "\u{fffd}";
    match v {
        Value::String(s) if s.contains('\0') => *s = s.replace('\0', FFFD),
        Value::Array(a) => a.iter_mut().for_each(without_nul),
        Value::Object(o) => {
            let entries: Vec<(String, Value)> = std::mem::take(o).into_iter().collect();
            for (k, mut x) in entries {
                without_nul(&mut x);
                o.insert(k.replace('\0', FFFD), x);
            }
        }
        _ => {}
    }
}

/// The event as stored: NUL-free.
#[must_use]
pub fn sanitized(e: &Event) -> Event {
    let mut e = e.clone();
    without_nul(&mut e.data);
    e.labels = e
        .labels
        .into_iter()
        .map(|(k, v)| {
            (
                k.replace('\0', "\u{fffd}"),
                v.map(|v| v.replace('\0', "\u{fffd}")),
            )
        })
        .collect();
    e
}

/// Where an event is applied in order: its instance, else its machine, else its tenant.
#[must_use]
pub fn reference_of(e: &Event) -> String {
    e.instance_id.as_ref().map_or_else(
        || {
            e.machine_id.as_ref().map_or_else(
                || format!("tenant:{}", e.tenant_id),
                |m| format!("machine:{m}"),
            )
        },
        |i| format!("instance:{i}"),
    )
}

/// The mirror row of a machine and the instance it is linked to (with that instance's provider and org).
async fn mirror_of(
    conn: &mut PgConnection,
    machine: &str,
) -> Result<Option<(Uuid, Option<(Uuid, Uuid, Uuid)>)>, sqlx::Error> {
    let row = sqlx::query(
        "/* tenancy: the machine's owning instance is compared with the event's tenant by the caller */ \
         SELECT m.id, i.id AS instance_id, i.provider_id, i.org_id FROM machines m \
         LEFT JOIN agent_instances i ON i.machine_id = m.id WHERE m.platform_machine_id = $1",
    )
    .bind(machine)
    .fetch_optional(&mut *conn)
    .await?;
    row.map(|r| -> Result<_, sqlx::Error> {
        let instance: Option<Uuid> = r.try_get("instance_id")?;
        let owner = match instance {
            Some(i) => Some((i, r.try_get("provider_id")?, r.try_get("org_id")?)),
            None => None,
        };
        Ok((r.try_get("id")?, owner))
    })
    .transpose()
}

/// Checks that the event's tenant, instance, machine and client belong together. Returns the provider.
async fn tenancy(conn: &mut PgConnection, e: &Event) -> Result<Uuid, StoreError> {
    let mismatch = |why: &str| StoreError::Refused(Refusal::TenantMismatch(why.to_owned()));
    let tenant: Uuid = e
        .tenant_id
        .parse()
        .map_err(|_| mismatch("tenant_id is not an Ever Ops provider"))?;
    let known: bool = sqlx::query_scalar(
        "/* tenancy: Ever One's event names its tenant; resolving it is the check */ \
         SELECT EXISTS (SELECT 1 FROM providers WHERE id = $1)",
    )
    .bind(tenant)
    .fetch_one(&mut *conn)
    .await?;
    if !known {
        return Err(mismatch("tenant_id is not an Ever Ops provider"));
    }
    let mut customer: Option<Uuid> = None;
    let mut instance: Option<Uuid> = None;
    if let Some(i) = &e.instance_id {
        let id: Uuid = i
            .parse()
            .map_err(|_| mismatch("instance_id is not an Ever Ops instance"))?;
        let org: Option<Uuid> = sqlx::query_scalar(
            "SELECT org_id FROM agent_instances WHERE id = $1 AND provider_id = $2",
        )
        .bind(id)
        .bind(tenant)
        .fetch_optional(&mut *conn)
        .await?;
        let Some(org) = org else {
            return Err(mismatch(
                "the instance is not one of this tenant's instances",
            ));
        };
        customer = Some(org);
        instance = Some(id);
    }
    if let Some(m) = &e.machine_id
        && let Some((_, Some((owner, provider, org)))) = mirror_of(conn, m).await?
    {
        // a machine Ever Ops mirrors belongs to the instance it is linked to: the tenant's, and the event's instance
        if provider != tenant {
            return Err(mismatch("the machine is another tenant's"));
        }
        if instance.is_some_and(|i| i != owner) {
            return Err(mismatch("the machine belongs to another instance"));
        }
        customer = customer.or(Some(org));
    }
    if let (Some(c), Some(org)) = (&e.client_id, customer)
        && c.parse::<Uuid>().ok() != Some(org)
    {
        return Err(mismatch("client_id is not the instance's customer"));
    }
    Ok(tenant)
}

/// Stores one event (its tenancy checked, NUL removed) with its handling job. Returns whether it is new: a
/// redelivery, a replay or the same event from the other path stores nothing.
///
/// # Errors
/// A refusal (nothing stored) or a database failure.
pub async fn store(conn: &mut PgConnection, e: &Event) -> Result<bool, StoreError> {
    check(e)?;
    let e = sanitized(e);
    let provider = tenancy(conn, &e).await?;
    let raw = serde_json::to_value(&e).unwrap_or(Value::Null);
    let inbox: Option<i64> = sqlx::query_scalar(
        "INSERT INTO webhook_inbox (source, provider_id, source_event, event_type, reference, occurred_at, \
           signature_ok, raw) \
         VALUES ('ever_one', $1, 'ever_one:' || $2, $3, $4, $5, true, $6) \
         ON CONFLICT (source_event) DO NOTHING RETURNING id",
    )
    .bind(provider)
    .bind(&e.id)
    .bind(&e.kind)
    .bind(reference_of(&e))
    .bind(e.at)
    .bind(&raw)
    .fetch_optional(&mut *conn)
    .await?;
    if let Some(id) = inbox {
        sqlx::query(
            "INSERT INTO ops_job (kind, payload) VALUES ($1, jsonb_build_object('inbox', $2::bigint))",
        )
        .bind(JOB_HANDLE)
        .bind(id)
        .execute(&mut *conn)
        .await?;
    }
    Ok(inbox.is_some())
}

/// How one stream's pull went.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PullOutcome {
    /// Read to the end (or [`PULL_PAGES`] pages); new events stored.
    Ok(usize),
    /// Another worker holds this stream.
    Busy,
    /// Ever One refused the stored cursor: it was dropped and the stream is read from the start (stored events
    /// dedupe), new events stored.
    Reset(usize),
    /// Ever One unreachable or the database failed (the next pull resumes from the stored cursor).
    Failed(String),
}

impl PullOutcome {
    /// The outcome's name (`ever_ops_ever_one_event_pulls_total{outcome}`).
    #[must_use]
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::Ok(_) => "ok",
            Self::Busy => "busy",
            Self::Reset(_) => "reset",
            Self::Failed(_) => "failed",
        }
    }
}

/// Stores one page; a database failure on one event does not lose the others or hold the cursor: the event is
/// recorded as a failed inbox row (acknowledged, `last_error`) and the cursor moves on.
async fn store_page(
    conn: &mut PgConnection,
    stream: EventStream,
    events: &[Event],
) -> Result<usize, sqlx::Error> {
    let mut new = 0;
    for e in events {
        let mut sp = conn.begin().await?;
        match store(&mut sp, e).await {
            Ok(stored) => {
                sp.commit().await?;
                new += usize::from(stored);
            }
            Err(StoreError::Refused(why)) => {
                sp.rollback().await?;
                tracing::warn!(stream = stream.as_str(), event = %e.id, kind = %e.kind, %why, "Ever One event skipped");
            }
            Err(StoreError::Db(err)) => {
                sp.rollback().await?;
                tracing::error!(stream = stream.as_str(), event = %e.id, kind = %e.kind, error = %err,
                                "Ever One event could not be stored; recorded as failed");
                let mut sp = conn.begin().await?;
                let failed = sqlx::query(
                    "INSERT INTO webhook_inbox (source, source_event, event_type, reference, occurred_at, signature_ok, \
                       raw, acknowledged_at, last_error) \
                     VALUES ('ever_one', 'ever_one:' || $1, $2, 'failed', now(), true, $3, now(), $4) \
                     ON CONFLICT (source_event) DO NOTHING",
                )
                .bind(e.id.replace('\0', ""))
                .bind(e.kind.replace('\0', ""))
                .bind(json!({ "id": e.id.replace('\0', ""), "type": e.kind.replace('\0', ""), "unstored": true }))
                .bind(err.to_string().chars().take(500).collect::<String>())
                .execute(&mut *sp)
                .await;
                match failed {
                    Ok(_) => sp.commit().await?,
                    Err(_) => sp.rollback().await?,
                }
            }
        }
    }
    Ok(new)
}

/// Whether a refusal is about the cursor we sent (Ever One's `400` / `422`).
fn cursor_refused(e: &PlatformError) -> bool {
    matches!(
        e,
        PlatformError::Refused {
            status: 400 | 410 | 422,
            ..
        }
    )
}

async fn pull_stream(sys: &PgPool, platform: &dyn Provisioner, stream: EventStream) -> PullOutcome {
    let mut lock = match sys.acquire().await {
        Ok(c) => c,
        Err(e) => return PullOutcome::Failed(format!("database: {e}")),
    };
    let key = format!("ever_one_pull:{}", stream.as_str());
    let held: Result<bool, sqlx::Error> =
        sqlx::query_scalar("SELECT pg_try_advisory_lock(hashtext($1))")
            .bind(&key)
            .fetch_one(&mut *lock)
            .await;
    match held {
        Ok(true) => {}
        Ok(false) => return PullOutcome::Busy,
        Err(e) => return PullOutcome::Failed(format!("database: {e}")),
    }
    let outcome = pull_pages(sys, platform, stream).await;
    let _ = sqlx::query("SELECT pg_advisory_unlock(hashtext($1))")
        .bind(&key)
        .execute(&mut *lock)
        .await;
    outcome
}

async fn pull_pages(sys: &PgPool, platform: &dyn Provisioner, stream: EventStream) -> PullOutcome {
    let mut new = 0;
    let mut reset = false;
    for _ in 0..PULL_PAGES {
        let cursor: Option<String> =
            match sqlx::query_scalar("SELECT cursor FROM ever_one_event_cursors WHERE stream = $1")
                .bind(stream.as_str())
                .fetch_optional(sys)
                .await
            {
                Ok(c) => c,
                Err(e) => return PullOutcome::Failed(format!("database: {e}")),
            };
        let page = match platform.events(stream, cursor.as_deref()).await {
            Ok(p) => p,
            Err(e) if cursor.is_some() && !reset && cursor_refused(&e) => {
                tracing::warn!(stream = stream.as_str(), error = %e, "Ever One refused the stored cursor; reading from the start");
                if let Err(e) = sqlx::query("DELETE FROM ever_one_event_cursors WHERE stream = $1")
                    .bind(stream.as_str())
                    .execute(sys)
                    .await
                {
                    return PullOutcome::Failed(format!("database: {e}"));
                }
                reset = true;
                continue;
            }
            Err(e) => return PullOutcome::Failed(format!("Ever One: {e}")),
        };
        let stored = async {
            let mut tx = sys.begin().await?;
            let n = store_page(&mut tx, stream, &page.events).await?;
            if !page.cursor.is_empty() && cursor.as_deref() != Some(page.cursor.as_str()) {
                sqlx::query(
                    "INSERT INTO ever_one_event_cursors (stream, cursor) VALUES ($1, $2) \
                     ON CONFLICT (stream) DO UPDATE SET cursor = EXCLUDED.cursor, pulled_at = now()",
                )
                .bind(stream.as_str())
                .bind(&page.cursor)
                .execute(&mut *tx)
                .await?;
            }
            tx.commit().await?;
            Ok::<usize, sqlx::Error>(n)
        }
        .await;
        match stored {
            Ok(n) => new += n,
            Err(e) => return PullOutcome::Failed(format!("database: {e}")),
        }
        if page.events.is_empty() {
            break;
        }
    }
    if reset {
        PullOutcome::Reset(new)
    } else {
        PullOutcome::Ok(new)
    }
}

/// Pulls each stream from its cursor (at most [`PULL_PAGES`] pages each), independently: one stream's failure never
/// holds the other. Only one worker pulls a stream at a time.
pub async fn pull(sys: &PgPool, platform: &dyn Provisioner) -> Vec<(EventStream, PullOutcome)> {
    let mut out = Vec::new();
    for stream in EventStream::ALL {
        out.push((stream, pull_stream(sys, platform, stream).await));
    }
    out
}

/// The instance an event concerns.
struct Target {
    instance: Uuid,
    org: Uuid,
    provider: Uuid,
    engagement: Uuid,
    state: String,
    managed: bool,
    machine_row: Option<Uuid>,
}

async fn target_of(conn: &mut PgConnection, e: &Event) -> Result<Option<Target>, sqlx::Error> {
    let by_instance = e
        .instance_id
        .as_deref()
        .and_then(|i| i.parse::<Uuid>().ok());
    let row = sqlx::query(
        "/* tenancy: the event's tenancy was checked when it was stored and is checked again by the caller */ \
         SELECT i.id, i.org_id, i.provider_id, i.engagement_id, i.state::text AS state, i.managed, i.machine_id \
         FROM agent_instances i LEFT JOIN machines m ON m.id = i.machine_id \
         WHERE ($1::uuid IS NOT NULL AND i.id = $1) \
            OR ($1::uuid IS NULL AND $2::text IS NOT NULL AND m.platform_machine_id = $2) \
         LIMIT 1 FOR UPDATE OF i",
    )
    .bind(by_instance)
    .bind(e.machine_id.as_deref())
    .fetch_optional(&mut *conn)
    .await?;
    row.map(|r| -> Result<Target, sqlx::Error> {
        Ok(Target {
            instance: r.try_get("id")?,
            org: r.try_get("org_id")?,
            provider: r.try_get("provider_id")?,
            engagement: r.try_get("engagement_id")?,
            state: r.try_get("state")?,
            managed: r.try_get("managed")?,
            machine_row: r.try_get("machine_id")?,
        })
    })
    .transpose()
}

/// Moves the instance from one of `from` to `to` with its transition row and its events. Returns whether it moved.
async fn move_instance(
    conn: &mut PgConnection,
    t: &Target,
    from: &[&str],
    to: &str,
    reason: Option<&str>,
) -> Result<bool, sqlx::Error> {
    if !from.contains(&t.state.as_str()) {
        return Ok(false);
    }
    let moved = sqlx::query(
        "UPDATE agent_instances SET state = $3::instance_state, state_reason = $4::meter_reason \
         WHERE id = $1 AND provider_id = $2 AND state::text = $5",
    )
    .bind(t.instance)
    .bind(t.provider)
    .bind(to)
    .bind(reason)
    .bind(&t.state)
    .execute(&mut *conn)
    .await?
    .rows_affected();
    if moved == 0 {
        return Ok(false);
    }
    sqlx::query(
        "INSERT INTO instance_state_transitions (instance_id, org_id, provider_id, from_state, to_state, reason, actor) \
         VALUES ($1, $2, $3, $4::instance_state, $5::instance_state, $6::meter_reason, 'platform')",
    )
    .bind(t.instance)
    .bind(t.org)
    .bind(t.provider)
    .bind(&t.state)
    .bind(to)
    .bind(reason)
    .execute(&mut *conn)
    .await?;
    let data = json!({ "instance_id": t.instance, "engagement_id": t.engagement, "state": to, "by": "platform" });
    ever_ops_db::events::webhook(
        conn,
        ever_ops_db::events::WebhookOwner::Org(t.org),
        Some(t.provider),
        "instance.state_changed",
        &data,
    )
    .await?;
    ever_ops_db::events::emit(
        conn,
        &format!("org:{}:instances", t.org),
        "instance.state",
        &data,
    )
    .await?;
    ever_ops_db::events::emit(
        conn,
        &format!("provider:{}", t.provider),
        "instance.state",
        &data,
    )
    .await?;
    Ok(true)
}

/// A needs-a-look item for a provider — about one of its instances, or (without one) the provider itself; operated
/// instances' items reach its operators, automated ones' its admins (the console filters by `managed`) — once per
/// open `kind`.
#[allow(clippy::too_many_arguments)]
async fn needs_a_look(
    conn: &mut PgConnection,
    provider: Uuid,
    t: Option<&Target>,
    kind: &str,
    severity: &str,
    title: &str,
    payload: &Value,
    event_id: &str,
) -> Result<(), sqlx::Error> {
    let priority = match severity {
        "critical" => "P1",
        "warn" => "P2",
        _ => "P3",
    };
    sqlx::query(
        "INSERT INTO needs_a_look_items (provider_id, kind, dedupe_key, engagement_id, org_id, instance_id, priority, \
           severity, title, payload, source_event_id) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11) \
         ON CONFLICT (provider_id, dedupe_key) \
           WHERE state IN ('open','in_progress','pending_cosign','waiting_client','snoozed') \
         DO UPDATE SET last_seen_at = now(), payload = EXCLUDED.payload",
    )
    .bind(provider)
    .bind(kind)
    .bind(format!(
        "{kind}:{}",
        t.map_or_else(|| event_id.to_owned(), |t| t.instance.to_string())
    ))
    .bind(t.map(|t| t.engagement))
    .bind(t.map(|t| t.org))
    .bind(t.map(|t| t.instance))
    .bind(priority)
    .bind(severity)
    .bind(title)
    .bind(payload)
    .bind(event_id)
    .execute(conn)
    .await?;
    Ok(())
}

fn text(data: &Value, key: &str) -> Option<String> {
    data.get(key)
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty() && s.len() <= 256)
        .map(ToOwned::to_owned)
}

/// Normalises a certificate serial (lowercase hex, no separators, no leading zeros) — the instance role compares it
/// the same way.
#[must_use]
pub fn normalize_serial(s: &str) -> Option<String> {
    let hex: String = s
        .chars()
        .filter(char::is_ascii_hexdigit)
        .collect::<String>()
        .to_ascii_lowercase();
    if hex.is_empty() || s.chars().any(|c| !(c.is_ascii_hexdigit() || c == ':')) {
        return None;
    }
    let t = hex.trim_start_matches('0');
    Some(if t.is_empty() {
        "0".to_owned()
    } else {
        t.to_owned()
    })
}

/// The event's time as believed: Ever One's `at`, but never later than now + [`FUTURE_SKEW`].
fn believed_at(e: &Event) -> OffsetDateTime {
    e.at.min(OffsetDateTime::now_utc() + FUTURE_SKEW)
}

/// The mirror's state, unless a newer event already set it.
async fn machine_state(
    conn: &mut PgConnection,
    mirror: Uuid,
    at: OffsetDateTime,
    state: &str,
    detail: Option<&Value>,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "UPDATE machines SET state = $2, last_event_at = $3, state_detail = coalesce($4, state_detail), \
           destroyed_at = CASE WHEN $2 = 'deleted' THEN coalesce(destroyed_at, $3) ELSE destroyed_at END \
         WHERE id = $1 AND (last_event_at IS NULL OR last_event_at <= $3)",
    )
    .bind(mirror)
    .bind(state)
    .bind(at)
    .bind(detail)
    .execute(conn)
    .await?;
    Ok(())
}

/// What applying one event did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// Applied (or deliberately not): acknowledge it with this outcome.
    Done(&'static str),
    /// Not yet (the machine is not mirrored yet, a view is missing): stop here and retry.
    Wait(&'static str),
}

/// The mirror state an event reports, if any.
fn mirror_state_of(kind: &str) -> Option<&'static str> {
    match kind {
        "machine.creating" => Some("creating"),
        "machine.running" | "machine.started" | "machine.ready" => Some("running"),
        "machine.stopped" => Some("stopped"),
        "machine.hibernated" => Some("hibernated"),
        "machine.failed" => Some("failed"),
        "machine.unhealthy" => Some("unhealthy"),
        "machine.quarantined" => Some("quarantined"),
        "machine.destroyed" => Some("deleted"),
        _ => None,
    }
}

/// Live states an instance leaves when its machine is destroyed.
const LIVE: [&str; 9] = [
    "requested",
    "provisioning",
    "enrolling",
    "ready",
    "working",
    "waiting",
    "paused",
    "suspended",
    "failed",
];

/// Applies one event.
///
/// | Event | Effect |
/// |---|---|
/// | `machine.*` of a machine that is **not** the instance's current one (an old machine, a new one before its cutover) | the mirror only — never the instance |
/// | `machine.*` of a machine not mirrored yet while the instance is being provisioned | waits for the provisioning job to mirror it |
/// | `machine.creating` / `.running` / `.started` / `.ready` / `.stopped` / `.hibernated` | the mirror's state; `running` keeps the server id and address (the enrollment binding) |
/// | `machine.identity_issued` | the instance's certificate serial (from Ever One's machine view, else the event) — the instance role accepts only that certificate; `provisioning` → `enrolling` |
/// | `machine.failed` | mirror `failed`; an instance being set up → `failed` + needs-a-look `provision_failed`, a live one an item `machine_failed` |
/// | `machine.unhealthy` / `.quarantined` / `.image_drift` | the mirror's state and a needs-a-look item |
/// | `machine.resumed` | the instance's machine becomes the new one (mirrored from Ever One's view; a re-enroll follows) |
/// | `machine.destroyed` | mirror `deleted`; the instance → `archiving` |
/// | `export.verified` / `export.failed` | the verified export on the instance (the newest wins) / a critical item |
/// | `wipe.completed` | the instance → `destroyed`, only with an export verified after it last worked; else a critical item |
/// | `budget.hard`, `spend_cap.reached`, `usage.anomaly`, `budget.soft` | a needs-a-look item for the instance's provider (never the buyer) |
/// | anything else (`batch.*`, `quota.warning`, `target.*`, `cost.statement_closed`, `kill.*`, …) | recorded for later use |
///
/// # Errors
/// Database failures (the caller rolls the event's savepoint back).
#[allow(
    clippy::too_many_lines,
    reason = "one table of event types, in the order of the contract"
)]
pub async fn apply(
    conn: &mut PgConnection,
    e: &Event,
    view: Option<&MachineView>,
) -> Result<Step, sqlx::Error> {
    let kind = e.kind.as_str();
    let at = believed_at(e);
    let data = if e.data.is_null() {
        json!({})
    } else {
        e.data.clone()
    };
    let tenant = e.tenant_id.parse::<Uuid>().ok();
    let t = target_of(conn, e).await?;
    if let Some(t) = &t
        && Some(t.provider) != tenant
    {
        return Ok(Step::Done("tenant_mismatch"));
    }
    // the machine the event names, its mirror, and whether it is the instance's current machine
    let mirror = match &e.machine_id {
        Some(m) => mirror_of(conn, m).await?,
        None => None,
    };
    if let Some((_, Some((_, provider, _)))) = mirror
        && Some(provider) != tenant
    {
        return Ok(Step::Done("tenant_mismatch"));
    }
    if kind == "machine.resumed" {
        let Some(t) = t else {
            return Ok(Step::Done("unknown_instance"));
        };
        if let Some((_, Some((owner, _, _)))) = mirror
            && owner != t.instance
        {
            return Ok(Step::Done("machine_taken"));
        }
        let Some(v) = view.filter(|v| Some(&v.machine_id) == e.machine_id.as_ref()) else {
            return Ok(Step::Done("no_view"));
        };
        let row = mirror_from_view(conn, v, at).await?;
        if Some(row) != t.machine_row {
            sqlx::query(
                "UPDATE agent_instances SET machine_id = $3 WHERE id = $1 AND provider_id = $2",
            )
            .bind(t.instance)
            .bind(t.provider)
            .bind(row)
            .execute(&mut *conn)
            .await?;
        }
        return Ok(Step::Done("applied"));
    }
    if kind.starts_with("machine.") && e.machine_id.is_some() {
        let current = match (&mirror, &t) {
            (Some((row, _)), Some(t)) => t.machine_row == Some(*row),
            (None, Some(t)) => {
                if t.machine_row.is_none()
                    && matches!(t.state.as_str(), "requested" | "provisioning")
                {
                    return Ok(Step::Wait("machine_not_mirrored"));
                }
                false
            }
            (_, None) => false,
        };
        if let (Some((row, _)), Some(state)) = (&mirror, mirror_state_of(kind)) {
            let detail = matches!(
                kind,
                "machine.failed"
                    | "machine.unhealthy"
                    | "machine.quarantined"
                    | "machine.destroyed"
            )
            .then_some(&data);
            machine_state(conn, *row, at, state, detail).await?;
            if kind == "machine.running" {
                sqlx::query(
                    "UPDATE machines SET provider_server_id = coalesce($2, provider_server_id), \
                       ipv4 = coalesce($3::inet, ipv4) WHERE id = $1",
                )
                .bind(row)
                .bind(text(&data, "provider_server_id"))
                .bind(text(&data, "ipv4").filter(|ip| ip.parse::<std::net::Ipv4Addr>().is_ok()))
                .execute(&mut *conn)
                .await?;
            }
        }
        let Some(t) = t.filter(|_| current) else {
            return Ok(Step::Done(if mirror.is_some() {
                "not_current_machine"
            } else {
                "unmirrored_machine"
            }));
        };
        return apply_to_instance(conn, e, &t, at, &data, view).await;
    }
    let Some(t) = t else {
        return Ok(Step::Done(match kind.split('.').next() {
            Some("machine" | "export" | "wipe" | "budget" | "spend_cap" | "usage") => {
                "unknown_instance"
            }
            _ => "recorded",
        }));
    };
    apply_to_instance(conn, e, &t, at, &data, view).await
}

/// Mirrors a machine from Ever One's view (a resumed machine): a `backend_ref` some other row already holds falls back
/// to Ever One's machine id, which is unique.
async fn mirror_from_view(
    conn: &mut PgConnection,
    v: &MachineView,
    at: OffsetDateTime,
) -> Result<Uuid, sqlx::Error> {
    let backend = crate::provision::backend_of(&v.backend);
    for backend_ref in [
        v.provider_server_id
            .clone()
            .unwrap_or_else(|| v.machine_id.clone()),
        v.machine_id.clone(),
    ] {
        let row: Option<Uuid> = sqlx::query_scalar(
            "INSERT INTO machines (platform_machine_id, backend, backend_ref, region, server_type, image, isolation, \
               state, last_event_at, provider_server_id) \
             VALUES ($1, $2::machine_backend, $3, $4, $5, $6, $7, 'running', $8, $9) \
             ON CONFLICT DO NOTHING RETURNING id",
        )
        .bind(&v.machine_id)
        .bind(backend)
        .bind(&backend_ref)
        .bind(v.location.clone().unwrap_or_else(|| v.target_id.clone()))
        .bind(v.size_name.clone().unwrap_or_else(|| "unknown".to_owned()))
        .bind(v.image_version.clone().unwrap_or_else(|| "pending".to_owned()))
        .bind(v.isolation.as_str())
        .bind(at)
        .bind(v.provider_server_id.clone())
        .fetch_optional(&mut *conn)
        .await?;
        if let Some(row) = row {
            return Ok(row);
        }
        let existing: Option<Uuid> =
            sqlx::query_scalar("SELECT id FROM machines WHERE platform_machine_id = $1")
                .bind(&v.machine_id)
                .fetch_optional(&mut *conn)
                .await?;
        if let Some(row) = existing {
            return Ok(row);
        }
    }
    Err(sqlx::Error::Protocol(format!(
        "machine {} cannot be mirrored: its backend reference is taken",
        v.machine_id
    )))
}

#[allow(clippy::too_many_lines, reason = "one arm per event type")]
async fn apply_to_instance(
    conn: &mut PgConnection,
    e: &Event,
    t: &Target,
    at: OffsetDateTime,
    data: &Value,
    view: Option<&MachineView>,
) -> Result<Step, sqlx::Error> {
    match e.kind.as_str() {
        "machine.identity_issued" => {
            let from_view = view.filter(|v| Some(&v.machine_id) == e.machine_id.as_ref());
            let serial = from_view
                .and_then(|v| v.identity.serial.clone())
                .or_else(|| text(data, "serial"))
                .and_then(|s| normalize_serial(&s));
            let Some(serial) = serial else {
                return Ok(Step::Wait("serial_unknown"));
            };
            let expires: Option<OffsetDateTime> =
                from_view.and_then(|v| v.identity.expires_at).or_else(|| {
                    data.get("expires_at")
                        .and_then(Value::as_str)
                        .and_then(|s| {
                            OffsetDateTime::parse(s, &time::format_description::well_known::Rfc3339)
                                .ok()
                        })
                });
            sqlx::query(
                "UPDATE agent_instances SET cert_serial = $3, cert_expires_at = $4, cert_issued_at = $5 \
                 WHERE id = $1 AND provider_id = $2 AND (cert_issued_at IS NULL OR cert_issued_at <= $5)",
            )
            .bind(t.instance)
            .bind(t.provider)
            .bind(&serial)
            .bind(expires)
            .bind(at)
            .execute(&mut *conn)
            .await?;
            move_instance(conn, t, &["provisioning"], "enrolling", None).await?;
            Ok(Step::Done("applied"))
        }
        "machine.failed" => {
            if move_instance(
                conn,
                t,
                &["provisioning", "enrolling"],
                "failed",
                Some("provisioning"),
            )
            .await?
            {
                needs_a_look(
                    conn,
                    t.provider,
                    Some(t),
                    "provision_failed",
                    "critical",
                    "Ever One could not set up the agent's machine",
                    data,
                    &e.id,
                )
                .await?;
            } else {
                needs_a_look(
                    conn,
                    t.provider,
                    Some(t),
                    "machine_failed",
                    "warn",
                    "An Ever One job on the agent's machine failed",
                    data,
                    &e.id,
                )
                .await?;
            }
            Ok(Step::Done("applied"))
        }
        "machine.unhealthy" | "machine.quarantined" | "machine.image_drift" => {
            let (item, severity, title) = match e.kind.as_str() {
                "machine.unhealthy" => (
                    "machine_unhealthy",
                    "warn",
                    "Ever One reports the agent's machine unhealthy",
                ),
                "machine.quarantined" => (
                    "machine_quarantined",
                    "critical",
                    "Ever One quarantined the agent's machine",
                ),
                _ => (
                    "image_drift",
                    "info",
                    "The agent's machine runs an outdated image",
                ),
            };
            needs_a_look(
                conn,
                t.provider,
                Some(t),
                item,
                severity,
                title,
                data,
                &e.id,
            )
            .await?;
            Ok(Step::Done("applied"))
        }
        "machine.destroyed" => {
            move_instance(conn, t, &LIVE, "archiving", None).await?;
            Ok(Step::Done("applied"))
        }
        "machine.creating" | "machine.running" | "machine.started" | "machine.ready"
        | "machine.stopped" | "machine.hibernated" => Ok(Step::Done("applied")),
        "export.verified" => {
            let Some(export) = text(data, "export_id") else {
                return Ok(Step::Done("no_export_id"));
            };
            sqlx::query(
                "UPDATE agent_instances SET workspace_export_id = $3, workspace_export_verified_at = $4 \
                 WHERE id = $1 AND provider_id = $2 \
                   AND (workspace_export_verified_at IS NULL OR workspace_export_verified_at <= $4)",
            )
            .bind(t.instance)
            .bind(t.provider)
            .bind(&export)
            .bind(at)
            .execute(&mut *conn)
            .await?;
            Ok(Step::Done("applied"))
        }
        "export.failed" => {
            needs_a_look(
                conn,
                t.provider,
                Some(t),
                "export_failed",
                "critical",
                "Ever One could not verify the workspace export",
                data,
                &e.id,
            )
            .await?;
            Ok(Step::Done("applied"))
        }
        "wipe.completed" => {
            if t.state == "destroyed" {
                return Ok(Step::Done("applied"));
            }
            // the export must be one Ever One verified after the instance last worked
            let verified: bool = sqlx::query_scalar(
                "SELECT i.workspace_export_verified_at IS NOT NULL \
                   AND i.workspace_export_verified_at >= coalesce( \
                     (SELECT max(x.at) FROM instance_state_transitions x \
                       WHERE x.instance_id = i.id AND x.to_state IN ('ready','working','waiting')), '-infinity') \
                 FROM agent_instances i WHERE i.id = $1 AND i.provider_id = $2",
            )
            .bind(t.instance)
            .bind(t.provider)
            .fetch_one(&mut *conn)
            .await?;
            if !verified {
                needs_a_look(
                    conn,
                    t.provider,
                    Some(t),
                    "wipe_without_export",
                    "critical",
                    "Ever One wiped an instance Ever Ops holds no current verified export for",
                    data,
                    &e.id,
                )
                .await?;
                return Ok(Step::Done("no_verified_export"));
            }
            let mut from = LIVE.to_vec();
            from.push("archiving");
            move_instance(conn, t, &from, "destroyed", None).await?;
            Ok(Step::Done("applied"))
        }
        "budget.hard" | "spend_cap.reached" | "usage.anomaly" | "budget.soft" => {
            let (item, severity, title) = match (e.kind.as_str(), t.managed) {
                ("budget.hard", true) => (
                    "budget_stop",
                    "warn",
                    "The agent reached its inference budget and paused the task",
                ),
                ("budget.hard", false) => (
                    "budget_stop",
                    "warn",
                    "An automated agent reached its inference budget (provider decision)",
                ),
                ("spend_cap.reached", _) => (
                    "spend_cap_reached",
                    "warn",
                    "An inference spend cap was reached",
                ),
                ("usage.anomaly", _) => (
                    "usage_anomaly",
                    "warn",
                    "Inference use is more than twice the hourly budget",
                ),
                _ => (
                    "budget_soft",
                    "info",
                    "The agent used 80 % of its inference budget",
                ),
            };
            needs_a_look(
                conn,
                t.provider,
                Some(t),
                item,
                severity,
                title,
                data,
                &e.id,
            )
            .await?;
            Ok(Step::Done("applied"))
        }
        _ => Ok(Step::Done("recorded")),
    }
}

/// Whether applying an event needs Ever One's machine view (read before the transaction: no transaction stays open
/// across a network call). `machine.identity_issued` prefers the view (Ever One's record) and falls back on the
/// event's own serial; `machine.resumed` needs it to mirror the new machine.
fn needs_view(kind: &str) -> bool {
    matches!(kind, "machine.identity_issued" | "machine.resumed")
}

/// Records why an event could not be applied (outside its rolled-back savepoint).
async fn record_attempt(conn: &mut PgConnection, id: i64, error: &str) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE webhook_inbox SET attempts = attempts + 1, last_error = $2 WHERE id = $1")
        .bind(id)
        .bind(error.chars().take(500).collect::<String>())
        .execute(conn)
        .await?;
    Ok(())
}

async fn acknowledge(
    conn: &mut PgConnection,
    id: i64,
    outcome: Option<&str>,
) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE webhook_inbox SET acknowledged_at = now(), attempts = attempts + 1, last_error = $2 WHERE id = $1")
        .bind(id)
        .bind(outcome)
        .execute(conn)
        .await?;
    Ok(())
}

/// Applies every pending event of the reference (instance, machine or tenant) that inbox row `inbox_id` belongs to, in
/// order, and acknowledges them. Returns what the row's own event did (`done` when an earlier job applied it).
///
/// # Errors
/// Retry on database failures, Ever One unreachable for a view an event needs, and events that must wait; park when an
/// event needs Ever One's machine view and no Ever One Provisioner is configured.
#[allow(
    clippy::too_many_lines,
    reason = "the per-event loop with its stop rules, in one place"
)]
pub async fn handle(
    sys: &PgPool,
    platform: Option<&dyn Provisioner>,
    inbox_id: i64,
    attempts: i32,
) -> Result<&'static str, JobError> {
    let reference: Option<String> = sqlx::query_scalar(
        "SELECT reference FROM webhook_inbox WHERE id = $1 AND source = 'ever_one' AND acknowledged_at IS NULL",
    )
    .bind(inbox_id)
    .fetch_optional(sys)
    .await?;
    let Some(reference) = reference else {
        return Ok("done");
    };
    // Ever One's views the pending events need, read before any lock (one per machine)
    let pending: Vec<Value> = sqlx::query_scalar(
        "SELECT raw FROM webhook_inbox WHERE source = 'ever_one' AND reference = $1 AND acknowledged_at IS NULL",
    )
    .bind(&reference)
    .fetch_all(sys)
    .await?;
    let mut views: BTreeMap<String, MachineView> = BTreeMap::new();
    let mut unreadable: BTreeSet<String> = BTreeSet::new();
    if let Some(p) = platform {
        for raw in &pending {
            let (Some(kind), Some(machine)) = (
                raw.get("type").and_then(Value::as_str),
                raw.get("machine_id").and_then(Value::as_str),
            ) else {
                continue;
            };
            if !needs_view(kind) || views.contains_key(machine) || unreadable.contains(machine) {
                continue;
            }
            match p.machine(machine).await {
                Ok(v) => {
                    views.insert(machine.to_owned(), v);
                }
                Err(err) if err.retryable() => {
                    return Err(JobError::Retry(format!("Ever One machine view: {err}")));
                }
                Err(err) => {
                    tracing::warn!(%machine, error = %err, "Ever One machine view refused; applying without it");
                    unreadable.insert(machine.to_owned());
                }
            }
        }
    }
    let mut tx = sys.begin().await?;
    sqlx::query("SELECT pg_advisory_xact_lock(hashtext('ever_one:' || $1))")
        .bind(&reference)
        .execute(&mut *tx)
        .await?;
    let rows = sqlx::query(
        "SELECT id, raw FROM webhook_inbox WHERE source = 'ever_one' AND reference = $1 AND acknowledged_at IS NULL \
         ORDER BY occurred_at, raw->>'id', id FOR UPDATE",
    )
    .bind(&reference)
    .fetch_all(&mut *tx)
    .await?;
    let give_up = attempts >= GIVE_UP_ATTEMPTS;
    let mut own = "done";
    let mut stopped: Option<String> = None;
    for r in rows {
        let id: i64 = r.try_get("id")?;
        let raw: Value = r.try_get("raw")?;
        let event = match serde_json::from_value::<Event>(raw) {
            Ok(e) => e,
            Err(err) => {
                acknowledge(&mut tx, id, Some(&format!("unparseable: {err}"))).await?;
                continue;
            }
        };
        let view = event.machine_id.as_ref().and_then(|m| views.get(m));
        if needs_view(&event.kind) && view.is_none() {
            let machine = event.machine_id.clone().unwrap_or_default();
            let readable = platform.is_some() && !unreadable.contains(&machine);
            let has_serial =
                event.kind == "machine.identity_issued" && text(&event.data, "serial").is_some();
            if platform.is_none() && !has_serial {
                tx.commit().await?;
                return Err(JobError::Park(format!(
                    "{} needs Ever One's machine view and no Ever One Provisioner is configured (EVER_OPS_EVER_ONE_*)",
                    event.kind
                )));
            }
            if readable {
                // it arrived after the views were read: read it on the next attempt
                stopped = Some(format!("{}: machine view not read yet", event.kind));
                break;
            }
        }
        let mut sp = tx.begin().await?;
        let step = apply(&mut sp, &event, view).await;
        let tenant = event.tenant_id.parse::<Uuid>().ok();
        match step {
            Ok(Step::Done(outcome)) => {
                sp.commit().await?;
                acknowledge(&mut tx, id, (outcome != "applied").then_some(outcome)).await?;
                if id == inbox_id {
                    own = outcome;
                }
            }
            Ok(Step::Wait(why)) => {
                sp.rollback().await?;
                if give_up {
                    acknowledge(&mut tx, id, Some(&format!("gave_up: {why}"))).await?;
                    if let Some(p) = tenant {
                        let target = target_of(&mut tx, &event).await?;
                        needs_a_look(
                            &mut tx,
                            p,
                            target.as_ref(),
                            "platform_event_stuck",
                            "warn",
                            "An Ever One event could not be applied",
                            &json!({ "event": event.id, "type": event.kind, "why": why }),
                            &event.id,
                        )
                        .await?;
                    }
                    continue;
                }
                record_attempt(&mut tx, id, why).await?;
                stopped = Some(format!("{}: {why}", event.kind));
                break;
            }
            Err(err) => {
                sp.rollback().await?;
                let why = format!("database: {err}");
                if give_up {
                    acknowledge(&mut tx, id, Some(&format!("failed: {why}"))).await?;
                    if let Some(p) = tenant {
                        needs_a_look(
                            &mut tx,
                            p,
                            None,
                            "platform_event_failed",
                            "critical",
                            "An Ever One event failed to apply",
                            &json!({ "event": event.id, "type": event.kind }),
                            &event.id,
                        )
                        .await?;
                    }
                    continue;
                }
                record_attempt(&mut tx, id, &why).await?;
                stopped = Some(format!("{}: {why}", event.kind));
                break;
            }
        }
    }
    tx.commit().await?;
    match stopped {
        Some(why) => Err(JobError::Retry(why)),
        None => Ok(own),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(kind: &str) -> Event {
        Event {
            id: "evt-1".to_owned(),
            kind: kind.to_owned(),
            at: OffsetDateTime::UNIX_EPOCH,
            machine_id: Some("m-1".to_owned()),
            instance_id: None,
            tenant_id: "t".to_owned(),
            client_id: None,
            target_id: None,
            pjob_id: None,
            batch_id: None,
            labels: BTreeMap::new(),
            data: json!({}),
        }
    }

    #[test]
    fn shape_rules() {
        assert!(check(&event("machine.running")).is_ok());
        assert!(check(&event("export.verified")).is_ok());
        for bad in [
            "running",
            "machine.",
            ".x",
            "Machine.Running",
            "machine running",
        ] {
            assert!(check(&event(bad)).is_err(), "{bad}");
        }
        let mut e = event("machine.running");
        e.data = json!([1]);
        assert!(check(&e).is_err());
        e.data = Value::Null;
        assert!(check(&e).is_ok());
        e.id = "x\u{0}".to_owned();
        assert!(check(&e).is_err());
        e.id = "a".repeat(129);
        assert!(check(&e).is_err());
    }

    #[test]
    fn nul_never_reaches_postgres() {
        let mut e = event("machine.failed");
        e.data = json!({ "detail": "boom\u{0}", "nested": [{ "k\u{0}": "v\u{0}" }] });
        e.labels
            .insert("l\u{0}".to_owned(), Some("v\u{0}".to_owned()));
        let s = sanitized(&e);
        let text = serde_json::to_string(&s).unwrap_or_default();
        assert!(!text.contains("\\u0000"), "{text}");
        assert!(text.contains('\u{fffd}'));
    }

    #[test]
    fn references_serials_and_time() {
        let mut e = event("machine.running");
        assert_eq!(reference_of(&e), "machine:m-1");
        e.instance_id = Some("i-1".to_owned());
        assert_eq!(
            reference_of(&e),
            "instance:i-1",
            "the instance orders its machines' events"
        );
        e.instance_id = None;
        e.machine_id = None;
        assert_eq!(reference_of(&e), "tenant:t");
        assert_eq!(normalize_serial("00:0A:bc").as_deref(), Some("abc"));
        assert_eq!(normalize_serial("000").as_deref(), Some("0"));
        assert_eq!(normalize_serial("zz").as_deref(), None);
        assert_eq!(normalize_serial("0a-1b").as_deref(), None);
        assert!(needs_view("machine.identity_issued") && needs_view("machine.resumed"));
        e.at = OffsetDateTime::now_utc() + Duration::days(365);
        assert!(believed_at(&e) <= OffsetDateTime::now_utc() + FUTURE_SKEW);
        assert_eq!(mirror_state_of("machine.destroyed"), Some("deleted"));
        assert_eq!(mirror_state_of("export.verified"), None);
    }
}
