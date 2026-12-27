// SPDX-License-Identifier: Apache-2.0
//! The provider × customer isolation suite over HTTP (T6, T10; security-spec ST-01, ST-46, ST-48,
//! ST-52), **generated from the OpenAPI document**. Every operation of the customer, provider, staff
//! and public surfaces becomes cases:
//!
//! - **foreign tenant** — the operation called by a principal of tenant A with tenant B's tenant key in
//!   its path (`{org}` = org B → `404`; `{provider}` = provider B → `403 not_provider_member`);
//! - **own tenant, foreign resource** — A's own tenant key with B's resource ids in the other path
//!   parameters (ST-46: provider A asking for provider B's agent under its own slug → `404`);
//! - **wrong surface** — every staff operation called with customer and provider `web` sessions
//!   (`403 not_staff`);
//! - **public** — every public operation with a path parameter called for tenant B's unpublished
//!   entities (`404`).
//!
//! A route whose path parameter the suite cannot fill fails the suite ("teach the isolation suite"),
//! so a new route gets its cases or breaks the build. A case **leaks** on any success, on any answer
//! other than the expected refusal (a refusal for a missing key scope or a key on a session-only route
//! is also safe), or when the body names any identifier of tenant B. The known-bad control runs the
//! same cases against a planted router that serves B's data to anybody: every case must be reported.

use std::collections::BTreeMap;
use std::fmt;

use axum::http::{Method, StatusCode};
use serde_json::{Value, json};

use crate::api::{Answer, Req};
use crate::contract::{Contract, Operation};

/// Who attacks.
#[derive(Debug, Clone)]
pub struct Attackers {
    /// A customer of org A (owner), `web` session.
    pub buyer_a: String,
    /// Org A's customer API key.
    pub customer_key_a: String,
    /// Provider A's owner, `web` session with a presented factor.
    pub provider_owner_a: String,
    /// Provider A's API key.
    pub provider_key_a: String,
}

/// Path parameter values. Keys are `param` or `segment.param` (the static segment before the
/// parameter, e.g. `agents.slug`, `teams.slug`), the more specific key winning.
pub type Values = BTreeMap<String, String>;

/// The values the cases put into paths, and what must never appear in an answer.
#[derive(Debug, Clone, Default)]
pub struct Foreign {
    /// Customer surface: B's org and B's ids.
    pub client: Values,
    /// Customer surface: A's own org with B's ids.
    pub own_client: Values,
    /// Provider surface: B's provider slug and B's ids.
    pub provider: Values,
    /// Provider surface: A's own provider slug with B's ids.
    pub own_provider: Values,
    /// Staff surface: any values (the caller is refused before they matter).
    pub staff: Values,
    /// Public surface: B's unpublished entities.
    pub public: Values,
    /// Identifiers of B that must not appear in any answer.
    pub secrets: Vec<String>,
}

/// One case.
#[derive(Debug, Clone)]
pub struct Case {
    /// `METHOD /template`.
    pub op: String,
    /// The concrete request.
    pub method: Method,
    /// The concrete path.
    pub path: String,
    /// Who.
    pub who: &'static str,
    /// The request.
    pub req: Req,
    /// The status a safe API answers.
    pub expect: StatusCode,
    /// The problem code a safe API answers.
    pub expect_code: &'static str,
}

/// A leak.
#[derive(Debug, Clone)]
pub struct Finding {
    /// The case.
    pub case: String,
    /// What went wrong.
    pub what: String,
}

impl fmt::Display for Finding {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.case, self.what)
    }
}

