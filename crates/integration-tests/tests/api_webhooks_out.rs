// SPDX-License-Identifier: Apache-2.0
//! Outbound webhooks (api-spec §5.5, §5A.1, §10), every answer checked against `/v1/openapi.json`.
//!
//! Covers: an org owner (or a key with `webhooks:manage`) and a provider (`provider.settings.write`) register
//! endpoints — `https`, public hosts, the owner's event vocabulary, at most 10 active — and get the signing secret
//! once (an idempotent replay never repeats it); the worker fans an event out to the subscribed endpoints and
//! delivers it with Standard Webhooks headers that verify against the secret, the provider's slug in the payload;
//! a refused, failed or non-2xx attempt is retried on the schedule and the last one gives up; a disabled endpoint
//! receives nothing. Known-bad controls: http, private, loopback, link-local, local names, credentials in the URL,
//! a foreign event, a member, a key without the scope, an operator, another org's and another provider's
//! endpoints, a host that resolves to a private address at delivery time (DNS rebinding), a test on a disabled
//! endpoint, an instance without the connectors key.

use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use anyhow::{Context, Result, ensure};
use axum::http::StatusCode;
use ever_ops_integration_tests::api::{Answer, Api, Req};
use ever_ops_plugin_webhooks::{Net, Outgoing};
use serde_json::{Value, json};
use uuid::Uuid;

const KEK: &str = "5745424b4f4f4b535745424b4f4f4b535745424b4f4f4b535745424b4f4f4b53";

fn expect(answer: &Answer, status: StatusCode, what: &str) -> Result<()> {
    ensure!(
        answer.status == status,
        "{what}: expected {status}, got {} {}",
        answer.status,
        answer.json
    );
    Ok(())
}

fn expect_code(answer: &Answer, status: StatusCode, code: &str, what: &str) -> Result<()> {
    ensure!(
        answer.status == status && answer.json["code"] == code,
        "{what}: expected {status} `{code}`, got {} {}",
        answer.status,
        answer.json
    );
    Ok(())
}

fn field_code(answer: &Answer) -> &str {
    answer.json["errors"][0]["code"]
        .as_str()
        .unwrap_or_default()
}

/// One request the worker sent.
#[derive(Debug, Clone)]
struct Sent {
    host: String,
    addr: SocketAddr,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

/// The network of the test: fixed DNS answers, a recorded POST.
#[derive(Default)]
struct FakeNet {
    sent: Mutex<Vec<Sent>>,
}

#[async_trait::async_trait]
impl Net for FakeNet {
    async fn resolve(&self, host: &str, port: u16) -> Result<Vec<SocketAddr>, String> {
        match host {
            "hooks.example.com" | "flaky.example.com" | "provider-hooks.example.com" => {
                Ok(vec![SocketAddr::new([93, 184, 216, 34].into(), port)])
            }
            // public when it was registered, private now
            "rebind.example.com" => Ok(vec![SocketAddr::new([10, 0, 0, 7].into(), port)]),
            _ => Err("no such host".to_owned()),
        }
    }

    async fn post(&self, req: Outgoing<'_>) -> Result<u16, String> {
        self.sent.lock().map_err(|e| e.to_string())?.push(Sent {
            host: req.host.to_owned(),
            addr: req.addr,
            headers: req
                .headers
                .iter()
                .map(|(k, v)| ((*k).to_owned(), v.clone()))
                .collect(),
            body: req.body.to_vec(),
        });
        Ok(if req.host == "flaky.example.com" {
            500
        } else {
            204
        })
    }
}

fn header<'a>(s: &'a Sent, name: &str) -> Option<&'a str> {
    s.headers
        .iter()
        .find(|(k, _)| k == name)
        .map(|(_, v)| v.as_str())
}

