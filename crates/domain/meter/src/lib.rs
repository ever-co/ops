// SPDX-License-Identifier: Apache-2.0
//! Meter ingest (api-spec §7 `POST /v1/instance/meter-events`, metering spec §4, IA §9): the
//! runtime's `ever-tech.meter.v1` events, persisted append-only and idempotently.
//!
//! - an event is checked by the contract's own rules (`MeterEvent::check`) and a few of Ever Ops's
//!   storage rules (a ULID event id, UUID boot and task ids, bounded text, no NUL), then must name
//!   the **calling** instance (a certificate speaks only for itself: anything else is an
//!   `identity_mismatch` anomaly and a rejection);
//! - the idempotency key is the event id, and `(instance_id, boot_id, seq)` is unique: a replay of
//!   the same event is acknowledged again; another event on the same `(boot_id, seq)` is a
//!   `payload_conflict` anomaly and a rejection (the first one stands);
//! - every rejection of an event of this instance with a readable boot id is recorded as an anomaly
//!   carrying its `seq` (`event_rejected` for rule failures): the runtime never retries a rejected
//!   event, so its `seq` counts as settled;
//! - `acked[boot_id]` is the highest `seq` up to which **every** `seq` of that boot is settled
//!   (stored or recorded as rejected) — the runtime's spool may drop exactly that prefix, so an event
//!   that was never stored is never acknowledged by a later one (metering spec §4.1);
//! - accepted events mark the instance dirty for the fold (`meter_dirty`), which anchors
//!   `effective_at` and computes working intervals and billable minutes (not built yet); the mark uses
//!   the VM clock only clamped to the last 7 days (the VM clock is diagnostic).

use std::collections::BTreeMap;

use ever_one_instance_proto::routes::{MeterAck, MeterBatch, MeterEvent, MeterRejection};
use serde_json::{Value, json};
use sqlx::PgConnection;
use time::{Duration, OffsetDateTime};
use uuid::Uuid;

fn as_text<T: serde::Serialize>(v: &T) -> String {
    serde_json::to_value(v)
        .ok()
        .and_then(|v| v.as_str().map(ToOwned::to_owned))
        .unwrap_or_default()
}

/// A ULID: 26 characters of Crockford base32.
fn is_ulid(s: &str) -> bool {
    s.len() == 26
        && s.bytes().all(|b| {
            b.is_ascii_digit()
                || (b.is_ascii_uppercase() && !matches!(b, b'I' | b'L' | b'O' | b'U'))
        })
}

/// Ever Ops's storage rules on top of the contract's.
fn storable(e: &MeterEvent) -> Result<(), &'static str> {
    if !is_ulid(&e.event_id) {
        return Err("event_id must be a ULID");
    }
    if e.release.is_empty() || e.release.len() > 128 || e.release.contains('\0') {
        return Err("release must be 1–128 characters");
    }
    if e.instance_id.contains('\0') || e.boot_id.contains('\0') {
        return Err("identifiers must not contain NUL");
    }
    Ok(())
}

async fn anomaly(
    conn: &mut PgConnection,
    instance: Uuid,
    boot: Option<Uuid>,
    event_id: &str,
    kind: &str,
    detail: Value,
) -> Result<(), sqlx::Error> {
    // The event id is stored as given only when it is a ULID (an arbitrary string could be huge).
    let event_id = is_ulid(event_id).then_some(event_id);
    sqlx::query(
        "/* tenancy: keyed by the calling instance (machine principal) */ \
         INSERT INTO meter_anomalies (instance_id, boot_id, event_id, kind, detail) VALUES ($1, $2, $3, $4, $5)",
    )
    .bind(instance)
    .bind(boot)
    .bind(event_id)
    .bind(kind)
    .bind(detail)
    .execute(conn)
    .await?;
    Ok(())
}

/// One event's outcome.
enum Outcome {
    /// Stored now.
    Stored,
    /// Already stored (a replay).
    Replayed,
    /// Refused, with the reason, the anomaly kind and the boot it belongs to (if readable).
    Refused(&'static str, &'static str, Option<Uuid>),
}