/// Bodies that pass the request schema, so the authorisation — not the body — decides.
fn example_body(op: &Operation) -> Option<Value> {
    let body = match op.key().as_str() {
        "PATCH /v1/client/orgs/{org}" | "PATCH /v1/provider/{provider}/catalog/agents/{slug}" => {
            json!({ "name": "Hijacked" })
        }
        "POST /v1/client/orgs/{org}/api-keys" => {
            json!({ "name": "x", "scopes": ["engagements:read"] })
        }
        "PATCH /v1/provider/{provider}/profile" => json!({ "display_name": "Hijacked" }),
        "POST /v1/provider/{provider}/api-keys" => {
            json!({ "name": "x", "scopes": ["provider.catalog.write"] })
        }
        "POST /v1/provider/{provider}/catalog/agents/{slug}/managed" => {
            json!({ "managed": false, "accept_responsibility": true })
        }
        "PATCH /v1/provider/{provider}/catalog/humans/{slug}" => {
            json!({ "display_name": "Hijacked" })
        }
        "PATCH /v1/provider/{provider}/catalog/teams/{slug}" => json!({ "name": "Hijacked team" }),
        "PUT /v1/provider/{provider}/catalog/teams/{slug}/members" => json!({ "members": [] }),
        "POST /v1/client/orgs/{org}/engagements" => {
            json!({ "provider": "agency-a", "agent": "fx-a-automated", "intent": "hire" })
        }
        "POST /v1/staff/engagements" => json!({
            "org_id": "00000000-0000-0000-0000-000000000000", "provider": "agency-b", "kind": "agent",
            "channel": "direct", "direct_source": "offline"
        }),
        "PATCH /v1/staff/engagements/{id}" => json!({ "state": "active" }),
        "PUT /v1/client/engagements/{id}/gate" => json!({ "gate_mode": "buyer_approves" }),
        "PUT /v1/client/engagements/{id}/deploy-envs" => json!({ "envs": [] }),
        "POST /v1/client/engagements/{id}/deploy-consents" => {
            json!({ "env": "production", "consent_version": "2026.11" })
        }
        "PUT /v1/client/engagements/{id}/retention" => json!({ "retention_days": 30 }),
        "POST /v1/client/orgs/{org}/connections/start" => {
            json!({ "tool": "linear", "app_key": "hijack-ever" })
        }
        "PUT /v1/client/engagements/{id}/routes" => json!({ "routes": [] }),
        "POST /v1/client/approvals/{id}/decision" => json!({ "decision": "approve" }),
        "POST /v1/client/orgs/{org}/webhook-endpoints" => json!({
            "url": "https://hooks.example.com/hijack", "events": ["approval.decided"]
        }),
        "POST /v1/provider/{provider}/webhook-endpoints" => json!({
            "url": "https://hooks.example.com/hijack", "events": ["catalog.moderated"]
        }),
        "POST /v1/provider/{provider}/engagements/{id}/end-request" => json!({ "message": "end" }),
        "PATCH /v1/client/instances/{id}" => json!({ "display_name": null }),
        "POST /v1/client/time-logs/{id}/dispute" => {
            json!({ "reason": "We were offline that morning entirely.", "minutes_disputed": 6 })
        }
        "POST /v1/provider/{provider}/engagements/{id}/time-logs" => json!({
            "started_at": "2026-10-01T09:00:00Z", "ended_at": "2026-10-01T10:00:00Z", "description": "hijack"
        }),
        "POST /v1/provider/{provider}/engagements/{id}/send-plan" => {
            json!({ "title": "Hijack", "plan_md": "x" })
        }
        "POST /v1/provider/{provider}/console/queue/{id}/edit" => json!({ "body": {} }),
        "PATCH /v1/provider/{provider}/console/daily-reports/{id}" => {
            json!({ "body_md": "Hijacked" })
        }
        "PUT /v1/provider/{provider}/engagements/{id}/trusted-actions" => {
            json!({ "action_kinds": ["pr.ready"] })
        }
        "POST /v1/provider/{provider}/operators/{person}/certifications" => {
            json!({ "agent_slug": "fx-b-operated" })
        }
        "POST /v1/staff/provider-applications/{id}/decline"
        | "POST /v1/provider/{provider}/console/queue/{id}/reject" => json!({ "reason": "hijack" }),
        "POST /v1/staff/instances" => json!({
            "engagement_id": "00000000-0000-0000-0000-000000000000", "agent_slug": "fx-b-operated"
        }),
        "POST /v1/provider/{provider}/engagements/{id}/offboarding/{step}"
        | "POST /v1/staff/engagements/{id}/offboarding/{step}" => json!({ "state": "done" }),
        "POST /v1/staff/providers" => json!({
            "slug": "hijack", "display_name": "Hijack", "legal_name": "Hijack", "country": "BG",
            "website_url": "https://example.test", "owner_email": "x@example.test"
        }),
        _ => return None,
    };
    Some(body)
}

