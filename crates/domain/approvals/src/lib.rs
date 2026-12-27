// SPDX-License-Identifier: Apache-2.0
//! Approvals — the decision side of the gate (api-spec §5.2 approvals, §5A.4 `send-plan` and
//! `…/approvals`, §5A.5 console queue): the buyer's inbox and decisions, the provider's reads, the
//! operator's queue decisions, and the plan the provider sends for the customer's approval.
//!
//! Routing an agent's `action.request` to the operator, the buyer or an automatic pass is the gate
//! engine's; it writes the `approvals` rows this module reads and decides. The database
//! guards every decision (the `approvals_guard` trigger): a decided approval never changes, an
//! operated instance's R / G actions are decided by its operator, a production deploy or a merge is
//! approved by the client in every mode (an operated agent's after the operator's review), a buyer
//! decision comes from an owner — or a member when the engagement lets members approve.
//!
//! Every decision queues the runtime's `action.result` frame on the outbox topic
//! `instance:<id>:link` (the vendored `instance-proto` type), delivered by the link.

use ever_one_instance_proto::link::ActionResult;
use ever_ops_domain_engagements::gate::action_class;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::postgres::PgRow;
use sqlx::{PgConnection, Row};
use time::OffsetDateTime;
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

pub use ever_ops_domain_instances::Side;

/// Failures of an approval operation.
#[derive(Debug, thiserror::Error)]
pub enum ApprovalError {
    /// Not in the caller's scope.
    #[error("not found")]
    NotFound,
    /// A field is invalid (`field`, `code`, message).
    #[error("invalid {0}: {2}")]
    Invalid(&'static str, &'static str, String),
    /// Already decided (`state`).
    #[error("already decided ({0})")]
    AlreadyDecided(String),
    /// The approval lapsed (now `expired`).
    #[error("expired")]
    Expired,
    /// This caller may not decide it (`detail`).
    #[error("{0}")]
    Forbidden(String),
    /// A state refusal (`detail`).
    #[error("{0}")]
    InvalidState(String),
    /// An operated agent's deploy or merge waits for its operator's review first.
    #[error("the operator reviews first")]
    OperatorReviewPending,
    /// A trusted-kinds proposal is accepted with a waiver (`PUT …/gate`).
    #[error("waiver required")]
    WaiverRequired,
    /// A rejection needs a comment for the agent.
    #[error("comment required")]
    CommentRequired,
    /// Database failure.
    #[error(transparent)]
    Db(sqlx::Error),
}

impl From<sqlx::Error> for ApprovalError {
    fn from(err: sqlx::Error) -> Self {
        if let sqlx::Error::Database(db) = &err
            && matches!(db.code().as_deref(), Some("23514" | "P0001"))
        {
            return Self::InvalidState(db.message().to_owned());
        }
        Self::Db(err)
    }
}

fn invalid(field: &'static str, code: &'static str, msg: &str) -> ApprovalError {
    ApprovalError::Invalid(field, code, msg.to_owned())
}

/// The engagement an approval belongs to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct ApprovalEngagement {
    /// Id.
    pub id: Uuid,
    /// Code (`ACME-01`).
    pub code: String,
}

/// The provider of the engagement ("operated by …").
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct ApprovalProvider {
    /// Slug.
    pub slug: String,
    /// Name.
    pub name: String,
}

/// The agent whose action waits.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct ApprovalAgent {
    /// The instance.
    pub instance_id: Uuid,
    /// The agent's name.
    pub name: String,
    /// `operated` | `automated`.
    pub badge: String,
}

/// An approval (customer and provider DTO).
#[derive(Debug, Clone, PartialEq, Serialize, ToSchema)]
pub struct Approval {
    /// Id.
    pub id: Uuid,
    /// `action` | `plan` | `cap_change` | `trusted_actions` | `instructions`.
    pub subject: String,
    /// The action kind (`subject = action`; agent-repo §3.5).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub action: Option<String>,
    /// `pending` | `approved` | `rejected` | `withdrawn` | `expired` | `superseded`.
    pub state: String,
    /// `buyer` (the customer decides) | `operator` (the provider's operator decides).
    pub approver: String,
    /// The engagement's gate mode when it was requested.
    pub gate_mode: String,
    /// How it passed without a human decision: `trusted_action_kind` | `no_gate` | `deploy_consent`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub auto_decision: Option<String>,
    /// The engagement.
    pub engagement: ApprovalEngagement,
    /// The provider.
    pub provider: ApprovalProvider,
    /// The agent (action approvals).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent: Option<ApprovalAgent>,
    /// The deploy environment (`deploy.*`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub env: Option<String>,
    /// What would happen (the proposed payload, redacted by the gateway).
    pub preview: Value,
    /// What was approved (an edited message, the accepted plan).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub final_payload: Option<Value>,
    /// Approved with an edited payload.
    pub edited: bool,
    /// For an operated agent's deploy or merge: the operator reviewed it (then the customer decides).
    pub operator_reviewed: bool,
    /// The decision note.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub decision_note: Option<String>,
    /// Requested.
    #[serde(with = "time::serde::rfc3339")]
    #[schema(value_type = String, format = DateTime)]
    pub requested_at: OffsetDateTime,
    /// Lapses then (24 h gated actions, 7 days plans).
    #[serde(with = "time::serde::rfc3339")]
    #[schema(value_type = String, format = DateTime)]
    pub expires_at: OffsetDateTime,
    /// Decided.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(with = "time::serde::rfc3339::option")]
    #[schema(value_type = Option<String>, format = DateTime)]
    pub decided_at: Option<OffsetDateTime>,
}

const COLUMNS: &str = "a.id, a.subject::text AS subject, a.action::text AS action, a.state::text AS state, \
    a.approver_kind::text AS approver, a.gate_mode::text AS gate_mode, a.auto_decision, a.instance_id, \
    a.proposed_payload, a.final_payload, a.edited, a.operator_reviewed_by_person_id IS NOT NULL AS reviewed, \
    a.decision_note, a.requested_at, a.expires_at, a.decided_at, e.id AS engagement_id, e.code AS engagement_code, \
    pt.provider_slug, pt.provider_name, ia.name AS agent_name, ia.managed AS agent_managed";