async fn one(
    conn: &mut PgConnection,
    instance: Uuid,
    e: &MeterEvent,
) -> Result<Outcome, sqlx::Error> {
    let boot = e.boot_id.parse::<Uuid>().ok();
    if let Err(why) = e.check().and_then(|()| storable(e)) {
        return Ok(Outcome::Refused(why, "event_rejected", boot));
    }
    if e.instance_id.parse::<Uuid>().ok() != Some(instance) {
        return Ok(Outcome::Refused(
            "the event names another instance",
            "identity_mismatch",
            boot,
        ));
    }
    let Some(boot) = boot else {
        return Ok(Outcome::Refused(
            "boot_id must be a UUID",
            "event_rejected",
            None,
        ));
    };
    let task = match e.task_id.as_deref().map(str::parse::<Uuid>) {
        None => None,
        Some(Ok(t)) => Some(t),
        Some(Err(_)) => {
            return Ok(Outcome::Refused(
                "task_id must be a UUID",
                "event_rejected",
                Some(boot),
            ));
        }
    };
    let (Ok(seq), Ok(mono)) = (i64::try_from(e.seq), i64::try_from(e.mono_ms)) else {
        return Ok(Outcome::Refused(
            "seq / mono_ms out of range",
            "event_rejected",
            Some(boot),
        ));
    };
    let inserted: Option<String> = sqlx::query_scalar(
        "/* tenancy: keyed by the calling instance (machine principal) */ \
         INSERT INTO meter_events (event_id, instance_id, boot_id, seq, kind, state, prev_state, reason, task_id, \
           occurred_at, mono_ms, release, runtime) \
         VALUES ($1, $2, $3, $4, $5::meter_event_kind, $6::instance_state, $7::instance_state, $8::meter_reason, \
           $9, $10, $11, $12, $13) \
         ON CONFLICT DO NOTHING RETURNING event_id",
    )
    .bind(&e.event_id)
    .bind(instance)
    .bind(boot)
    .bind(seq)
    .bind(as_text(&e.kind))
    .bind(as_text(&e.state))
    .bind(e.prev_state.as_ref().map(as_text))
    .bind(e.reason.as_ref().map(as_text))
    .bind(task)
    .bind(e.occurred_at)
    .bind(mono)
    .bind(&e.release)
    .bind(as_text(&e.runtime))
    .fetch_optional(&mut *conn)
    .await?;
    if inserted.is_some() {
        return Ok(Outcome::Stored);
    }
    // This very event again (acknowledge it), or another event on the same (boot, seq) / the same
    // event id elsewhere — a conflict: the first one stands.
    let same: Option<(Uuid, Uuid, i64)> = sqlx::query_as(
        "/* tenancy: keyed by the calling instance (machine principal) */ \
         SELECT instance_id, boot_id, seq FROM meter_events WHERE event_id = $1",
    )
    .bind(&e.event_id)
    .fetch_optional(&mut *conn)
    .await?;
    if same == Some((instance, boot, seq)) {
        Ok(Outcome::Replayed)
    } else {
        Ok(Outcome::Refused(
            "another event holds this (boot_id, seq) or event_id",
            "payload_conflict",
            Some(boot),
        ))
    }
}

/// The highest `seq` of `boot` up to which every `seq` is settled: stored, or recorded as rejected.
async fn gap_free(conn: &mut PgConnection, instance: Uuid, boot: Uuid) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(
        "/* tenancy: keyed by the calling instance (machine principal) */ \
         WITH settled AS ( \
           SELECT seq FROM meter_events WHERE instance_id = $1 AND boot_id = $2 \
           UNION \
           SELECT (detail->>'seq')::bigint FROM meter_anomalies \
            WHERE instance_id = $1 AND boot_id = $2 AND jsonb_typeof(detail->'seq') = 'number') \
         SELECT coalesce(max(seq), 0)::bigint FROM ( \
           SELECT seq, row_number() OVER (ORDER BY seq) AS rn FROM settled WHERE seq > 0) x WHERE seq = rn",
    )
    .bind(instance)
    .bind(boot)
    .fetch_one(conn)
    .await
}

/// Persists a batch for `instance`; returns the acknowledgement.
///
/// # Errors
/// Database failures (the whole batch is then retried by the runtime).
pub async fn ingest(
    conn: &mut PgConnection,
    instance: Uuid,
    batch: &MeterBatch,
) -> Result<MeterAck, sqlx::Error> {
    let mut ack = MeterAck::default();
    let mut boots: BTreeMap<Uuid, String> = BTreeMap::new();
    let mut earliest: Option<OffsetDateTime> = None;
    for e in &batch.events {
        match one(conn, instance, e).await? {
            Outcome::Stored => {
                earliest = Some(earliest.map_or(e.occurred_at, |t| t.min(e.occurred_at)));
            }
            Outcome::Replayed => {}
            Outcome::Refused(reason, kind, boot) => {
                anomaly(
                    conn,
                    instance,
                    boot,
                    &e.event_id,
                    kind,
                    json!({ "seq": e.seq, "reason": reason, "claimed_instance_id": e.instance_id }),
                )
                .await?;
                ack.rejected.push(MeterRejection {
                    event_id: e.event_id.clone(),
                    reason: reason.to_owned(),
                });
                if boot.is_none() {
                    continue;
                }
            }
        }
        if let Ok(b) = e.boot_id.parse::<Uuid>() {
            boots.entry(b).or_insert_with(|| e.boot_id.clone());
        }
    }
    for (boot, as_sent) in boots {
        let top = gap_free(conn, instance, boot).await?;
        if let Ok(top) = u64::try_from(top)
            && top > 0
        {
            ack.acked.insert(as_sent, top);
        }
    }
    if let Some(from) = earliest {
        // The VM clock is diagnostic: clamp the refold mark to the last 7 days.
        let now = OffsetDateTime::now_utc();
        let from = from.clamp(now - Duration::days(7), now);
        sqlx::query(
            "/* tenancy: keyed by the calling instance (machine principal) */ \
             INSERT INTO meter_dirty (instance_id, from_effective_at) VALUES ($1, $2) \
             ON CONFLICT (instance_id) DO UPDATE SET \
               from_effective_at = least(meter_dirty.from_effective_at, EXCLUDED.from_effective_at), marked_at = now()",
        )
        .bind(instance)
        .bind(from)
        .execute(&mut *conn)
        .await?;
    }
    Ok(ack)
}

#[cfg(test)]
mod tests {
    use super::is_ulid;

    #[test]
    fn ulids() {
        assert!(is_ulid("01JABCDEFGHJKMNPQRSTVWXYZ0"));
        assert!(!is_ulid("01JABCDEFGHJKMNPQRSTVWXYZ"));
        assert!(!is_ulid("01JABCDEFGHJKMNPQRSTVWXYZI"));
        assert!(!is_ulid("01jabcdefghjkmnpqrstvwxyz0"));
    }
}