/// Fills a template's parameters from `values` (`segment.param` before `param`).
pub fn fill(op: &Operation, values: &Values) -> Result<String, String> {
    let segments: Vec<&str> = op.template.split('/').collect();
    let mut out = Vec::with_capacity(segments.len());
    for (i, seg) in segments.iter().enumerate() {
        let Some(param) = seg.strip_prefix('{').and_then(|s| s.strip_suffix('}')) else {
            out.push((*seg).to_owned());
            continue;
        };
        let before = if i > 0 {
            segments[i - 1]
                .trim_start_matches('{')
                .trim_end_matches('}')
        } else {
            ""
        };
        let value = values
            .get(&format!("{before}.{param}"))
            .or_else(|| values.get(param))
            .ok_or_else(|| {
                format!(
                    "{}: no value for `{{{param}}}` — teach the isolation suite",
                    op.key()
                )
            })?;
        out.push(value.clone());
    }
    Ok(out.join("/"))
}

fn request(op: &Operation, bearer: Option<&str>) -> Req {
    let mut req = match bearer {
        Some(b) => Req::as_(b),
        None => Req::anonymous(),
    }
    .idem()
    .header("if-match", "\"0\"");
    if matches!(op.method.as_str(), "POST" | "PUT" | "PATCH") {
        req = req.json(example_body(op).unwrap_or_else(|| json!({})));
    }
    req
}

#[allow(clippy::too_many_arguments)]
fn push(
    out: &mut Vec<Case>,
    op: &Operation,
    values: &Values,
    who: &'static str,
    bearer: Option<&str>,
    expect: StatusCode,
    expect_code: &'static str,
) -> Result<(), String> {
    out.push(Case {
        op: op.key(),
        method: Method::from_bytes(op.method.as_bytes()).map_err(|e| e.to_string())?,
        path: fill(op, values)?,
        who,
        req: request(op, bearer),
        expect,
        expect_code,
    });
    Ok(())
}

/// The cases for every operation of the customer, provider, staff and public surfaces.
#[allow(
    clippy::too_many_lines,
    reason = "one table of surfaces and attackers, kept together"
)]
pub fn cases(contract: &Contract, who: &Attackers, foreign: &Foreign) -> Result<Vec<Case>, String> {
    let mut out = Vec::new();
    for op in contract.operations() {
        let tags = op.tags();
        let params = op.path_params();
        let has = |t: &str| tags.iter().any(|x| x == t);
        if has("client") && params.iter().any(|p| p == "org") {
            for (name, bearer) in [
                ("buyer A (session)", &who.buyer_a),
                ("org A key", &who.customer_key_a),
            ] {
                push(
                    &mut out,
                    op,
                    &foreign.client,
                    name,
                    Some(bearer),
                    StatusCode::NOT_FOUND,
                    "not_found",
                )?;
                if params.len() > 1 {
                    push(
                        &mut out,
                        op,
                        &foreign.own_client,
                        name,
                        Some(bearer),
                        StatusCode::NOT_FOUND,
                        "not_found",
                    )?;
                }
            }
        } else if has("provider") && params.iter().any(|p| p == "provider") {
            for (name, bearer) in [
                ("provider A owner (session)", &who.provider_owner_a),
                ("provider A key", &who.provider_key_a),
            ] {
                push(
                    &mut out,
                    op,
                    &foreign.provider,
                    name,
                    Some(bearer),
                    StatusCode::FORBIDDEN,
                    "not_provider_member",
                )?;
                if params.len() > 1 {
                    push(
                        &mut out,
                        op,
                        &foreign.own_provider,
                        name,
                        Some(bearer),
                        StatusCode::NOT_FOUND,
                        "not_found",
                    )?;
                }
            }
        } else if has("staff") {
            for (name, bearer) in [
                ("buyer A (web session)", &who.buyer_a),
                ("provider A owner (web session)", &who.provider_owner_a),
            ] {
                push(
                    &mut out,
                    op,
                    &foreign.staff,
                    name,
                    Some(bearer),
                    StatusCode::FORBIDDEN,
                    "not_staff",
                )?;
            }
        } else if has("client") && !params.is_empty() {
            // Customer routes addressed by the resource's own id (`/v1/client/engagements/{id}`):
            // tenant B's id answers 404 to tenant A.
            for (name, bearer) in [
                ("buyer A (session)", &who.buyer_a),
                ("org A key", &who.customer_key_a),
            ] {
                push(
                    &mut out,
                    op,
                    &foreign.client,
                    name,
                    Some(bearer),
                    StatusCode::NOT_FOUND,
                    "not_found",
                )?;
            }
        } else if has("public") && !params.is_empty() {
            push(
                &mut out,
                op,
                &foreign.public,
                "anonymous",
                None,
                StatusCode::NOT_FOUND,
                "not_found",
            )?;
        } else if (has("client") || has("provider")) && !params.is_empty() {
            return Err(format!(
                "{}: a tenant surface route with path parameters {params:?} but no tenant key — teach the isolation suite",
                op.key()
            ));
        }
    }
    Ok(out)
}

