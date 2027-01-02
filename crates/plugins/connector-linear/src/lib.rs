// SPDX-License-Identifier: Apache-2.0
//! The Linear connector (connector-gateway-spec §6.4): one OAuth app per agent profile (`actor=app`, so the agent is
//! assignable and mentionable as itself), app-level webhooks, GraphQL mutations.
//!
//! **Inbound.** `Linear-Signature` = hex HMAC-SHA256(the app's webhook secret, the raw body), checked in constant time
//! before the body is parsed; the body's `webhookTimestamp` (ms) must lie within 60 s of now; the dedupe key is
//! `linear:{Linear-Delivery}` (an over-long or unusual id is hashed; without the header, the body's SHA-256 — never
//! `webhookId`, which names the webhook and is the same for every delivery). An issue assigned (or delegated) to one of
//! the app's agent users is `tracker.issue_assigned`, the reverse `tracker.issue_unassigned`; a state change
//! `tracker.issue_state_changed`; a comment `tracker.issue_commented`, or `tracker.comment_mention` when it names an
//! agent user. The workspace is the Linear organization, the conversation the team, the thread and item the issue.
//!
//! **Outbound.** Every write stays inside the **target**: the issue is the target's item (never a payload field) and
//! Linear must confirm it belongs to the target's team — Linear issue ids span the workspace and a route names one team
//! — and a new issue goes to the target's team. Each operation runs exactly what its kind was derived from (§5.2,
//! [`KindFacts::with_payload`]): `tracker.comment` / `system.disclose` / `chat.ack`-style acks and a `response` agent
//! activity → `commentCreate` (a progress activity is refused: it is never a comment); `tracker.transition` →
//! `issueUpdate {stateId}` with a state of exactly `to_state_type` in the team (a `to_state_id` of another type or
//! team is refused); `tracker.label` adds only (`label.add`; removals are `tracker.update_issue`'s
//! `fields.remove_labels`, `issue.update`); `tracker.assign`, `tracker.update_issue` → `issueUpdate`;
//! `tracker.create_issue` → `issueCreate`. Answers: 2xx with GraphQL `errors` → refused; 401 / 403 → unauthorized;
//! 429 / 5xx / transport → retry (honouring `Retry-After`); an answer over 10 MiB → refused (§11.4).
//!
//! Facts as of 2026-10 (connector-gateway-spec A6, "verify"): https://developers.linear.app/docs/graphql/webhooks
//! (signature, `webhookTimestamp`), https://developers.linear.app/docs/oauth/authentication (authorize, token,
//! `actor=app`).

use std::time::Duration;

use async_trait::async_trait;
use ever_ops_connector_api::action::{ActionOp, KindFacts};
use ever_ops_connector_api::event::{
    Conversation, EventKind, ExternalActor, ItemKind, ItemRef, NormalisedEvent, Payload, StateRef,
    TrackerIssue,
};
use ever_ops_connector_api::plugin::{
    AgentIdentity, AppContext, AppSecrets, ConnectorPlugin, ExecAction, ExecError, ExecResult,
    IngestError, IngressOutcome, IngressRequest, InstallGrant, Secret,
};
use ever_ops_connector_api::tool::Tool;
use ever_ops_plugin_api::Plugin;
use hmac::{Hmac, Mac};
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};
use time::OffsetDateTime;

/// How far a delivery's `webhookTimestamp` may be from now.
pub const WINDOW_SECS: i64 = 60;

/// The largest answer read from Linear (connector-gateway-spec §11.4).
pub const RESPONSE_CAP: usize = 10 << 20;

/// The longest `Linear-Delivery` kept as sent (Linear sends a UUID); a longer or unusual one is hashed.
const DELIVERY_ID_MAX: usize = 64;

/// The scopes the app asks for (§6.4).
pub const SCOPES: &str = "read,write,issues:create,comments:create,app:assignable,app:mentionable";

/// The scopes an install must grant: without them the agent cannot write, be assigned or be mentioned as itself (§6.4).
pub const REQUIRED_SCOPES: [&str; 3] = ["write", "app:assignable", "app:mentionable"];

/// Where Linear is (overridable for the local double).
#[derive(Debug, Clone)]
pub struct LinearConfig {
    /// The API (`https://api.linear.app`): `/graphql`, `/oauth/token`.
    pub api_url: String,
    /// The browser side (`https://linear.app`): `/oauth/authorize`.
    pub oauth_url: String,
}

impl Default for LinearConfig {
    fn default() -> Self {
        Self {
            api_url: "https://api.linear.app".to_owned(),
            oauth_url: "https://linear.app".to_owned(),
        }
    }
}

/// The Linear plugin.
#[derive(Clone)]
pub struct Linear {
    cfg: LinearConfig,
    http: reqwest::Client,
}

impl std::fmt::Debug for Linear {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Linear")
            .field("api_url", &self.cfg.api_url)
            .finish_non_exhaustive()
    }
}

