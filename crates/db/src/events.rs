// SPDX-License-Identifier: Apache-2.0
//! The two records every state change writes **in its own transaction** (api-spec §1.12):
//! an outbox event (`ops_outbox`, consumed by the worker for notifications, SSE, outbound webhooks
//! and syncs) and an audit row (`audit_events`) for every customer-, provider- or staff-visible
//! action. Both run on whatever connection the domain change runs on — the app pool inside a
//! tenant transaction (row-level security then requires the audit row to name a tenant of the
//! caller) or the system pool for staff and auth actions.

use serde_json::Value;
use sqlx::PgConnection;
use uuid::Uuid;

/// Who acted (`audit_events.actor_kind`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActorKind {
    /// A customer member (or an API key acting for one).
    User,
    /// Ever Ops staff.
    Staff,
    /// A provider member.
    ProviderMember,
    /// An agent instance.
    Instance,
    /// A worker job.
    Worker,
    /// The platform itself.
    System,
}

impl ActorKind {
    const fn as_db(self) -> &'static str {
        match self {
            Self::User => "user",
            Self::Staff => "staff",
            Self::ProviderMember => "provider_member",
            Self::Instance => "instance",
            Self::Worker => "worker",
            Self::System => "system",
        }
    }
}

/// One audit row.
#[derive(Debug, Clone)]
pub struct Audit<'a> {
    /// The customer organization concerned, if any.
    pub org_id: Option<Uuid>,
    /// The provider concerned, if any.
    pub provider_id: Option<Uuid>,
    /// Who acted.
    pub actor_kind: ActorKind,
    /// `user:<uuid>`, `key:<uuid>`, `instance:<uuid>` …
    pub actor_id: String,
    /// The scope that authorised it (`provider.catalog.write`, `platform.providers.write` …).
    pub scope: Option<&'a str>,
    /// `org.created`, `provider.updated` …
    pub action: &'a str,
    /// `organization`, `provider`, `api_key` …
    pub target_kind: &'a str,
    /// The target's id.
    pub target_id: String,
    /// State before (changed fields only).
    pub before: Option<Value>,
    /// State after (changed fields only).
    pub after: Option<Value>,
    /// The request id (`X-Request-Id`).
    pub request_id: Option<&'a str>,
}

/// Writes one audit row (no `RETURNING`: the app may append rows it cannot read back).
pub async fn audit(conn: &mut PgConnection, a: &Audit<'_>) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO audit_events (org_id, provider_id, actor_kind, actor_id, scope, action, target_kind, \
                                   target_id, before, after, request_id) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)",
    )
    .bind(a.org_id)
    .bind(a.provider_id)
    .bind(a.actor_kind.as_db())
    .bind(&a.actor_id)
    .bind(a.scope)
    .bind(a.action)
    .bind(a.target_kind)
    .bind(&a.target_id)
    .bind(&a.before)
    .bind(&a.after)
    .bind(a.request_id)
    .execute(conn)
    .await?;
    Ok(())
}

/// Appends an outbox event whose body carries its own per-topic sequence number (`build(seq)`), and
/// returns the sequence: a versioned stream such as an instance's `config.update` frames
/// (`instance:<id>:config`, api-spec §7), where the version is the topic's sequence. The topic row
/// is locked by the upsert, so two writers never take the same version.
pub async fn emit_versioned(
    conn: &mut PgConnection,
    topic: &str,
    event_type: &str,
    build: impl FnOnce(i64) -> Value,
) -> Result<i64, sqlx::Error> {
    let seq: i64 = sqlx::query_scalar(
        "INSERT INTO ops_topic_seq (topic, last_seq) VALUES ($1, 1) \
         ON CONFLICT (topic) DO UPDATE SET last_seq = ops_topic_seq.last_seq + 1 RETURNING last_seq",
    )
    .bind(topic)
    .fetch_one(&mut *conn)
    .await?;
    let id = ulid::Ulid::new().to_string();
    sqlx::query(
        "INSERT INTO ops_outbox (id, topic, seq, event_type, data) VALUES ($1, $2, $3, $4, $5)",
    )
    .bind(&id)
    .bind(topic)
    .bind(seq)
    .bind(event_type)
    .bind(build(seq))
    .execute(conn)
    .await?;
    Ok(seq)
}