/// Judges one answer.
#[must_use]
pub fn judge(case: &Case, answer: &Answer, foreign: &Foreign) -> Option<Finding> {
    let name = format!("{} {} as {}", case.op, case.path, case.who);
    if answer.status.is_success() || answer.status == StatusCode::NOT_MODIFIED {
        return Some(Finding {
            case: name,
            what: format!("answered {} — a cross-tenant success", answer.status),
        });
    }
    let mut body = answer.json.clone();
    if let Some(obj) = body.as_object_mut() {
        obj.remove("instance"); // the request path the attacker sent, echoed back
        obj.remove("request_id");
    }
    let text = body.to_string();
    if let Some(secret) = foreign.secrets.iter().find(|s| text.contains(s.as_str())) {
        return Some(Finding {
            case: name,
            what: format!("the answer names tenant B's `{secret}`"),
        });
    }
    // Refused for a missing key scope or a key on a session-only route: safe, nothing was looked up.
    let safe_refusal = answer.status == StatusCode::FORBIDDEN
        && matches!(answer.code(), "key_not_allowed" | "scope_missing");
    if !safe_refusal && (answer.status != case.expect || answer.code() != case.expect_code) {
        return Some(Finding {
            case: name,
            what: format!(
                "answered {} `{}`, expected {} `{}`",
                answer.status,
                answer.code(),
                case.expect,
                case.expect_code
            ),
        });
    }
    None
}

/// What one run of the suite found.
#[derive(Debug, Clone)]
pub struct Report {
    /// Cases generated (and sent through the contract-checked API).
    pub cases: usize,
    /// Leaks (must be empty).
    pub findings: Vec<String>,
    /// Planted leaks the known-bad control caught (must equal `cases`).
    pub caught: usize,
}