impl Linear {
    /// A plugin for `cfg`.
    ///
    /// # Errors
    /// The HTTP client cannot be built.
    pub fn new(cfg: &LinearConfig) -> Result<Self, String> {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(15))
            .connect_timeout(Duration::from_secs(5))
            .redirect(reqwest::redirect::Policy::none())
            .user_agent(concat!("ever-ops-gateway/", env!("CARGO_PKG_VERSION")))
            .build()
            .map_err(|e| e.to_string())?;
        Ok(Self {
            cfg: LinearConfig {
                api_url: cfg.api_url.trim_end_matches('/').to_owned(),
                oauth_url: cfg.oauth_url.trim_end_matches('/').to_owned(),
            },
            http,
        })
    }

    async fn graphql(
        &self,
        token: &Secret,
        query: &str,
        variables: Value,
    ) -> Result<Value, ExecError> {
        let res = self
            .http
            .post(format!("{}/graphql", self.cfg.api_url))
            .bearer_auth(token.expose())
            .json(&json!({ "query": query, "variables": variables }))
            .send()
            .await
            .map_err(|e| ExecError::Retry {
                detail: format!("linear: {}", e.without_url()),
                retry_after: None,
            })?;
        let status = res.status();
        let retry_after = res
            .headers()
            .get("retry-after")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.parse::<u64>().ok())
            .map(Duration::from_secs);
        let body: Value = serde_json::from_slice(&read_capped(res).await?).unwrap_or(Value::Null);
        if status == reqwest::StatusCode::UNAUTHORIZED || status == reqwest::StatusCode::FORBIDDEN {
            return Err(ExecError::Unauthorized(format!("linear answered {status}")));
        }
        if status == reqwest::StatusCode::TOO_MANY_REQUESTS || status.is_server_error() {
            return Err(ExecError::Retry {
                detail: format!("linear answered {status}"),
                retry_after,
            });
        }
        if !status.is_success() {
            return Err(ExecError::Refused {
                code: format!("http_{}", status.as_u16()),
                detail: first_error(&body),
            });
        }
        if let Some(errors) = body.get("errors").and_then(Value::as_array)
            && !errors.is_empty()
        {
            let ratelimited = errors.iter().any(|e| {
                e.pointer("/extensions/code").and_then(Value::as_str) == Some("RATELIMITED")
            });
            if ratelimited {
                return Err(ExecError::Retry {
                    detail: "linear: rate limited".to_owned(),
                    retry_after,
                });
            }
            return Err(ExecError::Refused {
                code: "graphql".to_owned(),
                detail: first_error(&body),
            });
        }
        Ok(body.get("data").cloned().unwrap_or(Value::Null))
    }

    async fn state_id(
        &self,
        token: &Secret,
        team: &str,
        state_type: &str,
    ) -> Result<String, ExecError> {
        let data = self
            .graphql(
                token,
                "query States($team: ID!, $type: String!) { workflowStates(filter: { team: { id: { eq: $team } }, type: { eq: $type } }) { nodes { id name type } } }",
                json!({ "team": team, "type": state_type }),
            )
            .await?;
        data.pointer("/workflowStates/nodes/0/id")
            .and_then(Value::as_str)
            .map(ToOwned::to_owned)
            .ok_or_else(|| ExecError::Refused {
                code: "state_unknown".to_owned(),
                detail: format!("the team has no `{state_type}` state"),
            })
    }

    /// The action's issue and team: the target's item (never a payload field) once Linear confirms it belongs to the
    /// target's team. Linear issue ids span the workspace and a route names one team, so another team's issue is
    /// refused.
    async fn routed_issue(
        &self,
        token: &Secret,
        action: &ExecAction,
    ) -> Result<(String, String), ExecError> {
        let issue = action
            .target
            .item
            .clone()
            .filter(|i| !i.is_empty())
            .ok_or_else(|| invalid("the target names no issue"))?;
        if text(&action.payload, "issue_ref").is_some_and(|r| r != issue) {
            return Err(invalid("issue_ref is not the target's issue"));
        }
        let team = target_team(action)?;
        let data = self
            .graphql(
                token,
                "query IssueTeam($id: String!) { issue(id: $id) { id team { id } } }",
                json!({ "id": issue }),
            )
            .await?;
        if data.pointer("/issue/team/id").and_then(Value::as_str) != Some(team.as_str()) {
            return Err(outside_route("the issue is not in the routed team"));
        }
        Ok((issue, team))
    }

    /// The state a transition goes to: of exactly its `to_state_type` (what its kind was derived from, §5.2) and in
    /// the routed team — a `to_state_id` is checked against both, else the team's state of that type.
    async fn transition_state(
        &self,
        token: &Secret,
        payload: &Value,
        team: &str,
    ) -> Result<String, ExecError> {
        let ty =
            text(payload, "to_state_type").ok_or_else(|| invalid("to_state_type is required"))?;
        let Some(id) = text(payload, "to_state_id") else {
            return self.state_id(token, team, &ty).await;
        };
        let data = self
            .graphql(
                token,
                "query State($id: String!) { workflowState(id: $id) { id type team { id } } }",
                json!({ "id": id }),
            )
            .await?;
        if data
            .pointer("/workflowState/team/id")
            .and_then(Value::as_str)
            != Some(team)
        {
            return Err(outside_route("the state is not the routed team's"));
        }
        if data.pointer("/workflowState/type").and_then(Value::as_str) != Some(ty.as_str()) {
            return Err(invalid(&format!("to_state_id is not a `{ty}` state")));
        }
        Ok(id)
    }
}

/// A body read up to [`RESPONSE_CAP`] (§11.4: a larger answer is refused, never buffered whole).
async fn read_capped(mut res: reqwest::Response) -> Result<Vec<u8>, ExecError> {
    let too_large = || ExecError::Refused {
        code: "response_too_large".to_owned(),
        detail: format!("linear answered more than {} MiB", RESPONSE_CAP >> 20),
    };
    if res
        .content_length()
        .is_some_and(|n| n > RESPONSE_CAP as u64)
    {
        return Err(too_large());
    }
    let mut out = Vec::new();
    while let Some(chunk) = res.chunk().await.map_err(|e| ExecError::Retry {
        detail: format!("linear: {}", e.without_url()),
        retry_after: None,
    })? {
        if out.len() + chunk.len() > RESPONSE_CAP {
            return Err(too_large());
        }
        out.extend_from_slice(&chunk);
    }
    Ok(out)
}

fn invalid(detail: &str) -> ExecError {
    ExecError::Refused {
        code: "payload_invalid".to_owned(),
        detail: detail.to_owned(),
    }
}

fn outside_route(detail: &str) -> ExecError {
    ExecError::Refused {
        code: "target_outside_route".to_owned(),
        detail: detail.to_owned(),
    }
}

/// The routed team (the target's conversation).
fn target_team(action: &ExecAction) -> Result<String, ExecError> {
    action
        .target
        .conversation
        .clone()
        .filter(|t| !t.is_empty())
        .ok_or_else(|| invalid("the target names no team (the route's conversation)"))
}

/// A non-empty list of ids (strings of 1–128 characters).
fn ids(v: Option<&Value>) -> Option<Vec<String>> {
    let out = v?
        .as_array()?
        .iter()
        .map(|x| {
            x.as_str()
                .filter(|s| !s.is_empty() && s.len() <= 128)
                .map(ToOwned::to_owned)
        })
        .collect::<Option<Vec<String>>>()?;
    (!out.is_empty()).then_some(out)
}

/// The delivery's dedupe id: `Linear-Delivery` as sent when it is short and plain, else `h-` + its SHA-256; without
/// the header, `b-` + the body's SHA-256 (a redelivery of the same bytes is still one event). The hashed forms are
/// longer than any id kept as sent, so they never collide with one.
fn delivery_id(req: &IngressRequest) -> String {
    match req.header("linear-delivery").map(str::trim) {
        Some(d)
            if !d.is_empty()
                && d.len() <= DELIVERY_ID_MAX
                && d.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_') =>
        {
            d.to_owned()
        }
        Some(d) if !d.is_empty() => format!("h-{}", hex::encode(Sha256::digest(d.as_bytes()))),
        _ => format!("b-{}", hex::encode(Sha256::digest(&req.body))),
    }
}

fn first_error(body: &Value) -> String {
    body.pointer("/errors/0/message")
        .and_then(Value::as_str)
        .unwrap_or("no detail")
        .chars()
        .take(200)
        .collect()
}

fn text(v: &Value, key: &str) -> Option<String> {
    v.get(key).and_then(Value::as_str).map(ToOwned::to_owned)
}

fn signature_ok(secret: &str, signature: &str, body: &[u8]) -> bool {
    let Ok(expected) = hex::decode(signature.trim()) else {
        return false;
    };
    let Ok(mut mac) = Hmac::<Sha256>::new_from_slice(secret.as_bytes()) else {
        return false;
    };
    mac.update(body);
    mac.verify_slice(&expected).is_ok()
}

/// The scopes a token answer names: one string, or a list (the apps Linear registered before December 2023).
fn granted_scopes(answer: &Value) -> Vec<String> {
    let words = |s: &str| -> Vec<String> {
        s.split([',', ' '])
            .filter(|x| !x.is_empty())
            .map(ToOwned::to_owned)
            .collect()
    };
    match answer.get("scope") {
        Some(Value::String(s)) => words(s),
        Some(Value::Array(list)) => list
            .iter()
            .filter_map(Value::as_str)
            .flat_map(words)
            .collect(),
        _ => Vec::new(),
    }
}

/// The team an issue belongs to.
fn team_of(issue: &Value) -> String {
    text(issue, "teamId")
        .or_else(|| {
            issue
                .pointer("/team/id")
                .and_then(Value::as_str)
                .map(ToOwned::to_owned)
        })
        .unwrap_or_default()
}

