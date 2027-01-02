// SPDX-License-Identifier: Apache-2.0
//! gateway core over real HTTP, with Linear played by `connector-fake` (connector-gateway-spec §0A.2, §6.4,
//! §7.1, §10.1, §11.1, §13; api-spec §5.3):
//!
//! staff register the agent's Linear app ("· Ever", credentials sealed) → a customer owner connects it (single-use
//! `state`, the fake's consent, the code exchanged, the token sealed) → routes the engagement's instance to a Linear
//! team → Linear sends a signed webhook: an issue assigned to the agent's app user is verified, its raw body sealed for
//! 72 h, normalised to `tracker.issue_assigned`, redacted and stored once.
//!
//! Known-bad controls, one per rule: a display name saying "Ever Ops"; a buyer on the staff route; another org's owner
//! starting a connection; a replayed `state`; another owner completing this owner's `state`; another org connecting the
//! workspace this org holds (`409`, the events stay this org's); a route to another customer's instance; a wrong
//! signature; a stale delivery; an unknown app; a redelivery (stored once); a workspace no connection covers (not
//! stored); our own app user's change (an echo, ignored); an over-long `Linear-Delivery` (stored, not a `503` loop); a
//! forgery while `connections` is locked (refused at once: the signature is checked before the app's users are read).
//!
//! Then retention: the worker loop sweeps raw deliveries past their 72 h and lapsed connect states through the definer
//! function (the worker role holds no `DELETE`), and keeps the rest.

use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, ensure};
use axum::Router;
use axum::http::StatusCode;
use ever_ops_auth::sealed::SealKey;
use ever_ops_core::roles::Mode;
use ever_ops_integration_tests::api::{Answer, Api, Req};
use serde_json::{Value, json};
use sqlx::Connection as _;
use uuid::Uuid;

const KEK: &str = "4242424242424242424242424242424242424242424242424242424242424242";
const APP: &str = "fx-a-ever";
const WEBHOOK_SECRET: &str = "lin_wh_test_secret_0123456789";
const CLIENT_SECRET: &str = "lin_client_secret_test_0123456789";
const ORG: &str = "lin-org-acme";
const APP_USER: &str = "lin-app-user-fx-a";
const LEAK: &str = concat!("gh", "p_0123456789abcdefghijABCDEFGHIJ0123456789");

fn expect(a: &Answer, status: StatusCode, code: Option<&str>, what: &str) -> Result<()> {
    ensure!(
        a.status == status && code.is_none_or(|c| a.json["code"] == c),
        "{what}: expected {status} {code:?}, got {} {}",
        a.status,
        a.json
    );
    Ok(())
}

/// Serves `router` on a free local port; returns its base URL.
async fn serve(router: Router) -> Result<String> {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let addr = listener.local_addr()?;
    tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    Ok(format!("http://{addr}"))
}

async fn count(api: &Api, sql: &'static str) -> Result<i64> {
    Ok(sqlx::query_scalar(sql).fetch_one(&api.sys).await?)
}

/// Asks the fake to send a signed Linear webhook; returns the gateway's status and answer.
async fn linear_webhook(http: &reqwest::Client, fake: &str, body: Value) -> Result<(u16, Value)> {
    let res: Value = http
        .post(format!("{fake}/_fake/linear/webhook"))
        .json(&body)
        .send()
        .await?
        .json()
        .await?;
    let status = u16::try_from(res["status"].as_u64().unwrap_or_default())?;
    let answer =
        serde_json::from_str(res["answer"].as_str().unwrap_or("null")).unwrap_or(Value::Null);
    Ok((status, answer))
}