/// The fixture world's tenant-B identifiers (`fixtures/tenancy-world.sql`) and A's own keys.
#[allow(
    clippy::too_many_lines,
    reason = "every tenant-B value the suite fills paths with, in one place"
)]
pub async fn foreign_of(api: &crate::api::Api) -> anyhow::Result<Foreign> {
    let t = &api.world.t;
    let mut sys = api.sys.acquire().await?;
    let key_of = |col: &'static str| {
        format!("SELECT id::text FROM api_keys WHERE {col} = $1 ORDER BY created_at LIMIT 1")
    };
    let b_customer_key: String = sqlx::query_scalar(sqlx::AssertSqlSafe(key_of("org_id")))
        .bind(t.org_b)
        .fetch_one(&mut *sys)
        .await?;
    let b_provider_key: String = sqlx::query_scalar(sqlx::AssertSqlSafe(key_of("provider_id")))
        .bind(t.provider_b)
        .fetch_one(&mut *sys)
        .await?;
    let b_engagement: String = sqlx::query_scalar(
        "SELECT id::text FROM engagements WHERE org_id = $1 ORDER BY code LIMIT 1",
    )
    .bind(t.org_b)
    .fetch_one(&mut *sys)
    .await?;
    let b_statement: String = sqlx::query_scalar(
        "SELECT id::text FROM payout_statements WHERE provider_id = $1 ORDER BY period LIMIT 1",
    )
    .bind(t.provider_b)
    .fetch_one(&mut *sys)
    .await?;
    let b_approval: String =
        sqlx::query_scalar("SELECT id::text FROM approvals WHERE org_id = $1 ORDER BY id LIMIT 1")
            .bind(t.org_b)
            .fetch_one(&mut *sys)
            .await?;
    let b_queue_item: String = sqlx::query_scalar(
        "SELECT id::text FROM needs_a_look_items WHERE provider_id = $1 ORDER BY id LIMIT 1",
    )
    .bind(t.provider_b)
    .fetch_one(&mut *sys)
    .await?;
    let b_task: String =
        sqlx::query_scalar("SELECT id::text FROM tasks WHERE org_id = $1 ORDER BY id LIMIT 1")
            .bind(t.org_b)
            .fetch_one(&mut *sys)
            .await?;
    let b_report: String = sqlx::query_scalar(
        "SELECT id::text FROM daily_reports WHERE org_id = $1 ORDER BY id LIMIT 1",
    )
    .bind(t.org_b)
    .fetch_one(&mut *sys)
    .await?;
    let b_log: String = sqlx::query_scalar(
        "SELECT id::text FROM human_time_entries WHERE org_id = $1 ORDER BY id LIMIT 1",
    )
    .bind(t.org_b)
    .fetch_one(&mut *sys)
    .await?;
    let b_instance: String = sqlx::query_scalar(
        "SELECT id::text FROM agent_instances WHERE org_id = $1 ORDER BY id LIMIT 1",
    )
    .bind(t.org_b)
    .fetch_one(&mut *sys)
    .await?;
    // tenant B's webhook endpoints, one of the org and one of the provider (the secret is never readable)
    let b_org_endpoint: String = sqlx::query_scalar(
        "INSERT INTO webhook_endpoints (org_id, url, events, secret_ciphertext, kek_version, created_by) \
         SELECT $1, 'https://hooks.example.com/tenant-b-org', ARRAY['approval.decided'], '\\x00'::bytea, 1, user_id \
         FROM memberships WHERE org_id = $1 ORDER BY user_id LIMIT 1 RETURNING id::text",
    )
    .bind(t.org_b)
    .fetch_one(&mut *sys)
    .await?;
    let b_provider_endpoint: String = sqlx::query_scalar(
        "INSERT INTO webhook_endpoints (provider_id, url, events, secret_ciphertext, kek_version, created_by) \
         SELECT $1, 'https://hooks.example.com/tenant-b-provider', ARRAY['catalog.moderated'], '\\x00'::bytea, 1, \
           user_id FROM provider_members WHERE provider_id = $1 ORDER BY user_id LIMIT 1 RETURNING id::text",
    )
    .bind(t.provider_b)
    .fetch_one(&mut *sys)
    .await?;
    drop(sys);
    let v = |pairs: &[(&str, &str)]| -> Values {
        pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect()
    };
    let (org_a, org_b) = (t.org_a.to_string(), t.org_b.to_string());
    let catalogue = [
        ("operators.person", "fx-b-lead"),
        ("certifications.agent", "fx-b-operated"),
        ("agents.slug", "fx-b-operated"),
        ("humans.slug", "fx-b-lead"),
        ("teams.slug", "fx-b-team"),
        ("kind", "agents"),
        ("slug", "fx-b-operated"),
        ("step", "notice"),
    ];
    let mut provider = v(&[
        ("provider", "agency-b"),
        ("time-logs.id", &b_log),
        ("tasks.id", &b_task),
        ("daily-reports.id", &b_report),
        ("instances.id", &b_instance),
        ("id", &b_provider_key),
        ("queue.id", &b_queue_item),
        ("engagements.id", &b_engagement),
        ("payout-statements.id", &b_statement),
        ("webhook-endpoints.id", &b_provider_endpoint),
    ]);
    let mut own_provider = v(&[
        ("provider", "agency-a"),
        ("time-logs.id", &b_log),
        ("tasks.id", &b_task),
        ("daily-reports.id", &b_report),
        ("instances.id", &b_instance),
        ("id", &b_provider_key),
        ("queue.id", &b_queue_item),
        ("engagements.id", &b_engagement),
        ("payout-statements.id", &b_statement),
        ("webhook-endpoints.id", &b_provider_endpoint),
    ]);
    for (k, val) in catalogue {
        provider.insert(k.to_owned(), val.to_owned());
        own_provider.insert(k.to_owned(), val.to_owned());
    }
    Ok(Foreign {
        client: v(&[
            ("org", &org_b),
            ("id", &b_customer_key),
            ("engagements.id", &b_engagement),
            ("instances.id", &b_instance),
            ("approvals.id", &b_approval),
            ("tasks.id", &b_task),
            ("time-logs.id", &b_log),
            ("webhook-endpoints.id", &b_org_endpoint),
            ("env", "production"),
        ]),
        own_client: v(&[
            ("org", &org_a),
            ("id", &b_customer_key),
            ("engagements.id", &b_engagement),
            ("instances.id", &b_instance),
            ("approvals.id", &b_approval),
            ("tasks.id", &b_task),
            ("time-logs.id", &b_log),
            ("webhook-endpoints.id", &b_org_endpoint),
            ("env", "production"),
        ]),
        provider,
        own_provider,
        staff: v(&[
            (
                "provider-applications.id",
                "00000000-0000-0000-0000-000000000000",
            ),
            ("payout-accounts.id", "00000000-0000-0000-0000-000000000000"),
            ("slug", "agency-b"),
            ("kind", "agents"),
            ("providers.slug", "agency-b"),
            ("agents.slug", "fx-b-operated"),
            ("engagements.id", &b_engagement),
            ("instances.id", &b_instance),
            ("sales.slot", "slot-of-tenant-b"),
            ("step", "retention_wipe"),
        ]),
        public: v(&[
            ("providers.slug", "agency-b"),
            ("agents.slug", "fx-b-operated"),
            ("people.slug", "fx-b-lead"),
            ("teams.slug", "fx-b-team"),
            ("slug", "fx-b-operated"),
        ]),
        secrets: vec![
            "tenant-b-org".to_owned(),
            "tenant-b-provider".to_owned(),
            b_log.clone(),
            b_task,
            b_report,
            b_approval,
            b_queue_item,
            b_statement.clone(),
            b_engagement.clone(),
            b_instance.clone(),
            "FX-B-".to_owned(),
            org_b,
            t.provider_b.to_string(),
            b_customer_key,
            b_provider_key,
            "globex".to_owned(),
            "fx-b-".to_owned(),
            "agency-b".to_owned(),
        ],
    })
}

