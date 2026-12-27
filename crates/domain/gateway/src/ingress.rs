// SPDX-License-Identifier: Apache-2.0
//! Ingress (connector-gateway-spec §7.1, §10.1, §11): verify → raw persist (encrypted, 72 h) → normalise → connection →
//! redact → `gw_events` (unique per tool and idempotency key) → the router's prompt. The tool gets its `200` as soon as
//! the event is durable; nothing here calls a tool or an instance.
//!
//! An event of a workspace no active connection of this app covers is not stored (`no_connection`: a tool still
//! installed after its connection was revoked, a stray delivery). A redelivery (the same key) is stored once.

use ever_ops_auth::sealed::SealKey;
use ever_ops_connector_api::event::NormalisedEvent;
use ever_ops_connector_api::plugin::{
    AppContext, ConnectorPlugin, IngestError, IngressOutcome, IngressRequest,
};
use ever_ops_connector_api::tool::Tool;
use serde_json::Value;
use sqlx::{PgConnection, Row};
use time::OffsetDateTime;
use uuid::Uuid;

use crate::apps;
use crate::redact::Redactor;

/// Why a delivery is refused.
#[derive(Debug, thiserror::Error)]
pub enum IngressError {
    /// No active app with this key (`404`).
    #[error("unknown app")]
    UnknownApp,
    /// The plugin refused it (signature, staleness, shape).
    #[error(transparent)]
    Ingest(#[from] IngestError),
    /// The app's credentials do not open.
    #[error(transparent)]
    App(#[from] apps::AppError),
    /// Database failure (`503`: the tool retries).
    #[error(transparent)]
    Db(#[from] sqlx::Error),
}

/// What one delivery did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Received {
    /// Events stored now: their ids (the router's prompts), conversation keys and kinds.
    pub stored: Vec<StoredRef>,
    /// Events stored before (redeliveries).
    pub duplicates: usize,
    /// Events no active connection covers.
    pub unconnected: usize,
    /// A handshake to answer as is.
    pub challenge: Option<(u16, Vec<u8>, &'static str)>,
    /// Why it was ignored, when it was.
    pub ignored: Option<&'static str>,
}

/// One event stored by a delivery.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredRef {
    /// Its id.
    pub id: Uuid,
    /// Its conversation key (the stream shard).
    pub conversation_key: String,
    /// Its kind.
    pub kind: &'static str,
}

/// The ordering key of a conversation: `{tool}:{workspace}:{conversation}[:{thread}]` (§4.1).
#[must_use]
pub fn conversation_key(tool: Tool, e: &NormalisedEvent) -> String {
    let mut k = format!(
        "{}:{}:{}",
        tool.as_str(),
        e.workspace,
        e.conversation.conversation
    );
    if let Some(t) = &e.conversation.thread {
        k.push(':');
        k.push_str(t);
    }
    k
}

/// The app users the app's active connections are (an assignment or a mention of one addresses an agent).
async fn app_users(conn: &mut PgConnection, app: Uuid) -> Result<Vec<String>, sqlx::Error> {
    sqlx::query_scalar(
        "/* tenancy: the app's installs across customers, to recognise its own users */ \
         SELECT DISTINCT app_user_ref FROM connections WHERE provider_app_id = $1 AND status = 'active' \
           AND app_user_ref IS NOT NULL",
    )
    .bind(app)
    .fetch_all(conn)
    .await
}

/// Receives one delivery for `tool` / `app_key` in the caller's transaction.
///
/// # Errors
/// An unknown app, a refused delivery, a database failure.
#[allow(
    clippy::too_many_arguments,
    clippy::too_many_lines,
    reason = "one delivery, in §7.1's order: app, verify, seal raw, then each event"
)]
pub async fn receive(
    sys: &mut PgConnection,
    kek: &SealKey,
    redactor: &Redactor,
    plugin: &dyn ConnectorPlugin,
    tool: Tool,
    app_key: &str,
    req: &IngressRequest,
    now: OffsetDateTime,
) -> Result<Received, IngressError> {
    let app = apps::active(sys, kek, tool, app_key)
        .await?
        .ok_or(IngressError::UnknownApp)?;
    // the signature first: a forgery costs the app's lookup, never the app's users or a write
    plugin.verify(&app.secrets, req, now)?;
    let agents = app_users(sys, app.id).await?;
    let own: Vec<String> = app.bot_user_ref.iter().cloned().collect();
    let ctx = AppContext {
        app_key,
        secrets: &app.secrets,
        agent_user_ids: &agents,
        own_user_ids: &own,
        now,
    };
    let mut out = Received::default();
    let events = match plugin.ingest(&ctx, req)? {
        IngressOutcome::Events(e) => e,
        IngressOutcome::Challenge {
            status,
            body,
            content_type,
        } => {
            out.challenge = Some((status, body, content_type));
            return Ok(out);
        }
        IngressOutcome::Ignored { reason } => {
            out.ignored = Some(reason);
            return Ok(out);
        }
    };
    if events.is_empty() {
        out.ignored = Some("no events");
        return Ok(out);
    }
    // the raw delivery, sealed for 72 h (the only place an unredacted secret ever exists, §11.1)
    let raw_id = Uuid::now_v7();
    let sealed = kek
        .seal(format!("ever-ops:raw:{raw_id}").as_bytes(), &req.body)
        .map_err(|_| apps::AppError::Secret(crate::secrets::SecretError::Seal))?;
    sqlx::query(
        "INSERT INTO raw_payloads (id, tool, app_key, ct, nonce) VALUES ($1, $2, $3, $4, $5)",
    )
    .bind(raw_id)
    .bind(tool.as_str())
    .bind(app_key)
    .bind(&sealed.ct)
    .bind(&sealed.nonce)
    .execute(&mut *sys)
    .await?;
    for e in events {
        // at most one: an app's active install in a workspace is one org's (`connections_app_workspace_active_key`)
        let connection: Option<(Uuid, Uuid)> = sqlx::query_as(
            "/* tenancy: the workspace's connection resolves the org */ \
             SELECT id, org_id FROM connections WHERE kind::text = $1 AND provider_app_id = $2 \
               AND external_account_id = $3 AND status = 'active'",
        )
        .bind(tool.as_str())
        .bind(app.id)
        .bind(&e.workspace)
        .fetch_optional(&mut *sys)
        .await?;
        let Some((connection, org)) = connection else {
            out.unconnected += 1;
            continue;
        };
        let mut payload = serde_json::to_value(&e.payload).unwrap_or(Value::Null);
        let mut conversation = serde_json::to_value(&e.conversation).unwrap_or(Value::Null);
        let mut redactions = redactor.redact_json(&mut payload);
        for n in redactor.redact_json(&mut conversation) {
            if !redactions.contains(&n) {
                redactions.push(n);
            }
        }
        let id = Uuid::now_v7();
        let key = conversation_key(tool, &e);
        let inserted: Option<Uuid> = sqlx::query_scalar(
            "INSERT INTO gw_events (id, org_id, connection_id, tool, kind, idempotency_key, provider_event_id, \
               conversation_key, actor, conversation, payload, addressed, redactions, raw_id, occurred_at) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15) \
             ON CONFLICT (tool, idempotency_key) DO NOTHING RETURNING id",
        )
        .bind(id)
        .bind(org)
        .bind(connection)
        .bind(tool.as_str())
        .bind(e.kind.as_str())
        .bind(&e.idempotency_key)
        .bind(&e.provider_event_id)
        .bind(&key)
        .bind(serde_json::to_value(&e.actor).unwrap_or(Value::Null))
        .bind(&conversation)
        .bind(&payload)
        .bind(&e.addressed)
        .bind(redactions.iter().map(|s| (*s).to_owned()).collect::<Vec<String>>())
        .bind(raw_id)
        .bind(e.occurred_at)
        .fetch_optional(&mut *sys)
        .await?;
        match inserted {
            Some(id) => out.stored.push(StoredRef {
                id,
                conversation_key: key,
                kind: e.kind.as_str(),
            }),
            None => out.duplicates += 1,
        }
    }
    Ok(out)
}