/// Runs the connect flow for `org` as `who` up to `complete` (the fake consents at once); returns its answer.
async fn connect(api: &Api, http: &reqwest::Client, who: &str, org: Uuid) -> Result<Answer> {
    let started = api
        .post(
            &format!("/v1/client/orgs/{org}/connections/start"),
            Req::as_(who).json(json!({ "tool": "linear", "app_key": APP })),
        )
        .await?;
    expect(&started, StatusCode::OK, None, "start")?;
    let authorize = started.json["authorize_url"]
        .as_str()
        .context("authorize_url")?;
    let consent = http.get(authorize).send().await?;
    let location = consent
        .headers()
        .get("location")
        .and_then(|v| v.to_str().ok())
        .context("location")?
        .to_owned();
    let q: std::collections::BTreeMap<String, String> = reqwest::Url::parse(&location)?
        .query_pairs()
        .into_owned()
        .collect();
    api.post(
        "/v1/client/connections/complete",
        Req::as_(who).json(json!({ "state": q["state"], "code": q["code"] })),
    )
    .await
}

fn issue(assignee: Option<&str>, description: &str) -> Value {
    json!({
        "id": "lin-issue-1", "identifier": "ENG-1", "title": "Fix the flaky checkout test", "description": description,
        "teamId": "lin-team-eng", "assigneeId": assignee, "url": "https://linear.app/acme/issue/ENG-1",
        "state": { "id": "st-todo", "name": "Todo", "type": "unstarted" }
    })
}