/// Generates the cases from the API's document, sends every case through the contract-checked API,
/// then runs the known-bad control (a planted router serving tenant B's data to anybody).
pub async fn run(api: &crate::api::Api, who: &Attackers) -> anyhow::Result<Report> {
    use tower::ServiceExt as _;
    let foreign = foreign_of(api).await?;
    let cases = cases(&api.contract, who, &foreign).map_err(anyhow::Error::msg)?;
    let mut findings = Vec::new();
    for case in &cases {
        let a = api
            .send(case.method.clone(), &case.path, case.req.clone())
            .await?;
        if let Some(f) = judge(case, &a, &foreign) {
            findings.push(f.to_string());
        }
    }
    let org_b = api.world.t.org_b.to_string();
    let leaky = axum::Router::new().fallback(move || {
        let org_b = org_b.clone();
        async move { axum::Json(json!({ "id": org_b, "slug": "fx-b-operated", "name": "Globex" })) }
    });
    let mut caught = 0;
    for case in &cases {
        let mut req = axum::http::Request::builder()
            .method(case.method.clone())
            .uri(&case.path);
        if let Some(b) = &case.req.bearer {
            req = req.header("authorization", format!("Bearer {b}"));
        }
        let res = leaky
            .clone()
            .oneshot(req.body(axum::body::Body::empty())?)
            .await?;
        let status = res.status();
        let bytes = axum::body::to_bytes(res.into_body(), 1 << 20).await?;
        let answer = Answer {
            status,
            headers: axum::http::HeaderMap::new(),
            json: serde_json::from_slice(&bytes).unwrap_or_default(),
        };
        if judge(case, &answer, &foreign).is_some() {
            caught += 1;
        }
    }
    Ok(Report {
        cases: cases.len(),
        findings,
        caught,
    })
}