const FROM: &str = "/* tenancy: every query adds the side's filter on `a` (RLS on the app pool) */ \
    approvals a JOIN engagements e ON e.id = a.engagement_id \
    LEFT JOIN LATERAL engagement_parties(e.id) pt ON true \
    LEFT JOIN LATERAL (SELECT ag.agent_name AS name, i.managed FROM agent_instances i \
                        LEFT JOIN LATERAL instance_agent(i.id) ag ON true WHERE i.id = a.instance_id) ia ON true";

fn from_row(r: &PgRow) -> Result<Approval, sqlx::Error> {
    let payload: Value = r.try_get("proposed_payload")?;
    let instance: Option<Uuid> = r.try_get("instance_id")?;
    let agent = match (instance, r.try_get::<Option<String>, _>("agent_name")?) {
        (Some(id), name) => Some(ApprovalAgent {
            instance_id: id,
            name: name.unwrap_or_default(),
            badge: if r
                .try_get::<Option<bool>, _>("agent_managed")?
                .unwrap_or(true)
            {
                "operated".to_owned()
            } else {
                "automated".to_owned()
            },
        }),
        _ => None,
    };
    Ok(Approval {
        id: r.try_get("id")?,
        subject: r.try_get("subject")?,
        action: r.try_get("action")?,
        state: r.try_get("state")?,
        approver: r.try_get("approver")?,
        gate_mode: r.try_get("gate_mode")?,
        auto_decision: r.try_get("auto_decision")?,
        engagement: ApprovalEngagement {
            id: r.try_get("engagement_id")?,
            code: r.try_get("engagement_code")?,
        },
        provider: ApprovalProvider {
            slug: r
                .try_get::<Option<String>, _>("provider_slug")?
                .unwrap_or_default(),
            name: r
                .try_get::<Option<String>, _>("provider_name")?
                .unwrap_or_default(),
        },
        agent,
        env: payload
            .get("env")
            .and_then(Value::as_str)
            .map(ToOwned::to_owned),
        preview: payload,
        final_payload: r.try_get("final_payload")?,
        edited: r.try_get("edited")?,
        operator_reviewed: r.try_get("reviewed")?,
        decision_note: r.try_get("decision_note")?,
        requested_at: r.try_get("requested_at")?,
        expires_at: r.try_get("expires_at")?,
        decided_at: r.try_get("decided_at")?,
    })
}

/// `?state&subject&kind&engagement&approver&provider`.
#[derive(Debug, Default, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct ApprovalFilter {
    /// `pending` (default) | `decided` | `all`.
    pub state: Option<String>,
    /// `action` | `plan` | `cap_change` | `trusted_actions` | `instructions`.
    pub subject: Option<String>,
    /// An action kind (`deploy.production`, `branch.delete` …).
    pub kind: Option<String>,
    /// One engagement.
    pub engagement: Option<Uuid>,
    /// `buyer` | `operator`.
    pub approver: Option<String>,
    /// A provider's slug (customers with several providers).
    pub provider: Option<String>,
}

const SUBJECTS: [&str; 5] = [
    "action",
    "plan",
    "cap_change",
    "trusted_actions",
    "instructions",
];

fn check_filter(f: &ApprovalFilter) -> Result<(), ApprovalError> {
    if f.state
        .as_deref()
        .is_some_and(|s| !["pending", "decided", "all"].contains(&s))
    {
        return Err(invalid(
            "state",
            "enum_invalid",
            "state is pending, decided or all",
        ));
    }
    if f.subject.as_deref().is_some_and(|s| !SUBJECTS.contains(&s)) {
        return Err(invalid(
            "subject",
            "enum_invalid",
            "subject is action, plan, cap_change, trusted_actions or instructions",
        ));
    }
    if f.kind.as_deref().is_some_and(|k| action_class(k).is_none()) {
        return Err(invalid(
            "kind",
            "enum_invalid",
            "an action kind of the agent-repo §3.5 vocabulary",
        ));
    }
    if f.approver
        .as_deref()
        .is_some_and(|a| !["buyer", "operator"].contains(&a))
    {
        return Err(invalid(
            "approver",
            "enum_invalid",
            "approver is buyer or operator",
        ));
    }
    Ok(())
}

/// The approvals one side sees (newest first, at most 200).
pub async fn list(
    conn: &mut PgConnection,
    side: Side,
    f: &ApprovalFilter,
) -> Result<Vec<Approval>, ApprovalError> {
    check_filter(f)?;
    let (scope, key) = side.filter("a");
    let state = match f.state.as_deref() {
        None | Some("pending") => "a.state = 'pending'",
        Some("decided") => "a.state <> 'pending'",
        _ => "true",
    };
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {COLUMNS} FROM {FROM} WHERE {scope} AND {state} \
           AND ($2::text IS NULL OR a.subject::text = $2) AND ($3::text IS NULL OR a.action::text = $3) \
           AND ($4::uuid IS NULL OR a.engagement_id = $4) AND ($5::text IS NULL OR a.approver_kind::text = $5) \
           AND ($6::text IS NULL OR pt.provider_slug = $6) \
         ORDER BY a.requested_at DESC, a.id LIMIT 200"
    )))
    .bind(key)
    .bind(&f.subject)
    .bind(&f.kind)
    .bind(f.engagement)
    .bind(&f.approver)
    .bind(&f.provider)
    .fetch_all(&mut *conn)
    .await?;
    rows.iter()
        .map(from_row)
        .collect::<Result<_, _>>()
        .map_err(Into::into)
}

/// One approval of one side.
pub async fn get(conn: &mut PgConnection, side: Side, id: Uuid) -> Result<Approval, ApprovalError> {
    let (scope, key) = side.filter("a");
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {COLUMNS} FROM {FROM} WHERE {scope} AND a.id = $2"
    )))
    .bind(key)
    .bind(id)
    .fetch_optional(&mut *conn)
    .await?
    .ok_or(ApprovalError::NotFound)?;
    Ok(from_row(&row)?)
}