#[tokio::test]
#[allow(
    clippy::too_many_lines,
    reason = "one connect-to-webhook story, each rule with its control"
)]
async fn linear_connects_and_its_webhooks_are_verified_redacted_and_stored_once() -> Result<()> {
    let fake = serve(ever_ops_plugin_connector_fake::router(
        ever_ops_plugin_connector_fake::Fake::default(),
    ))
    .await?;
    let linear_url = format!("{fake}/linear");
    let env = [
        ("EVER_OPS_CONNECTORS_KEK", KEK),
        ("EVER_OPS_GW_LINEAR_ENABLED", "true"),
        ("EVER_OPS_GW_LINEAR_API_URL", linear_url.as_str()),
        ("EVER_OPS_GW_LINEAR_OAUTH_URL", linear_url.as_str()),
    ];
    let api = Api::with_env(&env).await?;
    let connectors = ever_ops_gateway::connectors_from_env(
        &ever_ops_core::env::Env::from_source(
            env.iter()
                .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
                .collect::<std::collections::HashMap<_, _>>(),
        ),
        Mode::Selfhost,
    )?;
    let gw_state = ever_ops_gateway::GatewayState::new(
        api.sys.clone(),
        Some(SealKey::parse(KEK).map_err(|e| anyhow::anyhow!("{e}"))?),
        connectors,
        None,
    );
    let metrics = gw_state.metrics();
    let gw = serve(ever_ops_gateway::router(gw_state)).await?;
    let http = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(10))
        .build()?;
    let t = &api.world.t;

    // ── staff register the agent's Linear app ─────────────────────────────────────────────────────────
    api.make_staff("gw@ever.example.test", &["platform.settings.write"])
        .await?;
    let staff = api.sign_in("gw@ever.example.test", "admin").await?;
    api.second_factor(&staff, "/v1/staff/2fa").await?;
    let registration = json!({
        "tool": "linear", "app_key": APP, "agent_slug": "fx-a-automated", "provider_slug": "agency-a",
        "display_name": "FX A · Ever", "external_app_id": "lin-client-fx-a",
        "secrets": { "webhook_secret": WEBHOOK_SECRET, "client_id": "lin-client-fx-a", "client_secret": CLIENT_SECRET }
    });
    let mut bad = registration.clone();
    bad["display_name"] = json!(format!("FX A · Ever {}", "Ops"));
    expect(
        &api.post("/v1/staff/gateway/apps", Req::as_(&staff).json(bad))
            .await?,
        StatusCode::UNPROCESSABLE_ENTITY,
        Some("validation"),
        "a name saying Ever Ops (control)",
    )?;
    let buyer = api.sign_in("buyer-a@example.test", "web").await?;
    expect(
        &api.post(
            "/v1/staff/gateway/apps",
            Req::as_(&buyer).json(registration.clone()),
        )
        .await?,
        StatusCode::FORBIDDEN,
        Some("not_staff"),
        "a buyer on the staff route (control)",
    )?;
    let app = api
        .post(
            "/v1/staff/gateway/apps",
            Req::as_(&staff).json(registration.clone()),
        )
        .await?;
    expect(&app, StatusCode::OK, None, "register the app")?;
    ensure!(app.json["has_secrets"] == true && !app.json.to_string().contains(CLIENT_SECRET));
    let ct: String = sqlx::query_scalar("SELECT secrets_ct FROM provider_apps WHERE app_key = $1")
        .bind(APP)
        .fetch_one(&api.sys)
        .await?;
    ensure!(
        !ct.contains("lin_") && !ct.contains(WEBHOOK_SECRET),
        "the app's credentials are sealed"
    );
    let listed = api.get("/v1/staff/gateway/apps", Req::as_(&staff)).await?;
    ensure!(
        listed.json["items"][0]["app_key"] == APP
            && !listed.json.to_string().contains(WEBHOOK_SECRET)
    );

    // the fake knows the same app (as Linear would) and sends its webhooks to the gateway
    http.post(format!("{fake}/_fake/linear/apps"))
        .json(&json!({
            "app_key": APP, "webhook_secret": WEBHOOK_SECRET, "client_id": "lin-client-fx-a",
            "client_secret": CLIENT_SECRET, "organization_id": ORG, "app_user_id": APP_USER,
            "app_user_name": "FX A", "webhook_url": format!("{gw}/v1/webhooks/linear/{APP}")
        }))
        .send()
        .await?
        .error_for_status()?;

    // ── a customer owner connects it ──────────────────────────────────────────────────────────────────
    let start = |org: Uuid| format!("/v1/client/orgs/{org}/connections/start");
    let buyer_b = api.sign_in("buyer-b@example.test", "web").await?;
    expect(
        &api.post(
            &start(t.org_a),
            Req::as_(&buyer_b).json(json!({ "tool": "linear", "app_key": APP })),
        )
        .await?,
        StatusCode::NOT_FOUND,
        Some("not_found"),
        "another org's owner starts a connection for org A (control)",
    )?;
    expect(
        &api.post(
            &start(t.org_a),
            Req::as_(&buyer).json(json!({ "tool": "linear", "app_key": "nope" })),
        )
        .await?,
        StatusCode::UNPROCESSABLE_ENTITY,
        Some("validation"),
        "an unknown app (control)",
    )?;
    let started = api
        .post(
            &start(t.org_a),
            Req::as_(&buyer).json(json!({ "tool": "linear", "app_key": APP })),
        )
        .await?;
    expect(&started, StatusCode::OK, None, "start")?;
    let authorize = started.json["authorize_url"]
        .as_str()
        .context("authorize_url")?;
    ensure!(
        authorize.starts_with(&format!("{linear_url}/oauth/authorize"))
            && authorize.contains("actor=app")
    );
    let consent = http.get(authorize).send().await?;
    ensure!(
        consent.status() == reqwest::StatusCode::SEE_OTHER || consent.status().is_redirection()
    );
    let location = consent
        .headers()
        .get("location")
        .and_then(|v| v.to_str().ok())
        .context("location")?
        .to_owned();
    let back = reqwest::Url::parse(&location)?;
    let q: std::collections::BTreeMap<String, String> = back.query_pairs().into_owned().collect();
    ensure!(q.get("state").map(String::as_str) == started.json["state"].as_str());
    let complete = json!({ "state": q["state"], "code": q["code"] });
    let connection = api
        .post(
            "/v1/client/connections/complete",
            Req::as_(&buyer).json(complete.clone()),
        )
        .await?;
    expect(&connection, StatusCode::CREATED, None, "complete")?;
    ensure!(connection.json["external_account_id"] == ORG && connection.json["status"] == "active");
    let connection_id = connection.json["id"].as_str().context("id")?.to_owned();
    expect(
        &api.post(
            "/v1/client/connections/complete",
            Req::as_(&buyer).json(complete),
        )
        .await?,
        StatusCode::UNPROCESSABLE_ENTITY,
        Some("state_invalid"),
        "a replayed state (control)",
    )?;
    let again = api
        .post(
            &start(t.org_a),
            Req::as_(&buyer).json(json!({ "tool": "linear", "app_key": APP })),
        )
        .await?;
    expect(
        &api.post(
            "/v1/client/connections/complete",
            Req::as_(&buyer_b).json(json!({ "state": again.json["state"], "code": "fake_code_x" })),
        )
        .await?,
        StatusCode::UNPROCESSABLE_ENTITY,
        Some("state_invalid"),
        "another owner completes this owner's state (control)",
    )?;
    let sealed: Vec<u8> = sqlx::query_scalar(
        "SELECT ciphertext FROM connection_secrets WHERE connection_id = $1::uuid",
    )
    .bind(&connection_id)
    .fetch_one(&api.sys)
    .await?;
    ensure!(
        !String::from_utf8_lossy(&sealed).contains("fake_lin_token"),
        "the token is sealed"
    );
    let listed = api
        .get(
            &format!("/v1/client/orgs/{}/connections", t.org_a),
            Req::as_(&buyer),
        )
        .await?;
    ensure!(
        listed.json["items"]
            .as_array()
            .is_some_and(|i| i.iter().any(|c| c["app_key"] == APP))
            && !listed.json.to_string().contains("fake_lin_token"),
        "the org's connections: {} {}",
        listed.status,
        listed.json
    );
    // another customer connecting the same app in the same Linear workspace: one org holds it (ingress resolves an
    // event's org from the app and the workspace)
    let taken = connect(&api, &http, &buyer_b, t.org_b).await?;
    expect(
        &taken,
        StatusCode::CONFLICT,
        Some("workspace_connected"),
        "another org connects this org's workspace (control)",
    )?;
    let holders: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM connections WHERE external_account_id = $1 AND status = 'active'",
    )
    .bind(ORG)
    .fetch_one(&api.sys)
    .await?;
    ensure!(holders == 1, "{holders} orgs hold the workspace");

    // ── an app with connections keeps the agent it speaks for ─────────────────────────────────────────
    let mut another = registration.clone();
    another["agent_slug"] = json!("fx-a-operated");
    let moved = api
        .post("/v1/staff/gateway/apps", Req::as_(&staff).json(another))
        .await?;
    expect(
        &moved,
        StatusCode::UNPROCESSABLE_ENTITY,
        Some("validation"),
        "another agent for an app somebody connected (control)",
    )?;
    ensure!(
        moved.json.to_string().contains("has connections"),
        "{}",
        moved.json
    );
    expect(
        &api.post(
            "/v1/staff/gateway/apps",
            Req::as_(&staff).json(registration),
        )
        .await?,
        StatusCode::OK,
        None,
        "the same agent again",
    )?;

    // ── routes: the engagement's instance listens on the Linear team ──────────────────────────────────
    let (instance, engagement): (Uuid, Uuid) = sqlx::query_as(
        "SELECT i.id, i.engagement_id FROM agent_instances i JOIN engagements e ON e.id = i.engagement_id \
         WHERE e.code = 'FX-A-01' ORDER BY i.ordinal LIMIT 1",
    )
    .fetch_one(&api.sys)
    .await?;
    let foreign_instance: Uuid =
        sqlx::query_scalar("SELECT i.id FROM agent_instances i WHERE i.org_id = $1 LIMIT 1")
            .bind(t.org_b)
            .fetch_one(&api.sys)
            .await?;
    let routes = format!("/v1/client/engagements/{engagement}/routes");
    expect(
        &api.put(
            &routes,
            Req::as_(&buyer).json(json!({ "routes": [{ "connection_id": connection_id,
                "instance_id": foreign_instance, "target": "lin-team-eng" }] })),
        )
        .await?,
        StatusCode::UNPROCESSABLE_ENTITY,
        Some("validation"),
        "a route to another customer's instance (control)",
    )?;
    let put = api
        .put(
            &routes,
            Req::as_(&buyer).json(json!({ "routes": [{ "connection_id": connection_id,
                "instance_id": instance, "target": "lin-team-eng" }] })),
        )
        .await?;
    expect(&put, StatusCode::OK, None, "routes")?;
    let got = api.get(&routes, Req::as_(&buyer)).await?;
    ensure!(
        got.json["items"][0]["target"] == "lin-team-eng"
            && got.json["items"][0]["listen"] == "addressed"
    );

    // ── Linear's webhooks ─────────────────────────────────────────────────────────────────────────────
    let assigned = json!({
        "app_key": APP, "type": "Issue", "action": "update",
        "data": issue(Some(APP_USER), &format!("CI uses token {LEAK} — please rotate")),
        "updated_from": { "assigneeId": null }, "delivery": "dlv-1"
    });
    let (status, answer) = linear_webhook(&http, &fake, assigned.clone()).await?;
    ensure!(
        status == 200 && answer["stored"] == 1,
        "assigned: {status} {answer}"
    );
    let (kind, payload, redactions, addressed, owner): (
        String,
        Value,
        Vec<String>,
        Vec<String>,
        Uuid,
    ) = sqlx::query_as(
        "SELECT kind, payload, redactions, addressed, org_id FROM gw_events \
             WHERE idempotency_key LIKE 'linear:dlv-1:%'",
    )
    .fetch_one(&api.sys)
    .await?;
    ensure!(kind == "tracker.issue_assigned" && addressed == [APP_USER.to_owned()]);
    ensure!(owner == t.org_a, "the event is the connecting org's");
    ensure!(
        !payload.to_string().contains(LEAK)
            && payload.to_string().contains("[REDACTED:github_token]"),
        "redacted before it is stored: {payload}"
    );
    ensure!(redactions.contains(&"github_token".to_owned()));
    let raw: String = sqlx::query_scalar(
        "SELECT r.ct FROM raw_payloads r JOIN gw_events e ON e.raw_id = r.id WHERE e.idempotency_key LIKE 'linear:dlv-1:%'",
    )
    .fetch_one(&api.sys)
    .await?;
    ensure!(!raw.contains("ghp_"), "the raw delivery is sealed");

    let events = "SELECT count(*) FROM gw_events";
    let before = count(&api, events).await?;
    let (status, answer) = linear_webhook(&http, &fake, assigned.clone()).await?;
    ensure!(
        status == 200 && answer["stored"] == 0 && answer["duplicates"] == 1,
        "a redelivery is stored once (control): {status} {answer}"
    );
    let mut forged = assigned.clone();
    forged["delivery"] = json!("dlv-forged");
    forged["sign_with"] = json!("not-the-secret");
    let (status, answer) = linear_webhook(&http, &fake, forged).await?;
    ensure!(
        status == 401 && answer["code"] == "signature_invalid",
        "a wrong signature (control): {status}"
    );
    let mut stale = assigned.clone();
    stale["delivery"] = json!("dlv-stale");
    stale["shift_secs"] = json!(-120);
    let (status, _) = linear_webhook(&http, &fake, stale).await?;
    ensure!(status == 401, "a stale delivery (control): {status}");
    let mut echo = assigned.clone();
    echo["delivery"] = json!("dlv-echo");
    echo["actor"] = json!({ "id": APP_USER, "name": "FX A", "type": "app" });
    let (status, answer) = linear_webhook(&http, &fake, echo).await?;
    ensure!(
        status == 200 && answer["stored"] == 0,
        "our own change is an echo (control): {answer}"
    );
    // a workspace no connection covers: signed right, not stored
    let other = json!({
        "action": "update", "type": "Issue", "organizationId": "lin-org-stranger", "data": issue(Some(APP_USER), "x"),
        "updatedFrom": { "assigneeId": null }, "webhookId": "dlv-stranger",
        "webhookTimestamp": time::OffsetDateTime::now_utc().unix_timestamp() * 1000,
        "actor": { "id": "lin-user-x", "name": "X", "type": "user" }
    })
    .to_string();
    let res = http
        .post(format!("{gw}/v1/webhooks/linear/{APP}"))
        .header("content-type", "application/json")
        .header(
            "linear-signature",
            ever_ops_plugin_connector_linear::sign(WEBHOOK_SECRET, other.as_bytes()),
        )
        .header("linear-delivery", "dlv-stranger")
        .body(other)
        .send()
        .await?;
    let answer: Value = res.json().await?;
    ensure!(
        answer["stored"] == 0 && answer["unconnected"] == 1,
        "an unconnected workspace (control): {answer}"
    );
    let res = http
        .post(format!("{gw}/hooks/linear/no-such-app"))
        .body("{}")
        .send()
        .await?;
    ensure!(
        res.status() == reqwest::StatusCode::NOT_FOUND,
        "an unknown app (control)"
    );
    let res = http
        .post(format!("{gw}/v1/webhooks/slack/{APP}/events"))
        .body("{}")
        .send()
        .await?;
    ensure!(
        res.status() == reqwest::StatusCode::NOT_FOUND,
        "a tool not enabled (control)"
    );
    ensure!(
        count(&api, events).await? == before,
        "no control stored anything"
    );
    // an over-long delivery id is hashed into the key: stored once, never a 503 the tool retries forever
    let long = json!({ "app_key": APP, "type": "Issue", "action": "update", "data": issue(Some(APP_USER), "retitled"),
                       "updated_from": { "title": "Old title" }, "delivery": "d".repeat(300) });
    let (status, answer) = linear_webhook(&http, &fake, long.clone()).await?;
    ensure!(
        status == 200 && answer["stored"] == 1,
        "an over-long Linear-Delivery: {status} {answer}"
    );
    let (status, answer) = linear_webhook(&http, &fake, long).await?;
    ensure!(
        status == 200 && answer["duplicates"] == 1,
        "its redelivery: {status} {answer}"
    );

    // an unassignment through the deployment path, and the counters
    let (status, answer) = linear_webhook(
        &http,
        &fake,
        json!({ "app_key": APP, "type": "Issue", "action": "update", "data": issue(None, "done"),
                "updated_from": { "assigneeId": APP_USER }, "delivery": "dlv-2" }),
    )
    .await?;
    ensure!(status == 200 && answer["stored"] == 1);
    let kind: String = sqlx::query_scalar(
        "SELECT kind FROM gw_events WHERE idempotency_key LIKE 'linear:dlv-2:%'",
    )
    .fetch_one(&api.sys)
    .await?;
    ensure!(kind == "tracker.issue_unassigned");
    let text = metrics.render();
    ensure!(
        text.contains("ever_ops_gw_inbound_requests_total{tool=\"linear\",result=\"stored\"} 3"),
        "{text}"
    );
    ensure!(text.contains(
        "ever_ops_gw_inbound_requests_total{tool=\"linear\",result=\"signature_invalid\"} 1"
    ));
    ensure!(text.contains(
        "ever_ops_gw_events_total{channel_kind=\"tracker\",kind=\"tracker.issue_assigned\"} 1"
    ));

    // a forgery costs the app's lookup and nothing more: with `connections` locked it is still refused at once (the
    // app's users are read only after the signature verifies)
    let mut locker = sqlx::PgConnection::connect(&api.world.db.admin_url).await?;
    let mut lock = locker.begin().await?;
    sqlx::query("LOCK TABLE connections IN ACCESS EXCLUSIVE MODE")
        .execute(&mut *lock)
        .await?;
    let forged = json!({ "action": "update", "type": "Issue", "organizationId": ORG, "data": issue(Some(APP_USER), "x"),
                         "webhookTimestamp": time::OffsetDateTime::now_utc().unix_timestamp() * 1000 })
    .to_string();
    let refused = http
        .post(format!("{gw}/v1/webhooks/linear/{APP}"))
        .header(
            "linear-signature",
            ever_ops_plugin_connector_linear::sign("not-the-secret", forged.as_bytes()),
        )
        .header("linear-delivery", "dlv-locked")
        .timeout(Duration::from_secs(3))
        .body(forged)
        .send()
        .await
        .map(|r| r.status());
    lock.rollback().await?;
    locker.close().await?;
    ensure!(
        matches!(refused, Ok(s) if s == reqwest::StatusCode::UNAUTHORIZED),
        "a forgery waited on the connections table: {refused:?}"
    );

    // ── retention: the worker sweeps raw deliveries past their 72 h and lapsed connect states ─────────────────
    sqlx::query(
        "UPDATE raw_payloads SET received_at = now() - interval '73 hours', expires_at = now() - interval '1 hour' \
         WHERE id = (SELECT raw_id FROM gw_events WHERE idempotency_key LIKE 'linear:dlv-1:%')",
    )
    .execute(&api.sys)
    .await?;
    let lapsed = sqlx::query(
        "UPDATE connection_states SET created_at = now() - interval '1 hour', \
           expires_at = now() - interval '50 minutes' WHERE used_at IS NULL",
    )
    .execute(&api.sys)
    .await?
    .rows_affected();
    ensure!(lapsed >= 1, "an unused connect state to lapse");
    let raws = "SELECT count(*) FROM raw_payloads";
    let raw_before = count(&api, raws).await?;
    // the worker role cannot delete them itself (the definer function only)
    let denied = sqlx::query("DELETE FROM raw_payloads")
        .execute(&api.sys)
        .await;
    let sqlstate = denied.err().and_then(|e| {
        e.as_database_error()
            .and_then(|d| d.code().map(std::borrow::Cow::into_owned))
    });
    ensure!(
        sqlstate.as_deref() == Some("42501"),
        "the worker role holds no DELETE on raw_payloads: {sqlstate:?}"
    );
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    let worker = tokio::spawn(ever_ops_worker::run(
        api.sys.clone(),
        Arc::new(ever_ops_worker::WorkerHealth::default()),
        Duration::from_millis(50),
        Arc::new(ever_ops_worker::Jobs::default()),
        async move {
            let _ = stopped.await;
        },
    ));
    let mut swept = false;
    for _ in 0..100 {
        if count(&api, raws).await? == raw_before - 1 {
            swept = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let _ = stop.send(());
    worker.await?;
    ensure!(
        swept,
        "the worker loop never swept the expired raw delivery"
    );
    let (raw_id, states_lapsed): (Option<Uuid>, i64) = sqlx::query_as(
        "SELECT (SELECT raw_id FROM gw_events WHERE idempotency_key LIKE 'linear:dlv-1:%'), \
                (SELECT count(*) FROM connection_states WHERE expires_at < now())",
    )
    .fetch_one(&api.sys)
    .await?;
    ensure!(
        raw_id.is_none() && states_lapsed == 0,
        "the event stays without its raw body ({raw_id:?}); lapsed states left: {states_lapsed}"
    );
    ensure!(
        count(&api, raws).await? >= 1
            && count(&api, "SELECT count(*) FROM connection_states").await? >= 1,
        "fresh raw deliveries and used connect states are kept"
    );

    // ── coverage: every operation this suite owns was called and answered per contract ──────────────
    let uncovered = api.contract.uncovered_where(|o| {
        o.template.contains("/connections")
            || o.template.ends_with("/routes")
            || o.template.starts_with("/v1/staff/gateway/")
    });
    ensure!(
        uncovered.is_empty(),
        "operations never exercised: {uncovered:?}"
    );
    api.world.db.drop_database().await?;
    Ok(())
}