#[tokio::test]
async fn without_the_connectors_key_no_endpoint_is_registered() -> Result<()> {
    let api = Api::new().await?;
    let t = api.world.t.clone();
    let owner = api.sign_in(&t.org_a_owner.1, "web").await?;
    expect_code(
        &api.post(
            &format!("/v1/client/orgs/{}/webhook-endpoints", t.org_a),
            Req::as_(&owner).idem().json(
                json!({ "url": "https://hooks.example.com/x", "events": ["approval.decided"] }),
            ),
        )
        .await?,
        StatusCode::SERVICE_UNAVAILABLE,
        "not_configured",
        "no connectors key on this instance",
    )?;
    api.world.db.drop_database().await?;
    Ok(())
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn endpoints_fan_out_signed_deliveries_and_the_ssrf_guard() -> Result<()> {
    let api = Api::with_env(&[("EVER_OPS_CONNECTORS_KEK", KEK)]).await?;
    let t = api.world.t.clone();
    let org_a = t.org_a;
    let owner = api.sign_in(&t.org_a_owner.1, "web").await?;
    let endpoints = format!("/v1/client/orgs/{org_a}/webhook-endpoints");

    // ── registration ──────────────────────────────────────────────────────────────────────────────
    let req = Req::as_(&owner).idem().json(json!({
        "url": "https://hooks.example.com/ever-ops",
        "events": ["instance.state_changed", "approval.decided", "instance.state_changed"]
    }));
    let created = api.post(&endpoints, req.clone()).await?;
    expect(
        &created,
        StatusCode::CREATED,
        "an owner registers an endpoint",
    )?;
    let secret = created.json["secret"]
        .as_str()
        .context("the secret, once")?
        .to_owned();
    ensure!(
        secret.starts_with("whsec_")
            && created.json["events"] == json!(["approval.decided", "instance.state_changed"])
            && created.json["status"] == "active",
        "{}",
        created.json
    );
    let endpoint = created.json["id"].as_str().context("id")?.to_owned();
    let replay = api.post(&endpoints, req).await?;
    ensure!(
        replay.headers.get("idempotent-replayed").is_some() && replay.json.get("secret").is_none(),
        "a replay never repeats the secret: {}",
        replay.json
    );
    let listed = api.get(&endpoints, Req::as_(&owner)).await?;
    expect(&listed, StatusCode::OK, "list")?;
    ensure!(
        !listed.json.to_string().contains(&secret)
            && listed.json["items"][0]["id"] == endpoint.as_str(),
        "{}",
        listed.json
    );
    let stored: Vec<u8> =
        sqlx::query_scalar("SELECT secret_ciphertext FROM webhook_endpoints WHERE id = $1::uuid")
            .bind(&endpoint)
            .fetch_one(&api.sys)
            .await?;
    ensure!(
        !String::from_utf8_lossy(&stored).contains(secret.trim_start_matches("whsec_")),
        "the secret is sealed at rest"
    );
    for (url, code, what) in [
        ("http://hooks.example.com/x", "https_required", "plain http"),
        ("https://127.0.0.1/x", "not_public", "loopback"),
        ("https://10.0.0.5/x", "not_public", "a private address"),
        (
            "https://169.254.169.254/latest/meta-data",
            "not_public",
            "cloud metadata",
        ),
        ("https://[::1]/x", "not_public", "IPv6 loopback"),
        ("https://localhost/x", "not_public", "localhost"),
        (
            "https://metadata.google.internal/x",
            "not_public",
            "an internal name",
        ),
        (
            "https://user:pw@hooks.example.com/x",
            "credentials",
            "credentials in the URL",
        ),
    ] {
        let a = api
            .post(
                &endpoints,
                Req::as_(&owner)
                    .idem()
                    .json(json!({ "url": url, "events": ["approval.decided"] })),
            )
            .await?;
        ensure!(
            a.status == StatusCode::UNPROCESSABLE_ENTITY && field_code(&a) == code,
            "{what} (control): {} {}",
            a.status,
            a.json
        );
    }
    for (events, what) in [
        (
            json!(["catalog.moderated"]),
            "a provider event on a customer endpoint",
        ),
        (json!([]), "no event"),
        (json!(["invoice.paid"]), "an unknown event"),
    ] {
        expect_code(
            &api.post(
                &endpoints,
                Req::as_(&owner)
                    .idem()
                    .json(json!({ "url": "https://hooks.example.com/y", "events": events })),
            )
            .await?,
            StatusCode::UNPROCESSABLE_ENTITY,
            "validation",
            &format!("{what} (control)"),
        )?;
    }
    // a member, a key without the scope, and a key with it
    let member = {
        let mut c = api.sys.acquire().await?;
        let u = ever_ops_domain_identities::ensure_user(&mut c, "member-a@example.test", "Member")
            .await?;
        sqlx::query("INSERT INTO memberships (org_id, user_id, role) VALUES ($1, $2, 'member')")
            .bind(org_a)
            .bind(u)
            .execute(&mut *c)
            .await?;
        drop(c);
        api.sign_in("member-a@example.test", "web").await?
    };
    expect_code(
        &api.get(&endpoints, Req::as_(&member)).await?,
        StatusCode::FORBIDDEN,
        "forbidden",
        "a member (control)",
    )?;
    let key = |scopes: Value| {
        let api = &api;
        let owner = owner.clone();
        async move {
            let a = api
                .post(
                    &format!("/v1/client/orgs/{org_a}/api-keys"),
                    Req::as_(&owner)
                        .idem()
                        .json(json!({ "name": "ci", "scopes": scopes })),
                )
                .await?;
            a.json["key"].as_str().map(ToOwned::to_owned).context("key")
        }
    };
    let reader = key(json!(["billing:read"])).await?;
    expect_code(
        &api.get(&endpoints, Req::as_(&reader)).await?,
        StatusCode::FORBIDDEN,
        "scope_missing",
        "a key without webhooks:manage (control)",
    )?;
    let manager = key(json!(["webhooks:manage"])).await?;
    let flaky = api
        .post(
            &endpoints,
            Req::as_(&manager).idem().json(
                json!({ "url": "https://flaky.example.com/hook", "events": ["instance.state_changed"] }),
            ),
        )
        .await?;
    expect(
        &flaky,
        StatusCode::CREATED,
        "a key with webhooks:manage registers one",
    )?;
    // a key whose creator is no longer an owner manages nothing
    let demoted_key = {
        let mut c = api.sys.acquire().await?;
        let u = ever_ops_domain_identities::ensure_user(&mut c, "owner2-a@example.test", "Owner 2")
            .await?;
        sqlx::query("INSERT INTO memberships (org_id, user_id, role) VALUES ($1, $2, 'owner')")
            .bind(org_a)
            .bind(u)
            .execute(&mut *c)
            .await?;
        drop(c);
        let owner2 = api.sign_in("owner2-a@example.test", "web").await?;
        let k = api
            .post(
                &format!("/v1/client/orgs/{org_a}/api-keys"),
                Req::as_(&owner2)
                    .idem()
                    .json(json!({ "name": "ci", "scopes": ["webhooks:manage"] })),
            )
            .await?;
        sqlx::query("UPDATE memberships SET role = 'member' WHERE org_id = $1 AND user_id = $2")
            .bind(org_a)
            .bind(u)
            .execute(&api.sys)
            .await?;
        k.json["key"].as_str().context("key")?.to_owned()
    };
    expect_code(
        &api.get(&endpoints, Req::as_(&demoted_key)).await?,
        StatusCode::FORBIDDEN,
        "forbidden",
        "a key whose creator is no longer an owner (control)",
    )?;
    // a trailing dot: the endpoint is stored (and called) by the name that was checked
    let dotted = api
        .post(
            &endpoints,
            Req::as_(&owner)
                .idem()
                .json(json!({ "url": "https://Hooks.Example.com./dot", "events": ["task.done"] })),
        )
        .await?;
    expect(&dotted, StatusCode::CREATED, "a trailing-dot URL")?;
    ensure!(
        dotted.json["url"] == "https://hooks.example.com/dot",
        "{}",
        dotted.json
    );
    let rebind = api
        .post(
            &endpoints,
            Req::as_(&owner).idem().json(
                json!({ "url": "https://rebind.example.com/hook", "events": ["instance.state_changed"] }),
            ),
        )
        .await?;
    expect(
        &rebind,
        StatusCode::CREATED,
        "a host that does not resolve yet",
    )?;
    let (flaky, rebind) = (
        flaky.json["id"].as_str().context("id")?.to_owned(),
        rebind.json["id"].as_str().context("id")?.to_owned(),
    );
    // another org: nothing of A's is visible or usable
    let owner_b_email: String = sqlx::query_scalar("SELECT email::text FROM users WHERE id = $1")
        .bind(t.org_b_owner)
        .fetch_one(&api.sys)
        .await?;
    let owner_b = api.sign_in(&owner_b_email, "web").await?;
    expect_code(
        &api.get(&endpoints, Req::as_(&owner_b)).await?,
        StatusCode::NOT_FOUND,
        "not_found",
        "another org's endpoints (control)",
    )?;
    expect_code(
        &api.post(
            &format!(
                "/v1/client/orgs/{}/webhook-endpoints/{endpoint}/test",
                t.org_b
            ),
            Req::as_(&owner_b),
        )
        .await?,
        StatusCode::NOT_FOUND,
        "not_found",
        "another org's endpoint through one's own org (control)",
    )?;

    // ── the provider's endpoints ──────────────────────────────────────────────────────────────────
    let powner = api.sign_in(&t.provider_a_owner.1, "web").await?;
    api.second_factor(&powner, "/v1/provider/2fa").await?;
    let pendpoints = "/v1/provider/agency-a/webhook-endpoints";
    let pcreated = api
        .post(
            pendpoints,
            Req::as_(&powner).idem().json(json!({
                "url": "https://provider-hooks.example.com/ever-ops",
                "events": ["engagement.state_changed", "catalog.moderated"]
            })),
        )
        .await?;
    expect(
        &pcreated,
        StatusCode::CREATED,
        "the provider registers an endpoint",
    )?;
    let psecret = pcreated.json["secret"]
        .as_str()
        .context("secret")?
        .to_owned();
    expect_code(
        &api.post(
            pendpoints,
            Req::as_(&powner).idem().json(
                json!({ "url": "https://provider-hooks.example.com/x", "events": ["approval.decided"] }),
            ),
        )
        .await?,
        StatusCode::UNPROCESSABLE_ENTITY,
        "validation",
        "a customer event on a provider endpoint (control)",
    )?;
    let operator = {
        let mut c = api.sys.acquire().await?;
        let u =
            ever_ops_domain_identities::ensure_user(&mut c, "op-a@example.test", "Op A").await?;
        sqlx::query(
            "INSERT INTO provider_members (provider_id, user_id, role, person_id) \
             SELECT $1, $2, 'operator', id FROM people WHERE slug = 'fx-a-op'",
        )
        .bind(t.provider_a)
        .bind(u)
        .execute(&mut *c)
        .await?;
        drop(c);
        let s = api.sign_in("op-a@example.test", "web").await?;
        api.second_factor(&s, "/v1/provider/2fa").await?;
        s
    };
    expect_code(
        &api.get(pendpoints, Req::as_(&operator)).await?,
        StatusCode::FORBIDDEN,
        "scope_missing",
        "an operator (control)",
    )?;
    expect_code(
        &api.get("/v1/provider/agency-b/webhook-endpoints", Req::as_(&powner))
            .await?,
        StatusCode::FORBIDDEN,
        "not_provider_member",
        "another provider's endpoints (control)",
    )?;

    // ── events and deliveries ─────────────────────────────────────────────────────────────────────
    let net = Arc::new(FakeNet::default());
    let jobs = ever_ops_worker::Jobs {
        provisioner: None,
        provision: ever_ops_worker::jobs::ProvisionConfig::default(),
        evernow: None,
        webhooks: Some(ever_ops_worker::jobs::WebhookJobs {
            settings: ever_ops_plugin_webhooks::deliver::DeliverySettings {
                kek: ever_ops_auth::sealed::SealKey::parse(KEK)?,
                allow_hosts: Vec::new(),
            },
            net: net.clone(),
        }),
        ..Default::default()
    };
    let tested = api
        .post(&format!("{endpoints}/{endpoint}/test"), Req::as_(&owner))
        .await?;
    expect(&tested, StatusCode::ACCEPTED, "a test event")?;
    expect_code(
        &api.post(&format!("{endpoints}/{endpoint}/test"), Req::as_(&owner))
            .await?,
        StatusCode::TOO_MANY_REQUESTS,
        "rate_limited",
        "a second test within 30 seconds (control)",
    )?;
    // the customer pauses an instance: instance.state_changed for every subscribed endpoint of org A
    let instance: Uuid = sqlx::query_scalar(
        "SELECT i.id FROM agent_instances i JOIN engagements e ON e.id = i.engagement_id \
         WHERE e.code = 'FX-A-01' ORDER BY i.id LIMIT 1",
    )
    .fetch_one(&api.sys)
    .await?;
    expect(
        &api.post(
            &format!("/v1/client/instances/{instance}/pause"),
            Req::as_(&owner).idem().json(json!({})),
        )
        .await?,
        StatusCode::ACCEPTED,
        "the customer pauses an instance",
    )?;
    ever_ops_worker::jobs::run_due(&api.sys, &jobs, 50).await?;
    ever_ops_worker::jobs::run_due(&api.sys, &jobs, 50).await?;
    let sent = net.sent.lock().map_err(|e| anyhow::anyhow!("{e}"))?.clone();
    let to_hooks: Vec<&Sent> = sent
        .iter()
        .filter(|s| s.host == "hooks.example.com")
        .collect();
    ensure!(
        to_hooks.len() == 2 && sent.iter().all(|s| s.host != "rebind.example.com"),
        "the test and the pause reached hooks.example.com, nothing reached the rebound host: {sent:?}"
    );
    let now = time::OffsetDateTime::now_utc().unix_timestamp();
    for s in &to_hooks {
        ever_ops_evernow_api::webhook::verify(
            &secret,
            header(s, "webhook-id"),
            header(s, "webhook-timestamp"),
            header(s, "webhook-signature"),
            &s.body,
            now,
        )
        .map_err(|e| anyhow::anyhow!("the signature verifies: {e}"))?;
        ensure!(
            s.addr == SocketAddr::new([93, 184, 216, 34].into(), 443),
            "pinned to the checked address"
        );
    }
    let bodies: Vec<Value> = to_hooks
        .iter()
        .map(|s| serde_json::from_slice(&s.body).unwrap_or_default())
        .collect();
    let paused = bodies
        .iter()
        .find(|b| b["type"] == "instance.state_changed")
        .context("the pause event")?;
    ensure!(
        paused["data"]["instance_id"] == instance.to_string()
            && paused["data"]["provider"] == "agency-a"
            && paused["data"].get("provider_id").is_none()
            && bodies.iter().any(|b| b["type"] == "webhook.test"),
        "{bodies:?}"
    );
    // the signature of another secret never verifies (control)
    ensure!(
        ever_ops_evernow_api::webhook::verify(
            &psecret,
            header(to_hooks[0], "webhook-id"),
            header(to_hooks[0], "webhook-timestamp"),
            header(to_hooks[0], "webhook-signature"),
            &to_hooks[0].body,
            now,
        )
        .is_err(),
        "another endpoint's secret does not verify (control)"
    );
    let log = |id: &str| format!("{endpoints}/{id}/deliveries");
    let delivered = api.get(&log(&endpoint), Req::as_(&owner)).await?;
    expect(&delivered, StatusCode::OK, "the delivery log")?;
    ensure!(
        delivered.json["items"]
            .as_array()
            .is_some_and(|i| i.len() == 2
                && i.iter()
                    .all(|d| d["state"] == "delivered" && d["last_status"] == 204)),
        "{}",
        delivered.json
    );
    let refused = api.get(&log(&rebind), Req::as_(&owner)).await?;
    ensure!(
        refused.json["items"][0]["state"] == "retrying"
            && refused.json["items"][0]["last_error"]
                .as_str()
                .is_some_and(|e| e.contains("not public"))
            && refused.json["items"][0]["next_attempt_at"].is_string(),
        "a host that now resolves to a private address is refused at delivery (DNS rebinding control): {}",
        refused.json
    );
    let failed = api.get(&log(&flaky), Req::as_(&owner)).await?;
    ensure!(
        failed.json["items"][0]["state"] == "retrying"
            && failed.json["items"][0]["last_status"] == 500,
        "a 500 answer is retried: {}",
        failed.json
    );
    let (wait, queued): (f64, i64) = sqlx::query_as(
        "SELECT extract(epoch FROM d.next_attempt_at - d.last_attempt_at)::float8, \
           (SELECT count(*) FROM ops_job j WHERE j.kind = 'webhook.deliver' AND j.completed_at IS NULL \
              AND (j.payload ->> 'delivery')::bigint = d.id AND j.run_at > now()) \
         FROM webhook_deliveries d WHERE d.endpoint_id = $1::uuid",
    )
    .bind(&flaky)
    .fetch_one(&api.sys)
    .await?;
    ensure!(
        (299.0..=301.0).contains(&wait) && queued == 1,
        "the next attempt in 5 minutes: {wait} s, {queued} job"
    );
    // the last attempt gives up — the fifth dead delivery in a row, so the endpoint is disabled
    let flaky_delivery: i64 = sqlx::query_scalar(
        "UPDATE webhook_deliveries SET attempts = 5 WHERE endpoint_id = $1::uuid RETURNING id",
    )
    .bind(&flaky)
    .fetch_one(&api.sys)
    .await?;
    sqlx::query(
        "INSERT INTO webhook_deliveries (endpoint_id, outbox_id, event_type, attempts, given_up_at) \
         SELECT $1::uuid, 'dead-' || n, 'instance.state_changed', 6, now() FROM generate_series(1, 4) n",
    )
    .bind(&flaky)
    .execute(&api.sys)
    .await?;
    let settings = ever_ops_plugin_webhooks::deliver::DeliverySettings {
        kek: ever_ops_auth::sealed::SealKey::parse(KEK)?,
        allow_hosts: Vec::new(),
    };
    let last = ever_ops_plugin_webhooks::deliver::deliver(
        &api.sys,
        &settings,
        net.as_ref(),
        &json!({ "delivery": flaky_delivery }),
    )
    .await
    .map_err(|e| anyhow::anyhow!("{e:?}"))?;
    ensure!(
        matches!(
            last,
            ever_ops_plugin_webhooks::deliver::Attempt::GaveUp {
                status: Some(500),
                ..
            }
        ),
        "{last:?}"
    );
    let gave_up = api.get(&log(&flaky), Req::as_(&owner)).await?;
    ensure!(
        gave_up.json["items"].as_array().is_some_and(|i| i
            .iter()
            .any(|d| d["id"] == flaky_delivery && d["state"] == "given_up" && d["attempts"] == 6)),
        "{}",
        gave_up.json
    );
    let after_dead = api.get(&endpoints, Req::as_(&owner)).await?;
    ensure!(
        after_dead.json["items"].as_array().is_some_and(|i| i
            .iter()
            .any(|e| e["id"] == flaky.as_str()
                && e["status"] == "disabled"
                && e["disabled_reason"] == "dead_deliveries")),
        "five dead deliveries in a row disable the endpoint: {}",
        after_dead.json
    );
    // a stale job (a re-run after a crash) does nothing: one delivery, one retry chain
    let stale = ever_ops_plugin_webhooks::deliver::deliver(
        &api.sys,
        &settings,
        net.as_ref(),
        &json!({ "delivery": flaky_delivery, "attempt": 0 }),
    )
    .await
    .map_err(|e| anyhow::anyhow!("{e:?}"))?;
    ensure!(
        stale == ever_ops_plugin_webhooks::deliver::Attempt::AlreadySettled,
        "{stale:?}"
    );
    let rebind_delivery: i64 = sqlx::query_scalar(
        "SELECT id FROM webhook_deliveries WHERE endpoint_id = $1::uuid ORDER BY id LIMIT 1",
    )
    .bind(&rebind)
    .fetch_one(&api.sys)
    .await?;
    let sent_before = net.sent.lock().map_err(|e| anyhow::anyhow!("{e}"))?.len();
    let stale = ever_ops_plugin_webhooks::deliver::deliver(
        &api.sys,
        &settings,
        net.as_ref(),
        &json!({ "delivery": rebind_delivery, "attempt": 0 }),
    )
    .await
    .map_err(|e| anyhow::anyhow!("{e:?}"))?;
    ensure!(
        stale == ever_ops_plugin_webhooks::deliver::Attempt::AlreadySettled
            && net.sent.lock().map_err(|e| anyhow::anyhow!("{e}"))?.len() == sent_before,
        "a duplicate of an attempt already made sends nothing: {stale:?}"
    );

    // ── the staff kill switch reaches the provider's endpoint ─────────────────────────────────────
    api.make_staff("ops@ever.example.test", &["platform.engagements.suspend"])
        .await?;
    let staff = api.sign_in("ops@ever.example.test", "admin").await?;
    api.second_factor(&staff, "/v1/staff/2fa").await?;
    let a_eng: Uuid = sqlx::query_scalar("SELECT id FROM engagements WHERE code = 'FX-A-01'")
        .fetch_one(&api.sys)
        .await?;
    expect(
        &api.post(
            &format!("/v1/staff/engagements/{a_eng}/suspend"),
            Req::as_(&staff)
                .idem()
                .json(json!({ "reason": "webhook test" })),
        )
        .await?,
        StatusCode::OK,
        "staff suspend",
    )?;
    ever_ops_worker::jobs::run_due(&api.sys, &jobs, 50).await?;
    ever_ops_worker::jobs::run_due(&api.sys, &jobs, 50).await?;
    let sent = net.sent.lock().map_err(|e| anyhow::anyhow!("{e}"))?.clone();
    let to_provider: Vec<&Sent> = sent
        .iter()
        .filter(|s| s.host == "provider-hooks.example.com")
        .collect();
    ensure!(to_provider.len() == 1, "{sent:?}");
    ever_ops_evernow_api::webhook::verify(
        &psecret,
        header(to_provider[0], "webhook-id"),
        header(to_provider[0], "webhook-timestamp"),
        header(to_provider[0], "webhook-signature"),
        &to_provider[0].body,
        now,
    )
    .map_err(|e| anyhow::anyhow!("the provider's signature verifies: {e}"))?;
    let pbody: Value = serde_json::from_slice(&to_provider[0].body)?;
    ensure!(
        pbody["type"] == "engagement.state_changed"
            && pbody["data"]["engagement_id"] == a_eng.to_string()
            && pbody["data"]["provider"] == "agency-a",
        "{pbody}"
    );

    let pid = pcreated.json["id"].as_str().context("id")?.to_owned();
    expect(
        &api.post(&format!("{pendpoints}/{pid}/test"), Req::as_(&powner))
            .await?,
        StatusCode::ACCEPTED,
        "the provider's test event",
    )?;
    ever_ops_worker::jobs::run_due(&api.sys, &jobs, 50).await?;
    ever_ops_worker::jobs::run_due(&api.sys, &jobs, 50).await?;
    let plog = api
        .get(&format!("{pendpoints}/{pid}/deliveries"), Req::as_(&powner))
        .await?;
    expect(&plog, StatusCode::OK, "the provider's delivery log")?;
    ensure!(
        plog.json["items"]
            .as_array()
            .is_some_and(|i| i.len() == 2 && i.iter().all(|d| d["state"] == "delivered")),
        "{}",
        plog.json
    );
    sqlx::query("UPDATE providers SET status = 'suspended' WHERE id = $1")
        .bind(t.provider_a)
        .execute(&api.sys)
        .await?;
    expect_code(
        &api.post(&format!("{pendpoints}/{pid}/test"), Req::as_(&powner))
            .await?,
        StatusCode::FORBIDDEN,
        "provider_suspended",
        "a suspended provider sends no test (control)",
    )?;
    sqlx::query("UPDATE providers SET status = 'active' WHERE id = $1")
        .bind(t.provider_a)
        .execute(&api.sys)
        .await?;
    expect(
        &api.delete(&format!("{pendpoints}/{pid}"), Req::as_(&powner))
            .await?,
        StatusCode::NO_CONTENT,
        "the provider disables its endpoint",
    )?;

    // ── disabling ─────────────────────────────────────────────────────────────────────────────────
    expect(
        &api.delete(&format!("{endpoints}/{endpoint}"), Req::as_(&owner))
            .await?,
        StatusCode::NO_CONTENT,
        "disable",
    )?;
    expect(
        &api.delete(&format!("{endpoints}/{endpoint}"), Req::as_(&owner))
            .await?,
        StatusCode::NO_CONTENT,
        "disable again",
    )?;
    expect_code(
        &api.post(&format!("{endpoints}/{endpoint}/test"), Req::as_(&owner))
            .await?,
        StatusCode::CONFLICT,
        "invalid_state",
        "a test on a disabled endpoint (control)",
    )?;
    let pending_rebind: i64 = sqlx::query_scalar(
        "SELECT id FROM webhook_deliveries WHERE endpoint_id = $1::uuid ORDER BY id LIMIT 1",
    )
    .bind(&rebind)
    .fetch_one(&api.sys)
    .await?;
    expect(
        &api.delete(&format!("{endpoints}/{rebind}"), Req::as_(&owner))
            .await?,
        StatusCode::NO_CONTENT,
        "disable the rebound endpoint",
    )?;
    let ended = ever_ops_plugin_webhooks::deliver::deliver(
        &api.sys,
        &settings,
        net.as_ref(),
        &json!({ "delivery": pending_rebind }),
    )
    .await
    .map_err(|e| anyhow::anyhow!("{e:?}"))?;
    ensure!(
        matches!(
            ended,
            ever_ops_plugin_webhooks::deliver::Attempt::GaveUp { status: None, .. }
        ),
        "a disabled endpoint's pending delivery gives up: {ended:?}"
    );
    // the limit: 10 active endpoints
    let mut refused = None;
    for n in 0..12 {
        let a = api
            .post(
                &endpoints,
                Req::as_(&owner).idem().json(json!({
                    "url": format!("https://hooks.example.com/{n}"), "events": ["task.done"]
                })),
            )
            .await?;
        if a.status == StatusCode::CONFLICT {
            refused = Some(a);
            break;
        }
        expect(&a, StatusCode::CREATED, "another endpoint")?;
    }
    let refused = refused.context("the limit never answered")?;
    expect_code(
        &refused,
        StatusCode::CONFLICT,
        "limit_reached",
        "an eleventh active endpoint (control)",
    )?;
    let active = api.get(&endpoints, Req::as_(&owner)).await?;
    ensure!(
        active.json["items"]
            .as_array()
            .map(|i| i.iter().filter(|e| e["status"] == "active").count())
            == Some(10),
        "{}",
        active.json
    );
    let audit: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM audit_events WHERE target_kind = 'webhook_endpoint'",
    )
    .fetch_one(&api.sys)
    .await?;
    ensure!(
        audit >= 14,
        "every registration and disable is audited: {audit}"
    );

    // ── coverage ──────────────────────────────────────────────────────────────────────────────────
    let mine = |o: &ever_ops_integration_tests::contract::Operation| {
        o.template.contains("/webhook-endpoints")
    };
    let uncovered = api.contract.uncovered_where(mine);
    ensure!(
        uncovered.is_empty(),
        "webhook-endpoint operations never exercised: {uncovered:?}"
    );
    api.world.db.drop_database().await?;
    Ok(())
}