/// The customer org of an approval in the caller's customer scope (`404` otherwise).
pub async fn org_of(conn: &mut PgConnection, id: Uuid) -> Result<Uuid, ApprovalError> {
    sqlx::query_scalar(
        "SELECT org_id FROM approvals WHERE id = $1 AND org_id = ANY (app_org_ids())",
    )
    .bind(id)
    .fetch_optional(conn)
    .await?
    .ok_or(ApprovalError::NotFound)
}

// ── decisions ────────────────────────────────────────────────────────────────────────────────────

/// `POST …/decision` — `{decision, comment?, edited_payload?}`.
#[derive(Debug, Clone, Deserialize, Serialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ApprovalDecision {
    /// `approve` | `reject`.
    pub decision: String,
    /// A note for the agent and the audit (required to reject).
    #[serde(default)]
    pub comment: Option<String>,
    /// An edited message (buyer approvals of message actions only): the proposed payload with its content
    /// fields (`text`, `body`, `subject`, `title`, `message`, `comment`) changed — never its target.
    #[serde(default)]
    pub edited_payload: Option<Value>,
}

/// Who decides on the customer side.
#[derive(Debug, Clone, Copy)]
pub struct BuyerDecider {
    /// The person (a key decides as its creator, who must still be an owner).
    pub user: Uuid,
    /// `owner` | `member` | `key`.
    pub role: BuyerRole,
}

/// The decider's capacity.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BuyerRole {
    /// An owner in person.
    Owner,
    /// A member in person (only where the engagement lets members approve).
    Member,
    /// A customer key with `approvals:decide`.
    Key,
}

/// What a decision did (for the audit row and the events).
#[derive(Debug, Clone)]
pub struct Decided {
    /// The approval after the decision.
    pub approval: Approval,
    /// The engagement's org.
    pub org_id: Uuid,
    /// The engagement's provider.
    pub provider_id: Uuid,
}

/// Kinds whose payload may be edited before approving (messages and comments).
fn editable(action: Option<&str>) -> bool {
    action.is_some_and(|k| {
        k.starts_with("message.") || k.starts_with("comment.") || k == "email.send"
    })
}

/// The content fields of a message payload an editor may change; every other field (recipient, channel,
/// repository, thread …) must stay as the gateway's policy checked it.
const CONTENT_FIELDS: [&str; 6] = ["text", "body", "subject", "title", "message", "comment"];

/// An edit keeps the proposed payload's keys and target fields: only content fields change.
fn check_edit(field: &'static str, proposed: &Value, edited: &Value) -> Result<(), ApprovalError> {
    let (Some(p), Some(e)) = (proposed.as_object(), edited.as_object()) else {
        return Err(invalid(field, "invalid", "the edited payload is an object"));
    };
    for (k, v) in e {
        match p.get(k) {
            None => {
                return Err(invalid(
                    field,
                    "not_allowed",
                    "an edit changes the proposed fields only, never adds one",
                ));
            }
            Some(orig) if orig != v && !CONTENT_FIELDS.contains(&k.as_str()) => {
                return Err(invalid(
                    field,
                    "not_allowed",
                    "an edit changes the message, never its target",
                ));
            }
            Some(_) => {}
        }
        if CONTENT_FIELDS.contains(&k.as_str()) && !v.is_string() {
            return Err(invalid(field, "invalid", "a content field is text"));
        }
    }
    Ok(())
}

struct Pending {
    org_id: Uuid,
    provider_id: Uuid,
    instance_id: Option<Uuid>,
    subject: String,
    action: Option<String>,
    state: String,
    approver: String,
    expired: bool,
    reviewed: bool,
    managed: Option<bool>,
    engagement_id: Uuid,
    proposed: Value,
}

impl Pending {
    /// An operated agent's approval — failing closed when the instance is unknown.
    fn operated(&self) -> bool {
        self.instance_id.is_some() && self.managed != Some(false)
    }

    /// The instance whose runtime gets an `action.result` (action approvals only).
    fn frame_target(&self) -> Option<Uuid> {
        if self.subject == "action" {
            self.instance_id
        } else {
            None
        }
    }
}

async fn lock(conn: &mut PgConnection, side: Side, id: Uuid) -> Result<Pending, ApprovalError> {
    let (scope, key) = side.filter("a");
    let r = sqlx::query(sqlx::AssertSqlSafe(format!(
        "/* tenancy: {{scope}} is the side's tenant filter */ \
         SELECT a.org_id, a.provider_id, a.instance_id, a.subject::text AS subject, a.action::text AS action, \
           a.state::text AS state, a.approver_kind::text AS approver, a.expires_at <= now() AS expired, \
           a.operator_reviewed_by_person_id IS NOT NULL AS reviewed, a.engagement_id, a.proposed_payload, \
           (SELECT i.managed FROM agent_instances i WHERE i.id = a.instance_id) AS managed \
         FROM approvals a WHERE {scope} AND a.id = $2 FOR UPDATE OF a"
    )))
    .bind(key)
    .bind(id)
    .fetch_optional(&mut *conn)
    .await?
    .ok_or(ApprovalError::NotFound)?;
    Ok(Pending {
        org_id: r.try_get("org_id")?,
        provider_id: r.try_get("provider_id")?,
        instance_id: r.try_get("instance_id")?,
        subject: r.try_get("subject")?,
        action: r.try_get("action")?,
        state: r.try_get("state")?,
        approver: r.try_get("approver")?,
        expired: r.try_get("expired")?,
        reviewed: r.try_get("reviewed")?,
        managed: r.try_get("managed")?,
        engagement_id: r.try_get("engagement_id")?,
        proposed: r.try_get("proposed_payload")?,
    })
}