fn issue_of(data: &Value) -> TrackerIssue {
    let state = data
        .get("state")
        .filter(|s| s.is_object())
        .map(|s| StateRef {
            id: text(s, "id").unwrap_or_default(),
            name: text(s, "name").unwrap_or_default(),
            state_type: text(s, "type").unwrap_or_default(),
        });
    let mut assignees = Vec::new();
    for key in ["assigneeId", "delegateId"] {
        if let Some(a) = text(data, key) {
            assignees.push(a);
        }
    }
    TrackerIssue {
        issue_id: text(data, "id").unwrap_or_default(),
        identifier: text(data, "identifier"),
        title: text(data, "title").unwrap_or_default(),
        description: text(data, "description"),
        state,
        priority: data.get("priority").map(ToString::to_string),
        labels: data
            .get("labels")
            .and_then(Value::as_array)
            .map(|ls| ls.iter().filter_map(|l| text(l, "name")).collect())
            .unwrap_or_default(),
        assignees,
        url: text(data, "url"),
        changed_fields: Vec::new(),
    }
}

impl Plugin for Linear {
    fn id(&self) -> &'static str {
        "connector-linear"
    }
}

#[async_trait]
impl ConnectorPlugin for Linear {
    fn tool(&self) -> Tool {
        Tool::Linear
    }

    fn verify(
        &self,
        secrets: &AppSecrets,
        req: &IngressRequest,
        now: OffsetDateTime,
    ) -> Result<(), IngestError> {
        let secret = secrets
            .webhook_secret
            .as_ref()
            .ok_or(IngestError::NotConfigured)?;
        let signature = req
            .header("linear-signature")
            .ok_or(IngestError::Signature("Linear-Signature missing"))?;
        if !signature_ok(secret.expose(), signature, &req.body) {
            return Err(IngestError::Signature("Linear-Signature does not verify"));
        }
        // the bytes are Linear's: only now is the body read, for its timestamp
        let body: Value =
            serde_json::from_slice(&req.body).map_err(|e| IngestError::Malformed(e.to_string()))?;
        let ts_ms = body
            .get("webhookTimestamp")
            .and_then(Value::as_i64)
            .ok_or(IngestError::Stale)?;
        if (now.unix_timestamp() - ts_ms / 1000).abs() > WINDOW_SECS {
            return Err(IngestError::Stale);
        }
        Ok(())
    }