/// What one sweep deleted.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Swept {
    /// Raw deliveries past their 72 h.
    pub raw_payloads: i64,
    /// Connect states past their 10 minutes.
    pub connection_states: i64,
}

/// Deletes the gateway's transients (§11.5): raw payloads past their 72 h and lapsed connect states, through the
/// definer function `gateway_sweep()` (the worker role holds no `DELETE`). A row lock held elsewhere never stalls the
/// caller: it gives up after 2 s and the next sweep tries again.
///
/// # Errors
/// Database failures (a lock timeout among them).
pub async fn sweep(sys: &mut PgConnection) -> Result<Swept, sqlx::Error> {
    let mut tx = sqlx::Connection::begin(sys).await?;
    sqlx::query("SET LOCAL lock_timeout = '2s'")
        .execute(&mut *tx)
        .await?;
    let (raw_payloads, connection_states): (i64, i64) =
        sqlx::query_as("SELECT raw_deleted, states_deleted FROM gateway_sweep()")
            .fetch_one(&mut *tx)
            .await?;
    tx.commit().await?;
    Ok(Swept {
        raw_payloads,
        connection_states,
    })
}

/// One stored event, as the router reads it.
#[derive(Debug, Clone)]
pub struct StoredEvent {
    /// Id.
    pub id: Uuid,
    /// The org.
    pub org_id: Uuid,
    /// The connection.
    pub connection_id: Uuid,
    /// The kind.
    pub kind: String,
    /// The conversation key.
    pub conversation_key: String,
}

/// Unrouted events older than `min_age` (the Postgres poll when Valkey is absent or down), oldest first.
///
/// # Errors
/// Database failures.
pub async fn unrouted(
    sys: &mut PgConnection,
    min_age: time::Duration,
    limit: i64,
) -> Result<Vec<StoredEvent>, sqlx::Error> {
    let rows = sqlx::query(
        "/* tenancy: the router serves every org */ \
         SELECT id, org_id, connection_id, kind, conversation_key FROM gw_events \
         WHERE routed_at IS NULL AND received_at <= now() - $1 ORDER BY received_at, id LIMIT $2",
    )
    .bind(min_age)
    .bind(limit)
    .fetch_all(sys)
    .await?;
    rows.iter()
        .map(|r| {
            Ok(StoredEvent {
                id: r.try_get("id")?,
                org_id: r.try_get("org_id")?,
                connection_id: r.try_get("connection_id")?,
                kind: r.try_get("kind")?,
                conversation_key: r.try_get("conversation_key")?,
            })
        })
        .collect()
}