/// A lapsed pending approval becomes `expired` (its console items close by trigger) and its action is
/// dropped; the audit row and the events name it.
async fn expire(conn: &mut PgConnection, id: Uuid, p: &Pending) -> Result<(), ApprovalError> {
    sqlx::query(
        "UPDATE approvals SET state = 'expired', decided_at = now() WHERE id = $1 AND state = 'pending' \
           /* tenancy: the approval was locked in the caller's scope */",
    )
    .bind(id)
    .execute(&mut *conn)
    .await?;
    if let Some(instance) = p.frame_target() {
        action_result(
            conn,
            instance,
            &p.proposed,
            id,
            "rejected",
            Some("expired: nobody decided in time"),
            None,
        )
        .await?;
    }
    let data = json!({ "approval_id": id, "state": "expired", "engagement_id": p.engagement_id });
    ever_ops_db::events::audit(
        conn,
        &ever_ops_db::events::Audit {
            org_id: Some(p.org_id),
            provider_id: Some(p.provider_id),
            actor_kind: ever_ops_db::events::ActorKind::System,
            actor_id: "system".to_owned(),
            scope: None,
            action: "approval.expired",
            target_kind: "approval",
            target_id: id.to_string(),
            before: Some(json!({ "state": "pending" })),
            after: Some(data.clone()),
            request_id: None,
        },
    )
    .await?;
    ever_ops_db::events::emit(
        conn,
        &format!("org:{}:approvals", p.org_id),
        "approval.expired",
        &data,
    )
    .await?;
    Ok(())
}

/// Queues the runtime's `action.result` for an action approval (`instance:<id>:link`).
pub async fn action_result(
    conn: &mut PgConnection,
    instance: Uuid,
    proposed: &Value,
    approval: Uuid,
    status: &str,
    note: Option<&str>,
    result: Option<Value>,
) -> Result<(), sqlx::Error> {
    let frame = ActionResult {
        action_id: proposed
            .get("action_id")
            .and_then(Value::as_str)
            .map_or_else(|| approval.to_string(), ToOwned::to_owned),
        task_id: proposed
            .get("task_id")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        status: status.to_owned(),
        note: note.map(ToOwned::to_owned),
        result,
    };
    ever_ops_db::events::emit(
        conn,
        &format!("instance:{instance}:link"),
        "action.result",
        &json!({ "approval_id": approval, "frame": frame }),
    )
    .await?;
    Ok(())
}

/// The result of a decision attempt: decided, or found lapsed (now `expired`, the action dropped —
/// the caller stores and commits the `410 expired`).
#[derive(Debug, Clone)]
pub enum Outcome<T> {
    /// Decided.
    Decided(Box<T>),
    /// The approval had lapsed; it is now `expired`.
    Expired,
}

fn is_class_c(action: Option<&str>) -> bool {
    matches!(action, Some("deploy.production" | "pr.merge"))
}

fn check_text(
    field: &'static str,
    c: Option<&String>,
    max: usize,
) -> Result<Option<String>, ApprovalError> {
    match c.map(|s| s.trim()) {
        Some(s) if s.chars().count() > max => Err(invalid(field, "too_long", "too long")),
        Some("") | None => Ok(None),
        Some(s) => Ok(Some(s.to_owned())),
    }
}

/// The customer decides a buyer approval (api-spec §5.2): an owner — a member only where the engagement
/// lets members approve, a key with `approvals:decide` — and **an owner in person** for a production
/// deploy or a merge. An operated agent's deploy or merge waits for its operator's
/// review first. A trusted-kinds proposal is accepted with its waiver (`PUT …/gate`), not here.
#[allow(
    clippy::too_many_lines,
    reason = "every refusal of the decision rule in the order the rule reads"
)]
pub async fn decide_buyer(
    conn: &mut PgConnection,
    org: Uuid,
    id: Uuid,
    who: BuyerDecider,
    req: &ApprovalDecision,
) -> Result<Outcome<Decided>, ApprovalError> {
    let approve = match req.decision.as_str() {
        "approve" => true,
        "reject" => false,
        _ => {
            return Err(invalid(
                "decision",
                "enum_invalid",
                "decision is approve or reject",
            ));
        }
    };
    let comment = check_text("comment", req.comment.as_ref(), 2000)?;
    if !approve && comment.is_none() {
        return Err(ApprovalError::CommentRequired);
    }
    let p = lock(conn, Side::Customer(org), id).await?;
    if p.state != "pending" {
        return Err(ApprovalError::AlreadyDecided(p.state));
    }
    // Who may decide comes before anything changes (an operator's approval never lapses at a customer).
    if p.approver != "buyer" {
        return Err(ApprovalError::Forbidden(
            "this approval is decided by the provider's operator".to_owned(),
        ));
    }
    let class_c = is_class_c(p.action.as_deref());
    if class_c && who.role != BuyerRole::Owner {
        return Err(ApprovalError::Forbidden(
            "a production deploy or a merge is decided by an owner in person".to_owned(),
        ));
    }
    if who.role == BuyerRole::Member {
        let members: bool = sqlx::query_scalar(
            "SELECT members_can_approve FROM engagements WHERE id = $1 AND org_id = $2",
        )
        .bind(p.engagement_id)
        .bind(org)
        .fetch_one(&mut *conn)
        .await?;
        if !members {
            return Err(ApprovalError::Forbidden(
                "members of this organization may not decide approvals on this engagement"
                    .to_owned(),
            ));
        }
    }
    if p.expired {
        expire(conn, id, &p).await?;
        return Ok(Outcome::Expired);
    }
    if class_c && p.operated() && !p.reviewed {
        return Err(ApprovalError::OperatorReviewPending);
    }
    if approve && p.subject == "trusted_actions" {
        return Err(ApprovalError::WaiverRequired);
    }
    let edited = match &req.edited_payload {
        None => None,
        Some(v) => {
            if !approve || p.subject != "action" || !editable(p.action.as_deref()) {
                return Err(invalid(
                    "edited_payload",
                    "not_allowed",
                    "only an approved message or comment may be edited",
                ));
            }
            check_edit("edited_payload", &p.proposed, v)?;
            Some(v.clone())
        }
    };
    let final_payload = edited.clone().unwrap_or_else(|| p.proposed.clone());
    if approve {
        sqlx::query(
            "UPDATE approvals SET state = 'approved', decided_at = now(), decided_by_user_id = $3, \
               final_payload = $4, edited = $5, decision_note = $6 \
             WHERE id = $2 AND org_id = $1 AND state = 'pending'",
        )
        .bind(org)
        .bind(id)
        .bind(who.user)
        .bind(&final_payload)
        .bind(edited.is_some())
        .bind(&comment)
        .execute(&mut *conn)
        .await?;
    } else {
        sqlx::query(
            "UPDATE approvals SET state = 'rejected', decided_at = now(), decided_by_user_id = $3, \
               decision_note = $4 \
             WHERE id = $2 AND org_id = $1 AND state = 'pending'",
        )
        .bind(org)
        .bind(id)
        .bind(who.user)
        .bind(&comment)
        .execute(&mut *conn)
        .await?;
    }
    if let Some(instance) = p.frame_target() {
        // An edited message is `approved` with the edited payload (api-spec §7).
        let status = if approve { "approved" } else { "rejected" };
        action_result(
            conn,
            instance,
            &p.proposed,
            id,
            status,
            comment.as_deref(),
            approve.then(|| final_payload.clone()),
        )
        .await?;
    }
    if approve && p.subject == "plan" {
        sqlx::query(
            "UPDATE engagements SET plan = plan || jsonb_build_object('accepted_plan', $3::jsonb, \
               'accepted_approval_id', $4::text, 'accepted_at', now()) WHERE id = $2 AND org_id = $1",
        )
        .bind(org)
        .bind(p.engagement_id)
        .bind(&final_payload)
        .bind(id.to_string())
        .execute(&mut *conn)
        .await?;
    }
    let approval = get(conn, Side::Customer(org), id).await?;
    Ok(Outcome::Decided(Box::new(Decided {
        approval,
        org_id: p.org_id,
        provider_id: p.provider_id,
    })))
}

