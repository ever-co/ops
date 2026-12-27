// SPDX-License-Identifier: Apache-2.0
//! `connector-fake`: the buyer's tools as test doubles (testing-strategy §9; connector-gateway-spec §15 "wiremock
//! providers") — **never a service**. One HTTP server answers the part of Linear's API the gateway calls (Linear is
//! the only tool it fakes), records every call for assertions, and — like the real tools — *sends* signed webhooks
//! to the gateway when a test tells it something happened ("assign ENG-1 to Jolt").
//!
//! - **Linear**: `GET /linear/oauth/authorize` (consents at once: `302` to the redirect URI with a code and the state),
//!   `POST /linear/oauth/token`, `POST /linear/graphql` (`viewer` / `organization`, `commentCreate`, `issueUpdate`,
//!   `issueCreate`, `workflowStates`, and the `issue` / `workflowState` lookups — every issue and state is in
//!   [`FAKE_TEAM`]).
//! - **Control**: `POST /_fake/linear/apps` registers an app (its webhook secret, client id / secret, the organization
//!   and the app user it installs as, and the gateway URL its webhooks go to); `POST /_fake/linear/webhook` sends a
//!   signed Linear webhook (`{app_key, type, action, data, updated_from?, actor?}`) and answers the gateway's status;
//!   `GET /_fake/calls` lists the recorded calls; `POST /_fake/reset`.
//!
//! State lives in memory; nothing is persisted. Tokens it hands out are `fake_` strings, so nothing real can leak.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use axum::extract::{Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use hmac::{Hmac, Mac};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::Sha256;

/// One recorded call.
#[derive(Debug, Clone, serde::Serialize)]
pub struct Call {
    /// `linear`, `github`, …
    pub tool: String,
    /// What it was (`commentCreate`, `oauth.token`, `webhook.sent` …).
    pub op: String,
    /// The bearer it carried (`fake_…`), if any.
    pub bearer: Option<String>,
    /// Its body.
    pub body: Value,
}

/// A registered Linear app.
#[derive(Debug, Clone, Deserialize, serde::Serialize)]
pub struct LinearApp {
    /// The gateway's app key.
    pub app_key: String,
    /// The webhook signing secret.
    pub webhook_secret: String,
    /// OAuth client id.
    pub client_id: String,
    /// OAuth client secret.
    pub client_secret: String,
    /// The Linear organization it installs into.
    pub organization_id: String,
    /// Its name.
    #[serde(default = "default_org_name")]
    pub organization_name: String,
    /// The app user it is in that organization (`actor=app`).
    pub app_user_id: String,
    /// The app user's name.
    #[serde(default)]
    pub app_user_name: String,
    /// Where its webhooks go (`http://…/v1/webhooks/linear/<app_key>`).
    pub webhook_url: String,
}

fn default_org_name() -> String {
    "Acme (fake Linear)".to_owned()
}

/// The one team every issue and workflow state of the fake belongs to.
pub const FAKE_TEAM: &str = "lin-team-eng";

#[derive(Debug, Default)]
struct Inner {
    apps: BTreeMap<String, LinearApp>,
    codes: BTreeMap<String, String>,
    tokens: BTreeMap<String, String>,
    calls: Vec<Call>,
    seq: u64,
}

/// The fake's state.
#[derive(Debug, Clone, Default)]
pub struct Fake {
    inner: Arc<Mutex<Inner>>,
    http: reqwest::Client,
}

impl Fake {
    fn with<T>(&self, f: impl FnOnce(&mut Inner) -> T) -> T {
        match self.inner.lock() {
            Ok(mut g) => f(&mut g),
            Err(p) => f(&mut p.into_inner()),
        }
    }

    fn record(&self, tool: &str, op: &str, bearer: Option<String>, body: Value) {
        self.with(|i| {
            i.calls.push(Call {
                tool: tool.to_owned(),
                op: op.to_owned(),
                bearer,
                body,
            });
        });
    }

    fn next(&self, prefix: &str) -> String {
        self.with(|i| {
            i.seq += 1;
            format!("{prefix}{:06}", i.seq)
        })
    }
}

fn bearer(headers: &HeaderMap) -> Option<String> {
    headers
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .map(ToOwned::to_owned)
}

/// HMAC-SHA256 hex, as Linear signs.
#[must_use]
pub fn linear_signature(secret: &str, body: &[u8]) -> String {
    let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(secret.as_bytes())
        .unwrap_or_else(|_| unreachable!("HMAC takes any key"));
    mac.update(body);
    hex::encode(mac.finalize().into_bytes())
}

// ── Linear ───────────────────────────────────────────────────────────────────────────────────────────