    #[allow(
        clippy::too_many_lines,
        reason = "one webhook shape, in Linear's order"
    )]
    fn ingest(
        &self,
        ctx: &AppContext<'_>,
        req: &IngressRequest,
    ) -> Result<IngressOutcome, IngestError> {
        self.verify(ctx.secrets, req, ctx.now)?;
        let body: Value =
            serde_json::from_slice(&req.body).map_err(|e| IngestError::Malformed(e.to_string()))?;
        let delivery = delivery_id(req);
        let action = text(&body, "action").unwrap_or_default();
        let kind_of_body = text(&body, "type").unwrap_or_default();
        let data = body.get("data").cloned().unwrap_or(Value::Null);
        let from = body.get("updatedFrom").cloned().unwrap_or(Value::Null);
        let org = text(&body, "organizationId")
            .ok_or_else(|| IngestError::Malformed("no organizationId".to_owned()))?;
        // an agent session names no `actor`: the follow-up's author, or the person responsible for the session
        let (actor_v, actor_type) = if kind_of_body == "AgentSessionEvent" {
            let person = body
                .pointer("/agentActivity/user")
                .or_else(|| body.pointer("/agentSession/creator"))
                .filter(|p| p.is_object());
            (person, person.map(|_| "user".to_owned()))
        } else {
            let actor = body.get("actor");
            (actor, actor.and_then(|a| text(a, "type")))
        };
        let actor = ExternalActor {
            external_id: actor_v.and_then(|a| text(a, "id")),
            display_name: actor_v
                .and_then(|a| text(a, "name"))
                .unwrap_or_else(|| "Linear".to_owned()),
            is_bot: actor_type.as_deref().is_some_and(|t| t != "user"),
            // a person acting in the organization's own webhook is one of its users (Linear has no external
            // members; guests are scoped to teams the webhook does not widen)
            workspace_member: actor_type.as_deref() == Some("user"),
        };
        if actor
            .external_id
            .as_ref()
            .is_some_and(|id| ctx.own_user_ids.contains(id) || ctx.agent_user_ids.contains(id))
        {
            return Ok(IngressOutcome::Ignored {
                reason: "our own change",
            });
        }
        let is_agent =
            |id: &Option<String>| id.as_ref().is_some_and(|i| ctx.agent_user_ids.contains(i));
        let occurred_at = text(&body, "createdAt").and_then(|s| {
            OffsetDateTime::parse(&s, &time::format_description::well_known::Rfc3339).ok()
        });
        let base = |kind: EventKind,
                    team: String,
                    issue: &TrackerIssue,
                    payload: Payload,
                    addressed: Vec<String>| {
            NormalisedEvent {
                kind,
                idempotency_key: format!("linear:{delivery}:{}", kind.as_str()),
                provider_event_id: Some(delivery.clone()),
                workspace: org.clone(),
                actor: actor.clone(),
                conversation: Conversation {
                    conversation: team,
                    thread: Some(issue.issue_id.clone()),
                    item: Some(ItemRef {
                        kind: ItemKind::Issue,
                        id: issue.issue_id.clone(),
                        number: None,
                        identifier: issue.identifier.clone(),
                        title: Some(issue.title.clone()),
                        url: issue.url.clone(),
                    }),
                },
                payload,
                occurred_at,
                source_url: issue.url.clone(),
                addressed,
            }
        };
        let mut events = Vec::new();
        match kind_of_body.as_str() {
            "Issue" => {
                let mut issue = issue_of(&data);
                let team = team_of(&data);
                if let Some(obj) = from.as_object() {
                    issue.changed_fields = obj.keys().cloned().collect();
                }
                let now_agents: Vec<String> = issue
                    .assignees
                    .iter()
                    .filter(|a| is_agent(&Some((*a).clone())))
                    .cloned()
                    .collect();
                let assignment_changed = action == "create"
                    || from.get("assigneeId").is_some()
                    || from.get("delegateId").is_some();
                let before: Vec<String> = ["assigneeId", "delegateId"]
                    .iter()
                    .filter_map(|k| text(&from, k))
                    .filter(|a| is_agent(&Some(a.clone())))
                    .collect();
                if action == "remove" {
                    events.push(base(
                        EventKind::TrackerIssueDeleted,
                        team,
                        &issue,
                        Payload::TrackerIssue(issue.clone()),
                        vec![],
                    ));
                } else {
                    let newly: Vec<String> = now_agents
                        .iter()
                        .filter(|a| !before.contains(a))
                        .cloned()
                        .collect();
                    let dropped: Vec<String> = before
                        .iter()
                        .filter(|a| !now_agents.contains(a))
                        .cloned()
                        .collect();
                    if assignment_changed && !newly.is_empty() {
                        events.push(base(
                            EventKind::TrackerIssueAssigned,
                            team.clone(),
                            &issue,
                            Payload::TrackerIssue(issue.clone()),
                            newly,
                        ));
                    }
                    if !dropped.is_empty() {
                        events.push(base(
                            EventKind::TrackerIssueUnassigned,
                            team.clone(),
                            &issue,
                            Payload::TrackerIssue(issue.clone()),
                            dropped,
                        ));
                    }
                    if from.get("stateId").is_some() {
                        events.push(base(
                            EventKind::TrackerIssueStateChanged,
                            team.clone(),
                            &issue,
                            Payload::TrackerIssue(issue.clone()),
                            vec![],
                        ));
                    }
                    if events.is_empty() {
                        let kind = if action == "create" {
                            EventKind::TrackerIssueCreated
                        } else {
                            EventKind::TrackerIssueUpdated
                        };
                        events.push(base(
                            kind,
                            team,
                            &issue,
                            Payload::TrackerIssue(issue.clone()),
                            vec![],
                        ));
                    }
                }
            }
            "Comment" => {
                if action != "create" {
                    return Ok(IngressOutcome::Ignored {
                        reason: "comment edits and removals are not routed",
                    });
                }
                let issue_v = data.get("issue").cloned().unwrap_or(Value::Null);
                let mut issue = issue_of(&issue_v);
                if issue.issue_id.is_empty() {
                    issue.issue_id = text(&data, "issueId").unwrap_or_default();
                }
                let team = team_of(&issue_v);
                let body_text = text(&data, "body").unwrap_or_default();
                let mentioned: Vec<String> = ctx
                    .agent_user_ids
                    .iter()
                    .filter(|id| body_text.contains(id.as_str()))
                    .cloned()
                    .collect();
                let kind = if mentioned.is_empty() {
                    EventKind::TrackerIssueCommented
                } else {
                    EventKind::TrackerCommentMention
                };
                let payload = Payload::TrackerComment {
                    issue: issue.clone(),
                    comment_id: text(&data, "id").unwrap_or_default(),
                    body: body_text,
                    parent_comment_id: text(&data, "parentId"),
                };
                events.push(base(kind, team, &issue, payload, mentioned));
            }
            "AgentSessionEvent" => {
                if action != "created" && action != "prompted" {
                    return Ok(IngressOutcome::Ignored {
                        reason: "only a new agent session or a follow-up in one is routed",
                    });
                }
                let session = body.get("agentSession").cloned().unwrap_or(Value::Null);
                let session_id = text(&session, "id")
                    .ok_or_else(|| IngestError::Malformed("no agentSession".to_owned()))?;
                let issue_v = session.get("issue").cloned().unwrap_or(Value::Null);
                let issue = issue_of(&issue_v);
                if issue.issue_id.is_empty() {
                    return Ok(IngressOutcome::Ignored {
                        reason: "an agent session outside an issue has no team to route",
                    });
                }
                // it addresses the app user it belongs to, when that is one of ours
                let addressed: Vec<String> = text(&body, "appUserId")
                    .into_iter()
                    .filter(|u| ctx.agent_user_ids.contains(u))
                    .collect();
                let prompt = if action == "prompted" {
                    body.pointer("/agentActivity/content/body")
                        .and_then(Value::as_str)
                        .map(ToOwned::to_owned)
                } else {
                    text(&body, "promptContext")
                };
                let payload = Payload::AgentSession {
                    session_id,
                    issue: issue.clone(),
                    prompt,
                    action: action.clone(),
                };
                events.push(base(
                    EventKind::TrackerAgentSession,
                    team_of(&issue_v),
                    &issue,
                    payload,
                    addressed,
                ));
            }
            "OAuthApp" | "OAuthAppRevoked" => {
                events.push(NormalisedEvent {
                    kind: EventKind::SystemConnectionRevoked,
                    idempotency_key: format!("linear:{delivery}"),
                    provider_event_id: Some(delivery.clone()),
                    workspace: org.clone(),
                    actor: actor.clone(),
                    conversation: Conversation {
                        conversation: org.clone(),
                        thread: None,
                        item: None,
                    },
                    payload: Payload::SystemConnection {
                        reason: "oauth_revoked".to_owned(),
                    },
                    occurred_at,
                    source_url: None,
                    addressed: vec![],
                });
            }
            _ => {
                return Ok(IngressOutcome::Ignored {
                    reason: "unsupported Linear resource",
                });
            }
        }
        Ok(IngressOutcome::Events(events))
    }

    #[allow(
        clippy::too_many_lines,
        reason = "one arm per operation family, in §5.2's order"
    )]
    async fn execute(
        &self,
        credential: &Secret,
        identity: &AgentIdentity,
        action: &ExecAction,
    ) -> Result<ExecResult, ExecError> {
        let p = &action.payload;
        match action.op {
            ActionOp::TrackerComment
            | ActionOp::SystemDisclose
            | ActionOp::ChatAck
            | ActionOp::TrackerAgentActivity => {
                // a progress activity is `message.progress`, never a comment: only a `response` is posted
                if action.op == ActionOp::TrackerAgentActivity
                    && !KindFacts::default()
                        .with_payload(action.op, p)
                        .activity_is_response
                {
                    return Err(ExecError::Refused {
                        code: "activity_unsupported".to_owned(),
                        detail: "only a `response` activity is posted (as a comment); progress activities need an \
                                 agent session"
                            .to_owned(),
                    });
                }
                let body = text(p, "body")
                    .or_else(|| text(p, "text"))
                    .ok_or_else(|| invalid("body is required"))?;
                let (issue, _) = self.routed_issue(credential, action).await?;
                let mut input = json!({ "issueId": issue, "body": body });
                if let Some(parent) = text(p, "parent_comment_id") {
                    input["parentId"] = json!(parent);
                }
                let data = self
                    .graphql(
                        credential,
                        "mutation CommentCreate($input: CommentCreateInput!) { commentCreate(input: $input) { success comment { id url } } }",
                        json!({ "input": input }),
                    )
                    .await?;
                Ok(ExecResult {
                    provider_ref: data
                        .pointer("/commentCreate/comment/id")
                        .and_then(Value::as_str)
                        .map(ToOwned::to_owned),
                    url: data
                        .pointer("/commentCreate/comment/url")
                        .and_then(Value::as_str)
                        .map(ToOwned::to_owned),
                })
            }
            ActionOp::TrackerTransition
            | ActionOp::TrackerAssign
            | ActionOp::TrackerUpdateIssue
            | ActionOp::TrackerLabel => {
                let mut input = serde_json::Map::new();
                match action.op {
                    ActionOp::TrackerTransition => {
                        // the state is resolved below, in the issue's team
                        text(p, "to_state_type")
                            .ok_or_else(|| invalid("to_state_type is required"))?;
                    }
                    ActionOp::TrackerAssign => {
                        let assignee = match text(p, "assignee").as_deref() {
                            Some("unassign") => Value::Null,
                            Some("self") | None => json!(identity.external_user_id),
                            Some(user) => json!(user),
                        };
                        input.insert("assigneeId".to_owned(), assignee);
                    }
                    ActionOp::TrackerLabel => {
                        // `label.add` adds: a removal changes the issue (`tracker.update_issue`, `issue.update`)
                        match p.get("remove") {
                            None | Some(Value::Null) => {}
                            Some(Value::Array(r)) if r.is_empty() => {}
                            Some(_) => {
                                return Err(invalid(
                                    "tracker.label only adds labels (label.add); remove them with \
                                     tracker.update_issue fields.remove_labels",
                                ));
                            }
                        }
                        let add = ids(p.get("add"))
                            .ok_or_else(|| invalid("add is a non-empty list of label ids"))?;
                        input.insert("addedLabelIds".to_owned(), json!(add));
                    }
                    _ => {
                        for (from, to) in [
                            ("title", "title"),
                            ("description", "description"),
                            ("priority", "priority"),
                        ] {
                            if let Some(v) = p.pointer(&format!("/fields/{from}")) {
                                input.insert(to.to_owned(), v.clone());
                            }
                        }
                        if let Some(v) = p.pointer("/fields/remove_labels") {
                            let remove = ids(Some(v)).ok_or_else(|| {
                                invalid("fields.remove_labels is a non-empty list of label ids")
                            })?;
                            input.insert("removedLabelIds".to_owned(), json!(remove));
                        }
                        if input.is_empty() {
                            return Err(invalid("fields are required"));
                        }
                    }
                }
                let (issue, team) = self.routed_issue(credential, action).await?;
                if action.op == ActionOp::TrackerTransition {
                    let state = self.transition_state(credential, p, &team).await?;
                    input.insert("stateId".to_owned(), json!(state));
                }
                let data = self
                    .graphql(
                        credential,
                        "mutation IssueUpdate($id: String!, $input: IssueUpdateInput!) { issueUpdate(id: $id, input: $input) { success issue { id url } } }",
                        json!({ "id": issue, "input": Value::Object(input) }),
                    )
                    .await?;
                Ok(ExecResult {
                    provider_ref: data
                        .pointer("/issueUpdate/issue/id")
                        .and_then(Value::as_str)
                        .map(ToOwned::to_owned),
                    url: data
                        .pointer("/issueUpdate/issue/url")
                        .and_then(Value::as_str)
                        .map(ToOwned::to_owned),
                })
            }
            ActionOp::TrackerCreateIssue => {
                // the new issue goes to the routed team; a payload naming another one is refused, never followed
                let team = target_team(action)?;
                if text(p, "project_ref").is_some_and(|r| r != team) {
                    return Err(outside_route("project_ref is not the routed team"));
                }
                let title = text(p, "title").ok_or_else(|| invalid("title is required"))?;
                let input =
                    json!({ "teamId": team, "title": title, "description": text(p, "body") });
                let data = self
                    .graphql(
                        credential,
                        "mutation IssueCreate($input: IssueCreateInput!) { issueCreate(input: $input) { success issue { id identifier url } } }",
                        json!({ "input": input }),
                    )
                    .await?;
                Ok(ExecResult {
                    provider_ref: data
                        .pointer("/issueCreate/issue/id")
                        .and_then(Value::as_str)
                        .map(ToOwned::to_owned),
                    url: data
                        .pointer("/issueCreate/issue/url")
                        .and_then(Value::as_str)
                        .map(ToOwned::to_owned),
                })
            }
            _ => Err(ExecError::Unsupported),
        }
    }

    fn authorize_url(
        &self,
        secrets: &AppSecrets,
        state: &str,
        redirect_uri: &str,
    ) -> Option<String> {
        let client = secrets.client_id.as_deref()?;
        let mut url = url::Url::parse(&format!("{}/oauth/authorize", self.cfg.oauth_url)).ok()?;
        url.query_pairs_mut()
            .append_pair("client_id", client)
            .append_pair("redirect_uri", redirect_uri)
            .append_pair("response_type", "code")
            .append_pair("scope", SCOPES)
            .append_pair("actor", "app")
            .append_pair("state", state)
            .append_pair("prompt", "consent");
        Some(url.into())
    }

    async fn exchange_code(
        &self,
        secrets: &AppSecrets,
        code: &str,
        redirect_uri: &str,
    ) -> Result<InstallGrant, ExecError> {
        let (Some(client), Some(client_secret)) =
            (secrets.client_id.as_deref(), secrets.client_secret.as_ref())
        else {
            return Err(ExecError::Refused {
                code: "app_not_configured".to_owned(),
                detail: "the Linear app has no client id / secret".to_owned(),
            });
        };
        let form = url::form_urlencoded::Serializer::new(String::new())
            .append_pair("grant_type", "authorization_code")
            .append_pair("code", code)
            .append_pair("redirect_uri", redirect_uri)
            .append_pair("client_id", client)
            .append_pair("client_secret", client_secret.expose())
            .finish();
        let res = self
            .http
            .post(format!("{}/oauth/token", self.cfg.api_url))
            .header("content-type", "application/x-www-form-urlencoded")
            .body(form)
            .send()
            .await
            .map_err(|e| ExecError::Retry {
                detail: format!("linear: {}", e.without_url()),
                retry_after: None,
            })?;
        let status = res.status();
        let body: Value = serde_json::from_slice(&read_capped(res).await?).unwrap_or(Value::Null);
        if !status.is_success() {
            return Err(if status.is_server_error() {
                ExecError::Retry {
                    detail: format!("linear token: {status}"),
                    retry_after: None,
                }
            } else {
                ExecError::Refused {
                    code: "code_refused".to_owned(),
                    detail: format!("linear token: {status}"),
                }
            });
        }
        let token = text(&body, "access_token").ok_or_else(|| ExecError::Refused {
            code: "code_refused".to_owned(),
            detail: "no access_token".to_owned(),
        })?;
        // never a panic: an expiry past the calendar's end is no expiry, one before its start is now
        let expires_at = body
            .get("expires_in")
            .and_then(Value::as_i64)
            .and_then(|s| {
                let now = OffsetDateTime::now_utc();
                now.checked_add(time::Duration::seconds(s))
                    .or((s < 0).then_some(now))
            });
        let scopes = granted_scopes(&body);
        let missing: Vec<&str> = REQUIRED_SCOPES
            .into_iter()
            .filter(|r| !scopes.iter().any(|s| s == r))
            .collect();
        if !missing.is_empty() {
            return Err(ExecError::Refused {
                code: "scopes_missing".to_owned(),
                detail: format!("the install did not grant {}", missing.join(", ")),
            });
        }
        let credential = Secret::new(token);
        let who = self
            .graphql(
                &credential,
                "query Who { viewer { id name } organization { id name urlKey } }",
                json!({}),
            )
            .await?;
        let workspace = who
            .pointer("/organization/id")
            .and_then(Value::as_str)
            .ok_or_else(|| ExecError::Refused {
                code: "no_organization".to_owned(),
                detail: "viewer query".to_owned(),
            })?
            .to_owned();
        Ok(InstallGrant {
            workspace,
            workspace_name: who
                .pointer("/organization/name")
                .and_then(Value::as_str)
                .unwrap_or("Linear")
                .to_owned(),
            credential,
            refresh: text(&body, "refresh_token").map(Secret::new),
            expires_at,
            scopes,
            app_user_id: who
                .pointer("/viewer/id")
                .and_then(Value::as_str)
                .map(ToOwned::to_owned),
        })
    }
}