/// What the operator does with a queue item's approval (api-spec §5A.5).
#[derive(Debug, Clone)]
pub enum OperatorAction {
    /// Approve (`{comment?}`): the operator gate passes — or, for an operated agent's deploy or
    /// merge, the review is recorded and the approval goes to the customer.
    Approve(Option<String>),
    /// Approve with an edited message (`{body}`).
    Edit(Value),
    /// Reject (`{reason, instruct_agent?}`).
    Reject(String, Option<String>),
}

/// What an operator decision did.
#[derive(Debug, Clone)]
pub struct OperatorDecided {
    /// The approval after it.
    pub approval: Approval,
    /// `approved` | `edited_approved` | `rejected` | `forwarded_to_client`.
    pub resolution: &'static str,
    /// The engagement's org.
    pub org_id: Uuid,
}

/// Whether `person` may decide the approvals of an instance: the operator assigned to it, the
/// engagement's lead operator, or the operator the console item names — admins and owners decide any.
pub async fn may_decide(
    conn: &mut PgConnection,
    provider: Uuid,
    item: Uuid,
    person: Uuid,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS ( \
           SELECT 1 FROM needs_a_look_items n LEFT JOIN engagements e ON e.id = n.engagement_id \
            WHERE n.id = $2 AND n.provider_id = $1 AND ( \
              n.owner_operator_person_id = $3 OR e.lead_operator_person_id = $3 \
              OR EXISTS (SELECT 1 FROM assignments s WHERE s.instance_id = n.instance_id \
                           AND s.operator_person_id = $3 AND upper_inf(s.active_during)) \
              OR EXISTS (SELECT 1 FROM assignments s JOIN approvals a ON a.instance_id = s.instance_id \
                           WHERE a.id = n.approval_id AND s.operator_person_id = $3 AND upper_inf(s.active_during))))",
    )
    .bind(provider)
    .bind(item)
    .bind(person)
    .fetch_one(conn)
    .await
}