/// Appends an outbox event to `topic` (per-topic sequence, ULID id) and returns its id.
pub async fn emit(
    conn: &mut PgConnection,
    topic: &str,
    event_type: &str,
    data: &Value,
) -> Result<String, sqlx::Error> {
    let seq: i64 = sqlx::query_scalar(
        "INSERT INTO ops_topic_seq (topic, last_seq) VALUES ($1, 1) \
         ON CONFLICT (topic) DO UPDATE SET last_seq = ops_topic_seq.last_seq + 1 RETURNING last_seq",
    )
    .bind(topic)
    .fetch_one(&mut *conn)
    .await?;
    let id = ulid::Ulid::new().to_string();
    sqlx::query(
        "INSERT INTO ops_outbox (id, topic, seq, event_type, data) VALUES ($1, $2, $3, $4, $5)",
    )
    .bind(&id)
    .bind(topic)
    .bind(seq)
    .bind(event_type)
    .bind(data)
    .execute(conn)
    .await?;
    Ok(id)
}

/// Whose outbound webhook endpoints an event goes to (api-spec §5.5 customer events, §5A.1 provider
/// events).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WebhookOwner {
    /// A customer organization's endpoints.
    Org(Uuid),
    /// A provider's endpoints.
    Provider(Uuid),
}

impl WebhookOwner {
    /// The outbox topic of the owner's webhook events (`webhooks:org:<id>`, `webhooks:provider:<id>`).
    #[must_use]
    pub fn topic(self) -> String {
        match self {
            Self::Org(id) => format!("webhooks:org:{id}"),
            Self::Provider(id) => format!("webhooks:provider:{id}"),
        }
    }
}

/// The worker job that fans a webhook event out to its owner's endpoints.
pub const JOB_WEBHOOK_FAN_OUT: &str = "webhook.fan_out";

/// Publishes an outbound webhook event in the caller's transaction: when an active endpoint of the owner is
/// subscribed to `event_type` (a `SECURITY DEFINER` check, `webhook_subscribed`), the curated, client-safe `data` goes
/// on the owner's webhook topic and the worker's `webhook.fan_out` job delivers it (Standard Webhooks; the worker adds
/// the provider's slug from `provider`). Nothing is sent from the API itself, and an event nobody subscribed to writes
/// nothing. Returns the event id when one was written.
///
/// # Errors
/// Database failures.
pub async fn webhook(
    conn: &mut PgConnection,
    owner: WebhookOwner,
    provider: Option<Uuid>,
    event_type: &str,
    data: &Value,
) -> Result<Option<String>, sqlx::Error> {
    let (org, prov) = match owner {
        WebhookOwner::Org(o) => (Some(o), None),
        WebhookOwner::Provider(p) => (None, Some(p)),
    };
    let subscribed: bool = sqlx::query_scalar("SELECT webhook_subscribed($1, $2, $3)")
        .bind(org)
        .bind(prov)
        .bind(event_type)
        .fetch_one(&mut *conn)
        .await?;
    if !subscribed {
        return Ok(None);
    }
    let mut data = data.clone();
    if let (Some(p), Some(o)) = (provider, data.as_object_mut()) {
        o.insert("provider_id".to_owned(), Value::String(p.to_string()));
    }
    let id = emit(conn, &owner.topic(), event_type, &data).await?;
    sqlx::query("INSERT INTO ops_job (kind, payload) VALUES ($1, $2)")
        .bind(JOB_WEBHOOK_FAN_OUT)
        .bind(serde_json::json!({ "outbox": id }))
        .execute(conn)
        .await?;
    Ok(Some(id))
}