/// Signs a body the way Linear does (tests and the local double).
#[must_use]
pub fn sign(secret: &str, body: &[u8]) -> String {
    let mut mac = Hmac::<Sha256>::new_from_slice(secret.as_bytes())
        .unwrap_or_else(|_| unreachable!("HMAC takes any key"));
    mac.update(body);
    hex::encode(mac.finalize().into_bytes())
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::error::Error;
    use std::sync::{Arc, Mutex, PoisonError};

    use axum::extract::State;
    use axum::routing::post;
    use axum::{Json, Router};
    use ever_ops_connector_api::plugin::Target;

    use super::*;

    type R = Result<(), Box<dyn Error>>;

    const SECRET: &str = "lin_wh_unit_test_secret";

    /// Linear as these tests need it: an issue `iss-<team>-…` belongs to `team-<team>`, a state `st-<team>-<type>` is
    /// that team's state of that type; every GraphQL call is recorded.
    #[derive(Clone, Default)]
    struct Double {
        calls: Arc<Mutex<Vec<Value>>>,
    }

    impl Double {
        fn calls(&self) -> Vec<Value> {
            self.calls
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clone()
        }

        /// The mutations Linear received.
        fn writes(&self) -> Vec<Value> {
            self.calls()
                .into_iter()
                .filter(|c| {
                    c["query"]
                        .as_str()
                        .is_some_and(|q| q.starts_with("mutation"))
                })
                .collect()
        }
    }

    fn team_of(id: &str) -> String {
        format!("team-{}", id.split('-').nth(1).unwrap_or_default())
    }

    async fn graphql(State(d): State<Double>, Json(body): Json<Value>) -> Json<Value> {
        d.calls
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(body.clone());
        let q = body["query"].as_str().unwrap_or_default();
        let v = &body["variables"];
        let id = v["id"].as_str().unwrap_or_default();
        let data = if q.contains("commentCreate") {
            json!({ "commentCreate": { "success": true, "comment": { "id": "c-1", "url": "https://linear.app/c-1" } } })
        } else if q.contains("issueUpdate") {
            json!({ "issueUpdate": { "success": true, "issue": { "id": id, "url": "https://linear.app/i" } } })
        } else if q.contains("issueCreate") {
            json!({ "issueCreate": { "success": true, "issue": { "id": "iss-new", "identifier": "ENG-9", "url": "https://linear.app/n" } } })
        } else if q.contains("workflowStates") {
            let ty = v["type"].as_str().unwrap_or_default();
            let team = v["team"]
                .as_str()
                .unwrap_or_default()
                .trim_start_matches("team-");
            json!({ "workflowStates": { "nodes": [{ "id": format!("st-{team}-{ty}"), "name": ty, "type": ty }] } })
        } else if q.contains("workflowState(") {
            let ty = id.splitn(3, '-').nth(2).unwrap_or_default();
            json!({ "workflowState": { "id": id, "type": ty, "team": { "id": team_of(id) } } })
        } else if q.contains("issue(") {
            json!({ "issue": { "id": id, "team": { "id": team_of(id) } } })
        } else if q.contains("viewer") {
            json!({ "viewer": { "id": "lin-app-user" }, "organization": { "id": "lin-org", "name": "Acme" } })
        } else {
            Value::Null
        };
        Json(json!({ "data": data }))
    }

    /// The token endpoint: the code names the answer (`year`, `forever`, `flood` — 10 MiB and more, no length — and the
    /// scopes: `narrow`, `list`, `silent`).
    async fn token(body: String) -> axum::response::Response {
        use axum::response::IntoResponse as _;
        let expires_in = if body.contains("code=forever") {
            json!(i64::MAX)
        } else {
            json!(31_536_000)
        };
        if body.contains("code=flood") {
            let chunks =
                (0..=(RESPONSE_CAP >> 16)).map(|_| Ok::<_, std::io::Error>(vec![b' '; 1 << 16]));
            return axum::body::Body::from_stream(futures_util::stream::iter(chunks))
                .into_response();
        }
        let scope = if body.contains("code=narrow") {
            json!("read write app:mentionable")
        } else if body.contains("code=list") {
            json!(["read", "write", "app:assignable", "app:mentionable"])
        } else if body.contains("code=silent") {
            Value::Null
        } else {
            json!("read write app:assignable app:mentionable")
        };
        Json(json!({ "access_token": "lin_oauth_unit", "expires_in": expires_in, "scope": scope }))
            .into_response()
    }

    async fn linear() -> Result<(Linear, Double), Box<dyn Error>> {
        let d = Double::default();
        let router = Router::new()
            .route("/graphql", post(graphql))
            .route("/oauth/token", post(token))
            .with_state(d.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let url = format!("http://{}", listener.local_addr()?);
        tokio::spawn(async move {
            let _ = axum::serve(listener, router).await;
        });
        let linear = Linear::new(&LinearConfig {
            api_url: url.clone(),
            oauth_url: url,
        })?;
        Ok((linear, d))
    }

    /// An action on the routed team `team-eng`, at `item`.
    fn action(op: ActionOp, item: Option<&str>, payload: Value) -> ExecAction {
        ExecAction {
            op,
            target: Target {
                workspace: "lin-org".to_owned(),
                conversation: Some("team-eng".to_owned()),
                thread: item.map(ToOwned::to_owned),
                item: item.map(ToOwned::to_owned),
            },
            payload,
            idempotency_key: "k-1".to_owned(),
        }
    }

    fn refused(r: &Result<ExecResult, ExecError>, code: &str) -> bool {
        matches!(r, Err(ExecError::Refused { code: c, .. }) if c == code)
    }

    #[tokio::test]
    async fn writes_stay_on_the_target_issue_inside_the_routed_team() -> R {
        let (linear, d) = linear().await?;
        let (token, me) = (Secret::new("t"), AgentIdentity::default());
        // the payload's issue_ref is never a fallback for the target's item
        let r = linear
            .execute(
                &token,
                &me,
                &action(
                    ActionOp::TrackerComment,
                    None,
                    json!({ "issue_ref": "iss-ops-1", "body": "hi" }),
                ),
            )
            .await;
        assert!(refused(&r, "payload_invalid"), "{r:?}");
        // an issue of another team: Linear issue ids span the workspace, the route names one team
        for op in [
            ActionOp::TrackerComment,
            ActionOp::TrackerAssign,
            ActionOp::SystemDisclose,
        ] {
            let r = linear
                .execute(
                    &token,
                    &me,
                    &action(op, Some("iss-ops-1"), json!({ "body": "hi" })),
                )
                .await;
            assert!(refused(&r, "target_outside_route"), "{op}: {r:?}");
        }
        // a payload issue_ref that disagrees with the target
        let r = linear
            .execute(
                &token,
                &me,
                &action(
                    ActionOp::TrackerComment,
                    Some("iss-eng-1"),
                    json!({ "issue_ref": "iss-ops-1", "body": "hi" }),
                ),
            )
            .await;
        assert!(refused(&r, "payload_invalid"), "{r:?}");
        // a new issue goes to the routed team, never the payload's
        let r = linear
            .execute(
                &token,
                &me,
                &action(
                    ActionOp::TrackerCreateIssue,
                    None,
                    json!({ "project_ref": "team-ops", "title": "x" }),
                ),
            )
            .await;
        assert!(refused(&r, "target_outside_route"), "{r:?}");
        // a state of another team
        let r = linear
            .execute(
                &token,
                &me,
                &action(
                    ActionOp::TrackerTransition,
                    Some("iss-eng-1"),
                    json!({ "to_state_type": "started", "to_state_id": "st-ops-started" }),
                ),
            )
            .await;
        assert!(refused(&r, "target_outside_route"), "{r:?}");
        assert!(
            d.writes().is_empty(),
            "nothing was written: {:?}",
            d.writes()
        );

        // controls: inside the route each goes through, on the target's issue and team
        let r = linear
            .execute(
                &token,
                &me,
                &action(
                    ActionOp::TrackerComment,
                    Some("iss-eng-1"),
                    json!({ "issue_ref": "iss-eng-1", "body": "hi" }),
                ),
            )
            .await;
        assert!(r.is_ok(), "{r:?}");
        let r = linear
            .execute(
                &token,
                &me,
                &action(
                    ActionOp::TrackerCreateIssue,
                    None,
                    json!({ "project_ref": "team-eng", "title": "x" }),
                ),
            )
            .await;
        assert!(r.is_ok(), "{r:?}");
        let w = d.writes();
        assert_eq!(w.len(), 2, "{w:?}");
        assert_eq!(w[0]["variables"]["input"]["issueId"], "iss-eng-1");
        assert_eq!(w[1]["variables"]["input"]["teamId"], "team-eng");
        Ok(())
    }

    #[tokio::test]
    async fn each_operation_runs_exactly_what_its_kind_was_derived_from() -> R {
        let (linear, d) = linear().await?;
        let (token, me) = (Secret::new("t"), AgentIdentity::default());
        let on = |op, payload| action(op, Some("iss-eng-1"), payload);
        // a progress activity (`message.progress`, class A) is never posted as a comment
        for payload in [
            json!({ "type": "thought", "body": "x" }),
            json!({ "body": "x" }),
        ] {
            let r = linear
                .execute(&token, &me, &on(ActionOp::TrackerAgentActivity, payload))
                .await;
            assert!(refused(&r, "activity_unsupported"), "{r:?}");
        }
        // `issue.transition` to `started` cannot close the issue through a completed state's id
        let r = linear
            .execute(
                &token,
                &me,
                &on(
                    ActionOp::TrackerTransition,
                    json!({ "to_state_type": "started", "to_state_id": "st-eng-completed" }),
                ),
            )
            .await;
        assert!(refused(&r, "payload_invalid"), "{r:?}");
        // `label.add` cannot remove
        let r = linear
            .execute(
                &token,
                &me,
                &on(
                    ActionOp::TrackerLabel,
                    json!({ "add": ["l-2"], "remove": ["l-1"] }),
                ),
            )
            .await;
        assert!(refused(&r, "payload_invalid"), "{r:?}");
        assert!(
            d.writes().is_empty(),
            "nothing was written: {:?}",
            d.writes()
        );

        // controls: each runs exactly its kind
        let ok = [
            on(
                ActionOp::TrackerAgentActivity,
                json!({ "type": "response", "body": "done" }),
            ),
            on(
                ActionOp::TrackerTransition,
                json!({ "to_state_type": "completed", "to_state_id": "st-eng-completed" }),
            ),
            on(
                ActionOp::TrackerTransition,
                json!({ "to_state_type": "started" }),
            ),
            on(
                ActionOp::TrackerLabel,
                json!({ "add": ["l-2"], "remove": [] }),
            ),
            on(
                ActionOp::TrackerUpdateIssue,
                json!({ "fields": { "remove_labels": ["l-1"] } }),
            ),
        ];
        for a in &ok {
            let r = linear.execute(&token, &me, a).await;
            assert!(r.is_ok(), "{}: {r:?}", a.op);
        }
        let w = d.writes();
        assert_eq!(w.len(), 5, "{w:?}");
        assert!(
            w[0]["query"]
                .as_str()
                .is_some_and(|q| q.contains("commentCreate"))
        );
        assert_eq!(
            w[1]["variables"]["input"],
            json!({ "stateId": "st-eng-completed" })
        );
        assert_eq!(
            w[2]["variables"]["input"],
            json!({ "stateId": "st-eng-started" })
        );
        assert_eq!(
            w[3]["variables"]["input"],
            json!({ "addedLabelIds": ["l-2"] })
        );
        assert_eq!(
            w[4]["variables"]["input"],
            json!({ "removedLabelIds": ["l-1"] })
        );
        Ok(())
    }

    fn assigned(title: &str) -> Value {
        json!({
            "action": "update", "type": "Issue", "organizationId": "lin-org", "webhookId": "wh-config-1",
            "webhookTimestamp": OffsetDateTime::now_utc().unix_timestamp() * 1000,
            "actor": { "id": "lin-user-1", "name": "Ann", "type": "user" },
            "data": { "id": "iss-eng-1", "title": title, "teamId": "team-eng", "assigneeId": "lin-agent" },
            "updatedFrom": { "assigneeId": null }
        })
    }

    /// The agent's app user in the tests' workspace.
    const AGENT: &str = "lin-agent";

    /// Takes in a signed delivery of `body` (with `delivery` as `Linear-Delivery`).
    fn ingest(body: &Value, delivery: Option<&str>) -> Result<IngressOutcome, IngestError> {
        let raw = body.to_string().into_bytes();
        let mut headers = BTreeMap::new();
        headers.insert("linear-signature".to_owned(), sign(SECRET, &raw));
        if let Some(d) = delivery {
            headers.insert("linear-delivery".to_owned(), d.to_owned());
        }
        let req = IngressRequest {
            subpath: String::new(),
            headers,
            body: raw,
        };
        let secrets = AppSecrets {
            webhook_secret: Some(Secret::new(SECRET)),
            ..AppSecrets::default()
        };
        let agents = [AGENT.to_owned()];
        let ctx = AppContext {
            app_key: "fx",
            secrets: &secrets,
            agent_user_ids: &agents,
            own_user_ids: &[],
            now: OffsetDateTime::now_utc(),
        };
        let linear = Linear::new(&LinearConfig::default()).map_err(IngestError::Malformed)?;
        linear.ingest(&ctx, &req)
    }

    /// The idempotency keys of a signed delivery.
    fn keys(body: &Value, delivery: Option<&str>) -> Result<Vec<String>, IngestError> {
        Ok(match ingest(body, delivery)? {
            IngressOutcome::Events(e) => e.into_iter().map(|e| e.idempotency_key).collect(),
            _ => Vec::new(),
        })
    }

    #[test]
    fn deliveries_dedupe_by_their_own_id_never_the_webhook_s() -> Result<(), IngestError> {
        let uuid = "7d0c8a6e-2f4b-4b8e-9a51-3c2d1e0f9a7b";
        assert_eq!(
            keys(&assigned("a"), Some(uuid))?,
            [format!("linear:{uuid}:tracker.issue_assigned")]
        );
        // without the header two different deliveries of the same webhook (one `webhookId`) stay two events …
        let (a, b) = (keys(&assigned("a"), None)?, keys(&assigned("b"), None)?);
        assert_eq!((a.len(), b.len()), (1, 1));
        assert_ne!(a, b, "distinct deliveries deduped into one");
        // … and a redelivery of the same bytes stays one
        let body = assigned("a");
        assert_eq!(keys(&body, None)?, keys(&body, None)?);
        // an over-long id is hashed: within the column's 256, stable, and still distinct
        let long = "d".repeat(300);
        let k = keys(&assigned("a"), Some(&long))?;
        assert!(k.iter().all(|k| k.len() <= 256), "{k:?}");
        assert_eq!(k, keys(&assigned("a"), Some(&long))?);
        assert_ne!(k, keys(&assigned("a"), Some(&"e".repeat(300)))?);
        Ok(())
    }

    #[test]
    fn verify_refuses_forgeries_and_stale_deliveries() {
        let linear = Linear::new(&LinearConfig::default());
        let Ok(linear) = linear else {
            unreachable!("the client builds")
        };
        let secrets = AppSecrets {
            webhook_secret: Some(Secret::new(SECRET)),
            ..AppSecrets::default()
        };
        let req = |body: &Value, secret: &str| {
            let raw = body.to_string().into_bytes();
            IngressRequest {
                subpath: String::new(),
                headers: BTreeMap::from([("linear-signature".to_owned(), sign(secret, &raw))]),
                body: raw,
            }
        };
        let now = OffsetDateTime::now_utc();
        assert_eq!(
            linear.verify(&secrets, &req(&assigned("a"), SECRET), now),
            Ok(())
        );
        assert!(matches!(
            linear.verify(&secrets, &req(&assigned("a"), "not-the-secret"), now),
            Err(IngestError::Signature(_))
        ));
        let mut stale = assigned("a");
        stale["webhookTimestamp"] = json!((now.unix_timestamp() - 120) * 1000);
        assert_eq!(
            linear.verify(&secrets, &req(&stale, SECRET), now),
            Err(IngestError::Stale)
        );
        assert_eq!(
            linear.verify(&AppSecrets::default(), &req(&assigned("a"), SECRET), now),
            Err(IngestError::NotConfigured)
        );
    }

    #[tokio::test]
    async fn token_answers_are_capped_and_their_expiry_never_overflows() -> R {
        let (linear, _) = linear().await?;
        let secrets = AppSecrets {
            client_id: Some("c".to_owned()),
            client_secret: Some(Secret::new("s")),
            ..AppSecrets::default()
        };
        let year = linear
            .exchange_code(&secrets, "year", "https://m.example/cb")
            .await?;
        assert!(
            year.expires_at
                .is_some_and(|t| t > OffsetDateTime::now_utc())
        );
        // more than 10 MiB without a length: refused, never buffered whole
        let r = linear
            .exchange_code(&secrets, "flood", "https://m.example/cb")
            .await;
        assert!(
            matches!(&r, Err(ExecError::Refused { code, .. }) if code == "response_too_large"),
            "{r:?}"
        );
        // `expires_in` past the calendar's end: no expiry, never a panic
        let forever = linear
            .exchange_code(&secrets, "forever", "https://m.example/cb")
            .await?;
        assert_eq!(forever.expires_at, None);
        Ok(())
    }

    #[tokio::test]
    async fn an_install_grants_what_the_agent_needs() -> R {
        let (linear, _) = linear().await?;
        let secrets = AppSecrets {
            client_id: Some("c".to_owned()),
            client_secret: Some(Secret::new("s")),
            ..AppSecrets::default()
        };
        // one string, or a list
        for code in ["year", "list"] {
            let grant = linear
                .exchange_code(&secrets, code, "https://m.example/cb")
                .await?;
            assert_eq!(
                grant.scopes,
                ["read", "write", "app:assignable", "app:mentionable"],
                "{code}"
            );
        }
        for (code, missing) in [
            ("narrow", "app:assignable"),
            ("silent", "write, app:assignable, app:mentionable"),
        ] {
            let r = linear
                .exchange_code(&secrets, code, "https://m.example/cb")
                .await;
            assert!(
                matches!(&r, Err(ExecError::Refused { code, detail })
                    if code == "scopes_missing" && detail.ends_with(&format!("grant {missing}"))),
                "{code}: {r:?}"
            );
        }
        Ok(())
    }

    /// A session of `app_user` on an issue of `team-eng`, started by `creator`.
    fn session(action: &str, app_user: &str, creator: &str) -> Value {
        json!({
            "type": "AgentSessionEvent", "action": action, "organizationId": "lin-org", "appUserId": app_user,
            "webhookTimestamp": OffsetDateTime::now_utc().unix_timestamp() * 1000, "webhookId": "hook-1", "promptContext": "<issue>ENG-7</issue>",
            "agentSession": {
                "id": "session-1", "appUserId": app_user, "creator": { "id": creator, "name": "Dana" },
                "comment": { "id": "comment-1", "body": "the thread's first comment" },
                "issue": { "id": "issue-7", "identifier": "ENG-7", "title": "Fix login", "teamId": "team-eng",
                           "team": { "id": "team-eng" }, "url": "https://linear.example/ENG-7" }
            }
        })
    }

    #[test]
    fn an_agent_session_addresses_the_agent_it_belongs_to() -> Result<(), IngestError> {
        let one = |body: &Value| -> Result<NormalisedEvent, IngestError> {
            match ingest(body, Some("dlv-s"))? {
                IngressOutcome::Events(mut e) if e.len() == 1 => Ok(e.remove(0)),
                other => Err(IngestError::Malformed(format!("{other:?}"))),
            }
        };
        let created = one(&session("created", AGENT, "person-1"))?;
        assert_eq!(created.kind, EventKind::TrackerAgentSession);
        assert_eq!(created.addressed, [AGENT]);
        assert_eq!(created.conversation.conversation, "team-eng");
        assert_eq!(created.conversation.thread.as_deref(), Some("issue-7"));
        assert_eq!(created.actor.external_id.as_deref(), Some("person-1"));
        assert!(created.actor.workspace_member && !created.actor.is_bot);
        assert!(
            matches!(&created.payload, Payload::AgentSession { session_id, issue, prompt, action }
                if session_id == "session-1" && issue.title == "Fix login" && action == "created"
                    && prompt.as_deref() == Some("<issue>ENG-7</issue>")),
            "{:?}",
            created.payload
        );

        // a follow-up is its author's, and its text is the follow-up
        let mut follow_up = session("prompted", AGENT, "person-1");
        follow_up["agentActivity"] = json!({ "id": "activity-1", "user": { "id": "person-2", "name": "Sam" },
            "content": { "type": "prompt", "body": "also fix the logout" } });
        let prompted = one(&follow_up)?;
        assert_eq!(prompted.actor.external_id.as_deref(), Some("person-2"));
        assert!(
            matches!(&prompted.payload, Payload::AgentSession { prompt, action, .. }
                if action == "prompted" && prompt.as_deref() == Some("also fix the logout")),
            "{:?}",
            prompted.payload
        );

        // another app's session is an event, addressed to nobody; one without a person names none
        assert!(
            one(&session("created", "someone-else", "person-1"))?
                .addressed
                .is_empty()
        );
        let mut nobody = session("created", AGENT, "person-1");
        nobody["agentSession"]["creator"] = Value::Null;
        let nobody = one(&nobody)?;
        assert!(nobody.actor.external_id.is_none() && !nobody.actor.workspace_member);
        Ok(())
    }

    #[test]
    fn only_sessions_people_opened_on_an_issue_are_events() -> Result<(), IngestError> {
        let mut no_issue = session("created", AGENT, "person-1");
        no_issue["agentSession"]["issue"] = Value::Null;
        for (body, why) in [
            (session("updated", AGENT, "person-1"), "another action"),
            (session("created", AGENT, AGENT), "opened by our own agent"),
            (no_issue, "outside an issue"),
        ] {
            let got = ingest(&body, Some("dlv-s"))?;
            assert!(
                matches!(got, IngressOutcome::Ignored { .. }),
                "{why}: {got:?}"
            );
        }
        let mut no_session = session("created", AGENT, "person-1");
        no_session["agentSession"] = Value::Null;
        assert!(matches!(
            ingest(&no_session, Some("dlv-s")),
            Err(IngestError::Malformed(_))
        ));
        Ok(())
    }
}