/// The operator decides the approval behind a console queue item: its own approvals (operated agents'
/// R / G actions), and the review of an operated agent's deploy or merge, which then goes to the customer.
///An automated agent's approvals are the customer's (`403`).
#[allow(
    clippy::too_many_lines,
    reason = "every branch of the operator gate in the order the rule reads"
)]
pub async fn decide_operator(
    conn: &mut PgConnection,
    provider: Uuid,
    approval_id: Uuid,
    person: Uuid,
    act: &OperatorAction,
) -> Result<Outcome<OperatorDecided>, ApprovalError> {
    let p = lock(conn, Side::Provider(provider), approval_id).await?;
    if p.state != "pending" {
        return Err(ApprovalError::AlreadyDecided(p.state));
    }
    let class_c = is_class_c(p.action.as_deref());
    let review = p.approver == "buyer" && class_c && p.operated() && !p.reviewed;
    if p.approver != "operator" && !review {
        return Err(ApprovalError::Forbidden(
            "the customer decides this approval".to_owned(),
        ));
    }
    if p.expired {
        expire(conn, approval_id, &p).await?;
        return Ok(Outcome::Expired);
    }
    let resolution = if review {
        match act {
            OperatorAction::Approve(note) => {
                check_text("comment", note.as_ref(), 2000)?;
                // The operator's note stays in the audit row; the customer's decision note is theirs.
                sqlx::query(
                    "UPDATE approvals SET operator_reviewed_by_person_id = $3 \
                     WHERE id = $2 AND provider_id = $1 AND state = 'pending'",
                )
                .bind(provider)
                .bind(approval_id)
                .bind(person)
                .execute(&mut *conn)
                .await?;
                "forwarded_to_client"
            }
            OperatorAction::Edit(_) => {
                return Err(invalid(
                    "body",
                    "not_allowed",
                    "a deploy or a merge is never edited",
                ));
            }
            OperatorAction::Reject(reason, _) => {
                let reason = check_text("reason", Some(reason), 2000)?.ok_or_else(|| {
                    invalid("reason", "required", "say why the action is rejected")
                })?;
                // The customer's approval never reaches them: withdrawn by the reviewing operator.
                sqlx::query(
                    "UPDATE approvals SET state = 'withdrawn', decided_at = now(), \
                       operator_reviewed_by_person_id = $3, decision_note = $4 \
                     WHERE id = $2 AND provider_id = $1 AND state = 'pending'",
                )
                .bind(provider)
                .bind(approval_id)
                .bind(person)
                .bind(&reason)
                .execute(&mut *conn)
                .await?;
                if let Some(i) = p.frame_target() {
                    action_result(
                        conn,
                        i,
                        &p.proposed,
                        approval_id,
                        "rejected",
                        Some(&reason),
                        None,
                    )
                    .await?;
                }
                "rejected"
            }
        }
    } else {
        match act {
            OperatorAction::Approve(note) => {
                let note = check_text("comment", note.as_ref(), 2000)?;
                sqlx::query(
                    "UPDATE approvals SET state = 'approved', decided_at = now(), decided_by_person_id = $3, \
                       final_payload = proposed_payload, decision_note = $4 \
                     WHERE id = $2 AND provider_id = $1 AND state = 'pending'",
                )
                .bind(provider)
                .bind(approval_id)
                .bind(person)
                .bind(&note)
                .execute(&mut *conn)
                .await?;
                if let Some(i) = p.frame_target() {
                    action_result(
                        conn,
                        i,
                        &p.proposed,
                        approval_id,
                        "approved",
                        note.as_deref(),
                        Some(p.proposed.clone()),
                    )
                    .await?;
                }
                "approved"
            }
            OperatorAction::Edit(body) => {
                if p.subject != "action" || !editable(p.action.as_deref()) {
                    return Err(invalid(
                        "body",
                        "not_allowed",
                        "only a message or a comment may be edited",
                    ));
                }
                check_edit("body", &p.proposed, body)?;
                sqlx::query(
                    "UPDATE approvals SET state = 'approved', decided_at = now(), decided_by_person_id = $3, \
                       final_payload = $4, edited = true \
                     WHERE id = $2 AND provider_id = $1 AND state = 'pending'",
                )
                .bind(provider)
                .bind(approval_id)
                .bind(person)
                .bind(body)
                .execute(&mut *conn)
                .await?;
                if let Some(i) = p.frame_target() {
                    action_result(
                        conn,
                        i,
                        &p.proposed,
                        approval_id,
                        "approved",
                        None,
                        Some(body.clone()),
                    )
                    .await?;
                }
                "edited_approved"
            }
            OperatorAction::Reject(reason, instruct) => {
                let reason = check_text("reason", Some(reason), 2000)?.ok_or_else(|| {
                    invalid("reason", "required", "say why the action is rejected")
                })?;
                let instruct = check_text("instruct_agent", instruct.as_ref(), 2000)?;
                sqlx::query(
                    "UPDATE approvals SET state = 'rejected', decided_at = now(), decided_by_person_id = $3, \
                       decision_note = $4 \
                     WHERE id = $2 AND provider_id = $1 AND state = 'pending'",
                )
                .bind(provider)
                .bind(approval_id)
                .bind(person)
                .bind(&reason)
                .execute(&mut *conn)
                .await?;
                if let Some(i) = p.frame_target() {
                    let note = instruct.map_or(reason.clone(), |t| format!("{reason}\n\n{t}"));
                    action_result(
                        conn,
                        i,
                        &p.proposed,
                        approval_id,
                        "rejected",
                        Some(&note),
                        None,
                    )
                    .await?;
                }
                "rejected"
            }
        }
    };
    let approval = get(conn, Side::Provider(provider), approval_id).await?;
    Ok(Outcome::Decided(Box::new(OperatorDecided {
        approval,
        resolution,
        org_id: p.org_id,
    })))
}

// ── the plan the provider sends ──────────────────────────────────────────────────────────────────

/// `POST …/send-plan` — `{title, plan_md}`.
#[derive(Debug, Clone, Deserialize, Serialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct PlanRequest {
    /// A short title (≤ 120 characters).
    pub title: String,
    /// The plan in Markdown (≤ 20 000 characters): scope, milestones, the team, the definition of done. A
    /// plan is scope only — never a commercial term (prices are Ever Now's).
    pub plan_md: String,
}

/// `202` of `send-plan`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct Proposed {
    /// The approval the customer decides.
    pub approval_id: Uuid,
    /// `pending`.
    pub state: String,
    /// It lapses then.
    #[serde(with = "time::serde::rfc3339")]
    #[schema(value_type = String, format = DateTime)]
    pub expires_at: OffsetDateTime,
    /// The older pending plan this one superseded.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub superseded: Option<Uuid>,
}

/// The provider sends a plan for the customer's approval (`subject = plan`, buyer, 7 days); an
/// older pending plan is superseded. Locks the pending plans before the engagement (the order a decision
/// takes). Returns the answer and the engagement's org.
pub async fn send_plan(
    conn: &mut PgConnection,
    provider: Uuid,
    engagement: Uuid,
    req: &PlanRequest,
    lifetime: time::Duration,
) -> Result<(Proposed, Uuid), ApprovalError> {
    let title = req.title.trim();
    if title.is_empty() || title.chars().count() > 120 {
        return Err(invalid(
            "title",
            "out_of_range",
            "a title of 1–120 characters",
        ));
    }
    if req.plan_md.trim().is_empty() || req.plan_md.chars().count() > 20_000 {
        return Err(invalid(
            "plan_md",
            "out_of_range",
            "a plan of 1–20 000 characters",
        ));
    }
    let older: Option<Uuid> = sqlx::query_scalar(
        "SELECT id FROM approvals WHERE engagement_id = $2 AND provider_id = $1 AND provider_id = ANY (app_provider_ids()) \
           AND subject = 'plan' AND state = 'pending' ORDER BY requested_at DESC LIMIT 1 FOR UPDATE",
    )
    .bind(provider)
    .bind(engagement)
    .fetch_optional(&mut *conn)
    .await?;
    let row: Option<(Uuid, String)> = sqlx::query_as(
        "SELECT org_id, state::text FROM engagements \
         WHERE id = $2 AND provider_id = $1 AND provider_id = ANY (app_provider_ids()) FOR UPDATE",
    )
    .bind(provider)
    .bind(engagement)
    .fetch_optional(&mut *conn)
    .await?;
    let (org, state) = row.ok_or(ApprovalError::NotFound)?;
    if state == "ended" {
        return Err(ApprovalError::InvalidState(
            "the engagement has ended".to_owned(),
        ));
    }
    sqlx::query(
        "UPDATE approvals SET state = 'superseded', decided_at = now() \
         WHERE engagement_id = $2 AND provider_id = $1 AND subject = 'plan' AND state = 'pending'",
    )
    .bind(provider)
    .bind(engagement)
    .execute(&mut *conn)
    .await?;
    let (approval_id, expires_at): (Uuid, OffsetDateTime) = sqlx::query_as(
        "INSERT INTO approvals (engagement_id, org_id, provider_id, subject, proposed_payload, approver_kind, expires_at) \
         VALUES ($2, $3, $1, 'plan', $4, 'buyer', now() + $5) RETURNING id, expires_at",
    )
    .bind(provider)
    .bind(engagement)
    .bind(org)
    .bind(json!({ "title": title, "plan_md": req.plan_md }))
    .bind(lifetime)
    .fetch_one(&mut *conn)
    .await?;
    Ok((
        Proposed {
            approval_id,
            state: "pending".to_owned(),
            expires_at,
            superseded: older,
        },
        org,
    ))
}