#[derive(Debug, Deserialize)]
struct Authorize {
    client_id: String,
    redirect_uri: String,
    state: String,
    #[serde(default)]
    actor: Option<String>,
}

async fn linear_authorize(State(fake): State<Fake>, Query(q): Query<Authorize>) -> Response {
    let known = fake.with(|i| i.apps.values().any(|a| a.client_id == q.client_id));
    if !known || q.actor.as_deref() != Some("app") {
        return (StatusCode::BAD_REQUEST, "unknown client or not actor=app").into_response();
    }
    let code = fake.next("fake_code_");
    fake.with(|i| i.codes.insert(code.clone(), q.client_id.clone()));
    fake.record(
        "linear",
        "oauth.authorize",
        None,
        json!({ "client_id": q.client_id }),
    );
    let sep = if q.redirect_uri.contains('?') {
        '&'
    } else {
        '?'
    };
    Redirect::to(&format!(
        "{}{sep}code={code}&state={}",
        q.redirect_uri,
        urlencoding(&q.state)
    ))
    .into_response()
}

fn urlencoding(s: &str) -> String {
    s.bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
                (b as char).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect()
}

async fn linear_token(State(fake): State<Fake>, body: String) -> Response {
    let form: BTreeMap<String, String> = url::form_urlencoded::parse(body.as_bytes())
        .into_owned()
        .collect();
    let code = form.get("code").cloned().unwrap_or_default();
    let client = form.get("client_id").cloned().unwrap_or_default();
    let secret = form.get("client_secret").cloned().unwrap_or_default();
    let app = fake.with(|i| {
        let issued_for = i.codes.remove(&code)?;
        i.apps
            .values()
            .find(|a| {
                a.client_id == client && a.client_id == issued_for && a.client_secret == secret
            })
            .cloned()
    });
    fake.record(
        "linear",
        "oauth.token",
        None,
        json!({ "client_id": client, "code_ok": app.is_some() }),
    );
    let Some(app) = app else {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "invalid_grant" })),
        )
            .into_response();
    };
    let token = fake.next("fake_lin_token_");
    fake.with(|i| i.tokens.insert(token.clone(), app.app_key.clone()));
    Json(json!({ "access_token": token, "token_type": "Bearer", "expires_in": 315_360_000,
                 "scope": "read,write,issues:create,comments:create,app:assignable,app:mentionable" }))
    .into_response()
}

async fn linear_graphql(
    State(fake): State<Fake>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    let token = bearer(&headers);
    let app = token
        .as_ref()
        .and_then(|t| fake.with(|i| i.tokens.get(t).and_then(|k| i.apps.get(k).cloned())));
    let query = body
        .get("query")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let vars = body.get("variables").cloned().unwrap_or(Value::Null);
    let op = [
        ("commentCreate", "commentCreate"),
        ("issueUpdate", "issueUpdate"),
        ("issueCreate", "issueCreate"),
        ("workflowStates", "workflowStates"),
        ("workflowState(", "workflowState"),
        ("issue(", "issue"),
        ("viewer", "viewer"),
    ]
    .into_iter()
    .find(|(needle, _)| query.contains(needle))
    .map_or("unknown", |(_, op)| op);
    fake.record("linear", op, token.clone(), vars.clone());
    let Some(app) = app else {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({ "errors": [{ "message": "authentication required" }] })),
        )
            .into_response();
    };
    let data = match op {
        "viewer" => json!({ "viewer": { "id": app.app_user_id, "name": app.app_user_name },
                            "organization": { "id": app.organization_id, "name": app.organization_name, "urlKey": "acme" } }),
        "commentCreate" => {
            let id = fake.next("fake_comment_");
            json!({ "commentCreate": { "success": true, "comment": { "id": id, "url": format!("https://linear.app/acme/comment/{id}") } } })
        }
        "issueUpdate" => {
            let id = vars.get("id").cloned().unwrap_or(Value::Null);
            json!({ "issueUpdate": { "success": true, "issue": { "id": id, "url": "https://linear.app/acme/issue" } } })
        }
        "issueCreate" => {
            let id = fake.next("fake_issue_");
            json!({ "issueCreate": { "success": true, "issue": { "id": id, "identifier": "ENG-999", "url": "https://linear.app/acme/issue/ENG-999" } } })
        }
        "workflowStates" => {
            let ty = vars
                .get("type")
                .and_then(Value::as_str)
                .unwrap_or("started");
            json!({ "workflowStates": { "nodes": [{ "id": format!("state-{ty}"), "name": ty, "type": ty }] } })
        }
        // every issue and state of the fake is in one team; a state's id names its type (`state-<type>`)
        "workflowState" => {
            let id = vars.get("id").and_then(Value::as_str).unwrap_or_default();
            let ty = id.strip_prefix("state-").unwrap_or_default();
            json!({ "workflowState": { "id": id, "type": ty, "team": { "id": FAKE_TEAM } } })
        }
        "issue" => {
            let id = vars.get("id").cloned().unwrap_or(Value::Null);
            json!({ "issue": { "id": id, "team": { "id": FAKE_TEAM } } })
        }
        _ => {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({ "errors": [{ "message": "unknown operation" }] })),
            )
                .into_response();
        }
    };
    Json(json!({ "data": data })).into_response()
}