// ── the operator console queue ───────────────────────────────────────────────────────────────────

/// A needs-a-look item of the provider's console queue (api-spec §5A.5).
#[derive(Debug, Clone, PartialEq, Serialize, ToSchema)]
pub struct QueueItem {
    /// Id.
    pub id: Uuid,
    /// `approval` | `stuck` | `question` | `pr_review` | `alert` …
    pub kind: String,
    /// `P0` … `P3`.
    pub priority: String,
    /// `critical` | `warn` | `info`.
    pub severity: String,
    /// One line.
    pub title: String,
    /// More (≤ 600 characters).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// `open` | `in_progress` | `pending_cosign` | `waiting_client` | `snoozed` | `resolved` | `superseded`.
    pub state: String,
    /// The engagement.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub engagement: Option<ApprovalEngagement>,
    /// The instance.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub instance_id: Option<Uuid>,
    /// The approval behind it (`kind = approval`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub approval_id: Option<Uuid>,
    /// Claimed by the caller.
    pub claimed_by_me: bool,
    /// Claimed by somebody (a claim lapses after 10 minutes).
    pub claimed: bool,
    /// Raised.
    #[serde(with = "time::serde::rfc3339")]
    #[schema(value_type = String, format = DateTime)]
    pub raised_at: OffsetDateTime,
    /// The SLA deadline.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(with = "time::serde::rfc3339::option")]
    #[schema(value_type = Option<String>, format = DateTime)]
    pub sla_due_at: Option<OffsetDateTime>,
    /// The approval (detail read only).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub approval: Option<Approval>,
}

/// How long a claim holds an item for one operator (operator-console spec: a soft claim).
pub const CLAIM_LAPSE: &str = "10 minutes";

const OPEN: &str = "('open','in_progress','pending_cosign','waiting_client','snoozed')";

const QUEUE_COLUMNS: &str = "n.id, n.kind, n.priority, n.severity, n.title, n.detail, n.state, n.engagement_id, \
    e.code AS engagement_code, n.instance_id, n.approval_id, \
    CASE WHEN n.claimed_at > now() - interval '10 minutes' THEN n.claimed_by END AS claimed_by, \
    n.raised_at, n.sla_due_at";

fn queue_row(r: &PgRow, me: Uuid) -> Result<QueueItem, sqlx::Error> {
    let claimed_by: Option<Uuid> = r.try_get("claimed_by")?;
    let engagement = match (
        r.try_get::<Option<Uuid>, _>("engagement_id")?,
        r.try_get::<Option<String>, _>("engagement_code")?,
    ) {
        (Some(id), Some(code)) => Some(ApprovalEngagement { id, code }),
        _ => None,
    };
    Ok(QueueItem {
        id: r.try_get("id")?,
        kind: r.try_get("kind")?,
        priority: r.try_get("priority")?,
        severity: r.try_get("severity")?,
        title: r.try_get("title")?,
        detail: r.try_get("detail")?,
        state: r.try_get("state")?,
        engagement,
        instance_id: r.try_get("instance_id")?,
        approval_id: r.try_get("approval_id")?,
        claimed_by_me: claimed_by == Some(me),
        claimed: claimed_by.is_some(),
        raised_at: r.try_get("raised_at")?,
        sla_due_at: r.try_get("sla_due_at")?,
        approval: None,
    })
}

/// `?state&kind&engagement`.
#[derive(Debug, Default, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct QueueFilter {
    /// `open` (default: every open state) | `all`.
    pub state: Option<String>,
    /// One kind (`approval` …).
    pub kind: Option<String>,
    /// One engagement.
    pub engagement: Option<Uuid>,
}

/// The provider's queue (priority, then SLA; at most 200).
pub async fn queue(
    conn: &mut PgConnection,
    provider: Uuid,
    me: Uuid,
    f: &QueueFilter,
) -> Result<Vec<QueueItem>, ApprovalError> {
    let open = match f.state.as_deref() {
        None | Some("open") => true,
        Some("all") => false,
        _ => return Err(invalid("state", "enum_invalid", "state is open or all")),
    };
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {QUEUE_COLUMNS} FROM needs_a_look_items n LEFT JOIN engagements e ON e.id = n.engagement_id \
         WHERE n.provider_id = $1 AND n.provider_id = ANY (app_provider_ids()) \
           AND ($2 = false OR n.state IN {OPEN}) AND ($3::text IS NULL OR n.kind = $3) \
           AND ($4::uuid IS NULL OR n.engagement_id = $4) \
         ORDER BY n.priority, n.sla_due_at NULLS LAST, n.raised_at, n.id LIMIT 200"
    )))
    .bind(provider)
    .bind(open)
    .bind(&f.kind)
    .bind(f.engagement)
    .fetch_all(&mut *conn)
    .await?;
    rows.iter()
        .map(|r| queue_row(r, me))
        .collect::<Result<_, _>>()
        .map_err(Into::into)
}

/// One queue item with its approval.
pub async fn queue_item(
    conn: &mut PgConnection,
    provider: Uuid,
    me: Uuid,
    id: Uuid,
) -> Result<QueueItem, ApprovalError> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {QUEUE_COLUMNS} FROM needs_a_look_items n LEFT JOIN engagements e ON e.id = n.engagement_id \
         WHERE n.provider_id = $1 AND n.provider_id = ANY (app_provider_ids()) AND n.id = $2"
    )))
    .bind(provider)
    .bind(id)
    .fetch_optional(&mut *conn)
    .await?
    .ok_or(ApprovalError::NotFound)?;
    let mut item = queue_row(&row, me)?;
    if let Some(a) = item.approval_id {
        item.approval = Some(get(conn, Side::Provider(provider), a).await?);
    }
    Ok(item)
}

/// Claims an open item for the caller (`409` while another operator's claim holds — 10 minutes).
pub async fn claim(
    conn: &mut PgConnection,
    provider: Uuid,
    me: Uuid,
    id: Uuid,
) -> Result<QueueItem, ApprovalError> {
    let row: Option<(String, Option<Uuid>)> = sqlx::query_as(
        "SELECT state, CASE WHEN claimed_at > now() - interval '10 minutes' THEN claimed_by END \
         FROM needs_a_look_items \
         WHERE id = $2 AND provider_id = $1 AND provider_id = ANY (app_provider_ids()) FOR UPDATE",
    )
    .bind(provider)
    .bind(id)
    .fetch_optional(&mut *conn)
    .await?;
    let (state, holder) = row.ok_or(ApprovalError::NotFound)?;
    if !["open", "in_progress", "snoozed"].contains(&state.as_str()) {
        return Err(ApprovalError::InvalidState(format!("the item is {state}")));
    }
    if holder.is_some_and(|h| h != me) {
        return Err(ApprovalError::InvalidState(
            "another operator holds this item".to_owned(),
        ));
    }
    sqlx::query(
        "UPDATE needs_a_look_items SET state = 'in_progress', claimed_by = $3, claimed_at = now(), \
           snoozed_until = NULL WHERE id = $2 AND provider_id = $1",
    )
    .bind(provider)
    .bind(id)
    .bind(me)
    .execute(&mut *conn)
    .await?;
    queue_item(conn, provider, me, id).await
}

/// The approval behind an open approval item the caller may act on (`409` for another kind, a closed
/// item, or an item another operator's live claim holds).
pub async fn item_approval(
    conn: &mut PgConnection,
    provider: Uuid,
    me: Uuid,
    id: Uuid,
) -> Result<Uuid, ApprovalError> {
    let row: Option<(String, Option<Uuid>, Option<Uuid>)> = sqlx::query_as(
        "SELECT state, approval_id, CASE WHEN claimed_at > now() - interval '10 minutes' THEN claimed_by END \
         FROM needs_a_look_items \
         WHERE id = $2 AND provider_id = $1 AND provider_id = ANY (app_provider_ids()) FOR UPDATE",
    )
    .bind(provider)
    .bind(id)
    .fetch_optional(&mut *conn)
    .await?;
    let (state, approval, holder) = row.ok_or(ApprovalError::NotFound)?;
    let Some(approval) = approval else {
        return Err(ApprovalError::InvalidState(
            "this item carries no approval".to_owned(),
        ));
    };
    if !["open", "in_progress", "snoozed"].contains(&state.as_str()) {
        return Err(ApprovalError::InvalidState(format!("the item is {state}")));
    }
    if holder.is_some_and(|h| h != me) {
        return Err(ApprovalError::InvalidState(
            "another operator holds this item".to_owned(),
        ));
    }
    Ok(approval)
}

/// Closes an item after its approval was decided (`resolved` with the resolution, or `waiting_client`
/// when the review forwarded it to the customer).
pub async fn settle_item(
    conn: &mut PgConnection,
    provider: Uuid,
    id: Uuid,
    me: Uuid,
    resolution: &str,
    reason: Option<&str>,
) -> Result<(), ApprovalError> {
    if resolution == "forwarded_to_client" {
        sqlx::query(
            "UPDATE needs_a_look_items SET state = 'waiting_client', claimed_by = coalesce(claimed_by, $3) \
             WHERE id = $2 AND provider_id = $1",
        )
        .bind(provider)
        .bind(id)
        .bind(me)
        .execute(&mut *conn)
        .await?;
    } else {
        sqlx::query(
            "UPDATE needs_a_look_items SET state = 'resolved', resolution = $3, resolution_reason = $4, \
               resolved_by = $5, resolved_at = coalesce(resolved_at, now()) WHERE id = $2 AND provider_id = $1",
        )
        .bind(provider)
        .bind(id)
        .bind(resolution)
        .bind(reason)
        .bind(me)
        .execute(&mut *conn)
        .await?;
    }
    Ok(())
}

/// The caller's person in the provider and whether the caller is an owner / admin (decides any item).
/// `None` for a member without a person — an owner who is not an operator.
pub async fn person_of(
    conn: &mut PgConnection,
    provider: Uuid,
    user: Uuid,
) -> Result<Option<(Uuid, bool)>, sqlx::Error> {
    let row: Option<(Option<Uuid>, bool)> = sqlx::query_as(
        "SELECT (array_agg(person_id ORDER BY role = 'operator' DESC) FILTER (WHERE person_id IS NOT NULL))[1], \
           bool_or(role IN ('provider_owner','provider_admin')) \
         FROM provider_members WHERE provider_id = $1 AND user_id = $2 AND archived_at IS NULL",
    )
    .bind(provider)
    .bind(user)
    .fetch_optional(conn)
    .await?;
    Ok(row.and_then(|(p, admin)| p.map(|p| (p, admin))))
}