// ── control ──────────────────────────────────────────────────────────────────────────────────────────

async fn register_linear(State(fake): State<Fake>, Json(app): Json<LinearApp>) -> StatusCode {
    fake.with(|i| i.apps.insert(app.app_key.clone(), app));
    StatusCode::NO_CONTENT
}

#[derive(Debug, Deserialize)]
struct SendWebhook {
    app_key: String,
    #[serde(rename = "type")]
    kind: String,
    action: String,
    data: Value,
    #[serde(default)]
    updated_from: Option<Value>,
    #[serde(default)]
    actor: Option<Value>,
    /// Sign with this secret instead of the app's (a forgery control).
    #[serde(default)]
    sign_with: Option<String>,
    /// Shift `webhookTimestamp` by this many seconds (a staleness control).
    #[serde(default)]
    shift_secs: Option<i64>,
    /// Re-send under this delivery id (a redelivery).
    #[serde(default)]
    delivery: Option<String>,
}

async fn send_linear(State(fake): State<Fake>, Json(req): Json<SendWebhook>) -> Response {
    let Some(app) = fake.with(|i| i.apps.get(&req.app_key).cloned()) else {
        return (StatusCode::NOT_FOUND, "no such app").into_response();
    };
    let delivery = req
        .delivery
        .clone()
        .unwrap_or_else(|| fake.next("fake-delivery-"));
    let now_ms = time::OffsetDateTime::now_utc().unix_timestamp() * 1000
        + req.shift_secs.unwrap_or(0) * 1000;
    let mut payload = json!({
        "action": req.action, "type": req.kind, "data": req.data, "url": "https://linear.app/acme",
        "createdAt": time::OffsetDateTime::now_utc().format(&time::format_description::well_known::Rfc3339).unwrap_or_default(),
        "organizationId": app.organization_id, "webhookTimestamp": now_ms, "webhookId": delivery,
        "actor": req.actor.clone().unwrap_or(json!({ "id": "lin-user-owner", "name": "Acme Owner", "type": "user" })),
    });
    if let Some(from) = req.updated_from {
        payload["updatedFrom"] = from;
    }
    let body = payload.to_string();
    let signature = linear_signature(
        req.sign_with.as_deref().unwrap_or(&app.webhook_secret),
        body.as_bytes(),
    );
    let res = fake
        .http
        .post(&app.webhook_url)
        .header("content-type", "application/json")
        .header("linear-signature", signature)
        .header("linear-delivery", &delivery)
        .header("linear-event", &req.kind)
        .body(body)
        .send()
        .await;
    let (status, answer) = match res {
        Ok(r) => {
            let s = r.status().as_u16();
            (s, r.text().await.unwrap_or_default())
        }
        Err(e) => (0, e.to_string()),
    };
    fake.record(
        "linear",
        "webhook.sent",
        None,
        json!({ "delivery": delivery, "status": status }),
    );
    Json(json!({ "delivery": delivery, "status": status, "answer": answer })).into_response()
}

#[derive(Debug, Deserialize)]
struct CallsQuery {
    tool: Option<String>,
    op: Option<String>,
}

async fn calls(State(fake): State<Fake>, Query(q): Query<CallsQuery>) -> Json<Vec<Call>> {
    Json(fake.with(|i| {
        i.calls
            .iter()
            .filter(|c| {
                q.tool.as_ref().is_none_or(|t| &c.tool == t)
                    && q.op.as_ref().is_none_or(|o| &c.op == o)
            })
            .cloned()
            .collect()
    }))
}

async fn reset(State(fake): State<Fake>) -> StatusCode {
    fake.with(|i| *i = Inner::default());
    StatusCode::NO_CONTENT
}

/// The fake's router.
pub fn router(fake: Fake) -> Router {
    Router::new()
        .route("/linear/oauth/authorize", get(linear_authorize))
        .route("/linear/oauth/token", post(linear_token))
        .route("/linear/graphql", post(linear_graphql))
        .route("/_fake/linear/apps", post(register_linear))
        .route("/_fake/linear/webhook", post(send_linear))
        .route("/_fake/calls", get(calls))
        .route("/_fake/reset", post(reset))
        .route("/_fake/health", get(|| async { "ok" }))
        .with_state(fake)
}
