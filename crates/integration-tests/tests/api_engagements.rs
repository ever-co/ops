// SPDX-License-Identifier: Apache-2.0
#![allow(
    clippy::print_stderr,
    reason = "the suite prints its evidence: operation counts"
)]
//! Engagements (agent / team / human) and instance requests through the Ever One contract
//! (api-spec §5.2, §5.2B, §5.6, §5A.4, §6.3, §6.4, §8A): every answer checked against
//! `/v1/openapi.json`, every engagement and instance operation exercised.
//!
//! Covers: the three surfaces' reads under RLS (another tenant's engagement or instance answers
//! `404`), gate settings (read), the customer's **direct door** (no money: `draft` on the provider's
//! desk; `buy_on_ever_now` for a profile sold on Ever Now; provider mismatch; a person sold only in a
//! team; a team at capacity; an Ever Now-only provider), staff create / edit / start, and an instance
//! request that the worker job `instance.provision` turns into an Ever One machine — through the
//! vendored client against the vendored `platform-fake` as caller `ever-ops` (label `engagement`) —
//! with the known-bad control: an unregistered caller is refused, the instance is `failed` and the
//! job parked.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use anyhow::{Context, Result, ensure};
use async_trait::async_trait;
use axum::http::StatusCode;
use ever_ops_integration_tests::api::{Answer, Api, Req};
use ever_ops_platform_api::{
    MachineAccepted, MachineSpec, MachineView, PlatformError, Provisioner,
};
use ever_ops_plugin_platform_ever_one::{PlatformConfig, PlatformEverOne};
use ever_ops_worker::Jobs;
use serde_json::json;
use uuid::Uuid;

fn expect(a: &Answer, status: StatusCode, what: &str) -> Result<()> {
    ensure!(
        a.status == status,
        "{what}: expected {status}, got {} {}",
        a.status,
        a.json
    );
    Ok(())
}

fn expect_code(a: &Answer, status: StatusCode, code: &str, what: &str) -> Result<()> {
    ensure!(
        a.status == status && a.code() == code,
        "{what}: expected {status} `{code}`, got {} {}",
        a.status,
        a.json
    );
    Ok(())
}

fn codes(a: &Answer) -> Vec<String> {
    a.json["items"]
        .as_array()
        .map(|i| {
            i.iter()
                .filter_map(|e| e["code"].as_str().map(ToOwned::to_owned))
                .collect()
        })
        .unwrap_or_default()
}

async fn id_of(api: &Api, sql: &str) -> Result<Uuid> {
    sqlx::query_scalar(sqlx::AssertSqlSafe(sql.to_owned()))
        .fetch_one(&api.sys)
        .await
        .with_context(|| sql.to_owned())
}

fn jobs_for(base_url: &str, caller: &str) -> Result<Jobs> {
    let p = PlatformEverOne::new(&PlatformConfig::fake(base_url, caller))
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    Ok(Jobs {
        provisioner: Some(Arc::new(p)),
        provision: ever_ops_worker::jobs::ProvisionConfig::default(),
        evernow: None,
        webhooks: None,
        ..Default::default()
    })
}

/// A provisioner whose machine reads fail `failures_left` times (a read timing out after Ever One
/// accepted the machine).
struct FlakyRead {
    inner: PlatformEverOne,
    failures_left: AtomicUsize,
}

#[async_trait]
impl Provisioner for FlakyRead {
    fn name(&self) -> &'static str {
        "flaky-read"
    }

    async fn ensure_tenant(&self, tenant: &str, key: &str) -> Result<(), PlatformError> {
        self.inner.ensure_tenant(tenant, key).await
    }

    async fn create_machine(
        &self,
        spec: &MachineSpec,
        key: &str,
    ) -> Result<MachineAccepted, PlatformError> {
        self.inner.create_machine(spec, key).await
    }

    async fn machine(&self, machine_id: &str) -> Result<MachineView, PlatformError> {
        if self
            .failures_left
            .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_sub(1))
            .is_ok()
        {
            return Err(PlatformError::Unavailable(
                "read timed out (test)".to_owned(),
            ));
        }
        self.inner.machine(machine_id).await
    }
}

fn ever_one_platform_api_quota(
    max_machines: u32,
) -> ever_one_platform_api::provisioner::TenantQuota {
    ever_one_platform_api::provisioner::TenantQuota {
        max_machines: Some(max_machines),
        ..Default::default()
    }
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn engagements_direct_door_staff_and_instances_through_ever_one() -> Result<()> {
    let api = Api::new().await?;
    let t = api.world.t.clone();
    let org_a = t.org_a;
    let a_eng = id_of(&api, "SELECT id FROM engagements WHERE code = 'FX-A-01'").await?;
    let a_team_eng = id_of(&api, "SELECT id FROM engagements WHERE code = 'FX-A-02'").await?;
    let b_eng = id_of(&api, "SELECT id FROM engagements WHERE code = 'FX-B-01'").await?;
    let a_inst = id_of(
        &api,
        "SELECT i.id FROM agent_instances i JOIN engagements e ON e.id = i.engagement_id WHERE e.code = 'FX-A-01'",
    )
    .await?;
    let b_inst = id_of(
        &api,
        "SELECT i.id FROM agent_instances i JOIN engagements e ON e.id = i.engagement_id WHERE e.code = 'FX-B-01' LIMIT 1",
    )
    .await?;

    // ── customer reads ────────────────────────────────────────────────────────────────────────────
    let buyer = api.sign_in(&t.org_a_owner.1, "web").await?;
    let list = api
        .get(
            &format!("/v1/client/orgs/{org_a}/engagements"),
            Req::as_(&buyer),
        )
        .await?;
    expect(&list, StatusCode::OK, "customer engagements")?;
    let mine = codes(&list);
    ensure!(
        mine.contains(&"FX-A-01".to_owned())
            && mine.contains(&"FX-A-02".to_owned())
            && !mine.iter().any(|c| c.starts_with("FX-B")),
        "{mine:?}"
    );
    let team = list.json["items"]
        .as_array()
        .and_then(|i| i.iter().find(|e| e["code"] == "FX-A-02"))
        .context("team engagement")?;
    ensure!(
        team["kind"] == "team"
            && team["team"]["billing_mode_label"] == "Billed as a team"
            && team["provider"]["slug"] == "agency-a",
        "{team}"
    );
    expect(
        &api.get(
            &format!("/v1/client/orgs/{org_a}/engagements?state=active&provider=agency-a"),
            Req::as_(&buyer),
        )
        .await?,
        StatusCode::OK,
        "filtered",
    )?;
    expect_code(
        &api.get(
            &format!("/v1/client/orgs/{org_a}/engagements?state=running"),
            Req::as_(&buyer),
        )
        .await?,
        StatusCode::UNPROCESSABLE_ENTITY,
        "validation",
        "closed state enum",
    )?;
    let one = api
        .get(&format!("/v1/client/engagements/{a_eng}"), Req::as_(&buyer))
        .await?;
    expect(&one, StatusCode::OK, "customer engagement")?;
    ensure!(
        one.json["instances"]
            .as_array()
            .is_some_and(|i| i.len() == 1 && i[0]["id"] == a_inst.to_string())
            && one.json["customer"]["slug"].is_string(),
        "{}",
        one.json
    );
    expect_code(
        &api.get(&format!("/v1/client/engagements/{b_eng}"), Req::as_(&buyer))
            .await?,
        StatusCode::NOT_FOUND,
        "not_found",
        "another org's engagement",
    )?;
    let gate = api
        .get(
            &format!("/v1/client/engagements/{a_eng}/gate"),
            Req::as_(&buyer),
        )
        .await?;
    expect(&gate, StatusCode::OK, "gate")?;
    ensure!(
        gate.json["gate_mode"] == "no_gate"
            && gate.json["production_deploy_approved"] == true
            && gate.json["waiver"]["gate_mode"] == "no_gate"
            && gate.json["deploy_consents"][0]["env"] == "production",
        "{}",
        gate.json
    );
    expect_code(
        &api.get(
            &format!("/v1/client/engagements/{b_eng}/gate"),
            Req::as_(&buyer),
        )
        .await?,
        StatusCode::NOT_FOUND,
        "not_found",
        "another org's gate",
    )?;
    let instances = api
        .get(
            &format!("/v1/client/orgs/{org_a}/instances"),
            Req::as_(&buyer),
        )
        .await?;
    expect(&instances, StatusCode::OK, "customer instances")?;
    ensure!(
        instances.json["items"].as_array().map(Vec::len) == Some(2),
        "{}",
        instances.json
    );
    let filtered = api
        .get(
            &format!("/v1/client/orgs/{org_a}/instances?engagement={a_team_eng}"),
            Req::as_(&buyer),
        )
        .await?;
    ensure!(
        filtered.json["items"].as_array().map(Vec::len) == Some(1)
            && filtered.json["items"][0]["team_seat"].is_string(),
        "{}",
        filtered.json
    );
    let inst = api
        .get(&format!("/v1/client/instances/{a_inst}"), Req::as_(&buyer))
        .await?;
    expect(&inst, StatusCode::OK, "customer instance")?;
    ensure!(
        inst.json["agent"]["badge"] == "automated"
            && inst.json.get("machine").is_none()
            && inst.json.get("runtime").is_none(),
        "client DTO without machine / runtime data: {}",
        inst.json
    );
    expect_code(
        &api.get(&format!("/v1/client/instances/{b_inst}"), Req::as_(&buyer))
            .await?,
        StatusCode::NOT_FOUND,
        "not_found",
        "another org's instance",
    )?;
    // A key reads what its scopes allow.
    let key = api
        .post(
            &format!("/v1/client/orgs/{org_a}/api-keys"),
            Req::as_(&buyer)
                .idem()
                .json(json!({ "name": "inst", "scopes": ["instances:read"] })),
        )
        .await?;
    let key = key.json["key"].as_str().context("key")?.to_owned();
    expect_code(
        &api.get(
            &format!("/v1/client/orgs/{org_a}/engagements"),
            Req::as_(&key),
        )
        .await?,
        StatusCode::FORBIDDEN,
        "scope_missing",
        "key without engagements:read",
    )?;
    expect(
        &api.get(
            &format!("/v1/client/orgs/{org_a}/instances"),
            Req::as_(&key),
        )
        .await?,
        StatusCode::OK,
        "key with instances:read",
    )?;

    // ── the direct door (no money in Ever Ops) ───────────────────────────────────────────────────────
    let door = format!("/v1/client/orgs/{org_a}/engagements");
    let ask =
        json!({ "provider": "agency-a", "agent": "fx-a-automated", "intent": "hire", "hours": 40 });
    let asked = api
        .post(
            &door,
            Req::as_(&buyer)
                .header("idempotency-key", "door-fx-a-automated-01")
                .json(ask.clone()),
        )
        .await?;
    expect(&asked, StatusCode::ACCEPTED, "direct door")?;
    ensure!(
        asked.json["state"] == "draft"
            && asked.json["kind"] == "agent"
            && asked.json["next"] == "provider_review",
        "{}",
        asked.json
    );
    let replay = api
        .post(
            &door,
            Req::as_(&buyer)
                .header("idempotency-key", "door-fx-a-automated-01")
                .json(ask.clone()),
        )
        .await?;
    ensure!(
        replay.status == StatusCode::ACCEPTED
            && replay.json["engagement_id"] == asked.json["engagement_id"]
            && replay.headers.get("idempotent-replayed").is_some(),
        "replay"
    );
    let mut priced = ask.clone();
    priced["hourly_rate"] = json!(29);
    expect_code(
        &api.post(&door, Req::as_(&buyer).idem().json(priced))
            .await?,
        StatusCode::UNPROCESSABLE_ENTITY,
        "validation",
        "the door accepts no price",
    )?;
    expect_code(
        &api.post(
            &door,
            Req::as_(&buyer).idem().json(
                json!({ "provider": "agency-a", "agent": "fx-a-automated", "intent": "trial" }),
            ),
        )
        .await?,
        StatusCode::UNPROCESSABLE_ENTITY,
        "validation",
        "trials apply elsewhere",
    )?;
    expect_code(
        &api.post(&door, Req::as_(&buyer).idem().json(json!({ "provider": "agency-a", "agent": "fx-a-automated", "team": "fx-a-team", "intent": "hire" })))
            .await?,
        StatusCode::UNPROCESSABLE_ENTITY,
        "validation",
        "exactly one subject",
    )?;
    expect_code(
        &api.post(
            &door,
            Req::as_(&buyer).idem().json(
                json!({ "provider": "agency-a", "agent": "fx-c-operated", "intent": "hire" }),
            ),
        )
        .await?,
        StatusCode::UNPROCESSABLE_ENTITY,
        "provider_mismatch",
        "another provider's agent",
    )?;
    expect_code(
        &api.post(&door, Req::as_(&key).idem().json(ask.clone()))
            .await?,
        StatusCode::FORBIDDEN,
        "key_not_allowed",
        "the door needs the owner in person",
    )?;
    expect_code(
        &api.post(
            &door,
            Req::as_(&buyer)
                .idem()
                .json(json!({ "provider": "agency-a", "team": "fx-a-team", "intent": "hire" })),
        )
        .await?,
        StatusCode::CONFLICT,
        "team_at_capacity",
        "the team runs its one engagement (concurrency 1)",
    )?;
    sqlx::query("UPDATE people SET sold_alone_in_ops = false WHERE slug = 'fx-a-lead'")
        .execute(&api.sys)
        .await?;
    expect_code(
        &api.post(
            &door,
            Req::as_(&buyer)
                .idem()
                .json(json!({ "provider": "agency-a", "person": "fx-a-lead", "intent": "hire" })),
        )
        .await?,
        StatusCode::CONFLICT,
        "invalid_state",
        "a person sold only in a team",
    )?;
    // The fixture lists fx-a-operated on Ever Now (an active profile link); give it its URL.
    sqlx::query(
        "UPDATE ever_now_profile_links SET profile_url = 'https://now.ever.co/@fx-a-operated' \
         WHERE handle = 'fx-a-operated'",
    )
    .execute(&api.sys)
    .await?;
    let listed = api
        .post(
            &door,
            Req::as_(&buyer).idem().json(
                json!({ "provider": "agency-a", "agent": "fx-a-operated", "intent": "hire" }),
            ),
        )
        .await?;
    expect_code(
        &listed,
        StatusCode::CONFLICT,
        "buy_on_ever_now",
        "a profile sold on Ever Now",
    )?;
    ensure!(
        listed.json["buy_more_url"] == "https://now.ever.co/@fx-a-operated",
        "{}",
        listed.json
    );
    sqlx::query("UPDATE providers SET integrates_via = 'ever_now_only' WHERE slug = 'agency-a'")
        .execute(&api.sys)
        .await?;
    expect_code(
        &api.post(&door, Req::as_(&buyer).idem().json(ask.clone()))
            .await?,
        StatusCode::CONFLICT,
        "buy_on_ever_now",
        "an Ever Now-only provider has no direct door",
    )?;
    sqlx::query(
        "UPDATE providers SET integrates_via = 'ever_now_and_direct' WHERE slug = 'agency-a'",
    )
    .execute(&api.sys)
    .await?;
    // Only what the public catalogue sells: an unlisted (team-only) agent has no door.
    sqlx::query("UPDATE agent_profiles SET listed = false WHERE slug = 'fx-a-automated'")
        .execute(&api.sys)
        .await?;
    expect_code(
        &api.post(&door, Req::as_(&buyer).idem().json(ask.clone()))
            .await?,
        StatusCode::UNPROCESSABLE_ENTITY,
        "validation",
        "an unlisted agent",
    )?;
    sqlx::query("UPDATE agent_profiles SET listed = true WHERE slug = 'fx-a-automated'")
        .execute(&api.sys)
        .await?;

    // ── provider reads ─────────────────────────────────────────────────────────────────────────────
    let owner = api.sign_in(&t.provider_a_owner.1, "web").await?;
    api.second_factor(&owner, "/v1/provider/2fa").await?;
    let desk = api
        .get(
            "/v1/provider/agency-a/engagements?state=draft",
            Req::as_(&owner),
        )
        .await?;
    expect(&desk, StatusCode::OK, "provider desk")?;
    let draft = desk.json["items"]
        .as_array()
        .and_then(|i| i.iter().find(|e| e["id"] == asked.json["engagement_id"]))
        .context("the draft is on the provider's desk")?;
    ensure!(
        draft["requested"]["agent"] == "fx-a-automated"
            && draft["requested"]["hours"] == 40
            && draft["customer"]["name"]
                .as_str()
                .is_some_and(|n| !n.is_empty())
            && draft["channel"] == "direct",
        "the provider sees its customer's name and the request: {draft}"
    );
    let pe = api
        .get(
            &format!("/v1/provider/agency-a/engagements/{a_eng}"),
            Req::as_(&owner),
        )
        .await?;
    expect(&pe, StatusCode::OK, "provider engagement")?;
    expect(
        &api.get(
            &format!("/v1/provider/agency-a/engagements/{a_eng}/gate"),
            Req::as_(&owner),
        )
        .await?,
        StatusCode::OK,
        "provider gate",
    )?;
    expect_code(
        &api.get(
            &format!("/v1/provider/agency-a/engagements/{b_eng}"),
            Req::as_(&owner),
        )
        .await?,
        StatusCode::NOT_FOUND,
        "not_found",
        "another provider's engagement",
    )?;

    // ── staff: create, edit, start ─────────────────────────────────────────────────────────────────
    api.make_staff(
        "ops@ever.test",
        &["platform.engagements.write", "platform.provisioning.run"],
    )
    .await?;
    let staff = api.sign_in("ops@ever.test", "admin").await?;
    api.second_factor(&staff, "/v1/staff/2fa").await?;
    let all = api
        .get("/v1/staff/engagements?provider=agency-a", Req::as_(&staff))
        .await?;
    expect(&all, StatusCode::OK, "staff engagements")?;
    ensure!(
        !codes(&all).iter().any(|c| c.starts_with("FX-B")),
        "provider filter"
    );
    let draft_body = json!({ "org_id": org_a, "provider": "agency-a", "kind": "agent", "agent": "fx-a-automated",
        "channel": "direct", "direct_source": "offline", "code": "ACME-77" });
    let created = api
        .post(
            "/v1/staff/engagements",
            Req::as_(&staff).idem().json(draft_body.clone()),
        )
        .await?;
    expect(&created, StatusCode::CREATED, "staff create")?;
    let eng = created.json["id"].as_str().context("id")?.to_owned();
    expect_code(
        &api.post(
            "/v1/staff/engagements",
            Req::as_(&staff).idem().json(draft_body.clone()),
        )
        .await?,
        StatusCode::UNPROCESSABLE_ENTITY,
        "validation",
        "the code is taken in the org",
    )?;
    let mut no_source = draft_body.clone();
    no_source["code"] = json!("ACME-78");
    no_source["direct_source"] = serde_json::Value::Null;
    expect_code(
        &api.post(
            "/v1/staff/engagements",
            Req::as_(&staff).idem().json(no_source),
        )
        .await?,
        StatusCode::UNPROCESSABLE_ENTITY,
        "validation",
        "a direct engagement names its source",
    )?;
    let mut priced = draft_body.clone();
    priced["code"] = json!("ACME-79");
    priced["price_minor"] = json!(2900);
    expect_code(
        &api.post(
            "/v1/staff/engagements",
            Req::as_(&staff).idem().json(priced),
        )
        .await?,
        StatusCode::UNPROCESSABLE_ENTITY,
        "validation",
        "no price on an engagement",
    )?;
    let human = api
        .post(
            "/v1/staff/engagements",
            Req::as_(&staff).idem().json(
                json!({ "org_id": org_a, "provider": "agency-a", "kind": "human",
                "person": "fx-a-op", "channel": "direct", "direct_source": "upwork" }),
            ),
        )
        .await?;
    expect(&human, StatusCode::CREATED, "staff human engagement")?;
    let got = api
        .get(&format!("/v1/staff/engagements/{eng}"), Req::as_(&staff))
        .await?;
    expect(&got, StatusCode::OK, "staff engagement")?;
    let rev = got.json["rev"].as_str().context("rev")?.to_owned();
    expect_code(
        &api.patch(
            &format!("/v1/staff/engagements/{eng}"),
            Req::as_(&staff)
                .header("if-match", "\"1\"")
                .json(json!({ "state": "active" })),
        )
        .await?,
        StatusCode::CONFLICT,
        "stale",
        "stale",
    )?;
    let started = api
        .patch(
            &format!("/v1/staff/engagements/{eng}"),
            Req::as_(&staff)
                .header("if-match", &rev)
                .json(json!({ "state": "active", "starts_at": "2026-11-10T09:00:00Z", "lead_operator": "fx-a-op" })),
        )
        .await?;
    expect(&started, StatusCode::OK, "start")?;
    ensure!(
        started.json["state"] == "active" && started.json["started_at"].is_string(),
        "{}",
        started.json
    );
    expect_code(
        &api.patch(
            &format!("/v1/staff/engagements/{eng}"),
            Req::as_(&staff)
                .header("if-match", started.json["rev"].as_str().context("rev")?)
                .json(json!({ "state": "trial" })),
        )
        .await?,
        StatusCode::CONFLICT,
        "invalid_state",
        "active never goes back to trial",
    )?;
    expect(
        &api.get(
            &format!("/v1/staff/engagements/{eng}/gate"),
            Req::as_(&staff),
        )
        .await?,
        StatusCode::OK,
        "staff gate",
    )?;

    // ── an instance through Ever One (vendored client → vendored platform-fake, caller ever-ops) ─────
    let human_id = human.json["id"].as_str().context("id")?;
    expect_code(
        &api.post(
            "/v1/staff/instances",
            Req::as_(&staff)
                .idem()
                .json(json!({ "engagement_id": human_id, "agent_slug": "fx-a-automated" })),
        )
        .await?,
        StatusCode::CONFLICT,
        "invalid_state",
        "a human engagement has no instances",
    )?;
    expect_code(
        &api.post(
            "/v1/staff/instances",
            Req::as_(&staff)
                .idem()
                .json(json!({ "engagement_id": eng, "agent_slug": "fx-c-operated" })),
        )
        .await?,
        StatusCode::UNPROCESSABLE_ENTITY,
        "provider_mismatch",
        "another provider's agent",
    )?;
    // A team seat holds `instances` instances: FX-A-02's one agent seat is filled by the fixture's.
    expect_code(
        &api.post(
            "/v1/staff/instances",
            Req::as_(&staff)
                .idem()
                .json(json!({ "engagement_id": a_team_eng, "agent_slug": "fx-a-operated" })),
        )
        .await?,
        StatusCode::CONFLICT,
        "invalid_state",
        "every seat of the agent is filled",
    )?;
    let requested = api
        .post(
            "/v1/staff/instances",
            Req::as_(&staff).idem().json(
                json!({ "engagement_id": eng, "agent_slug": "fx-a-automated",
                "isolation": "sandbox", "size": "standard" }),
            ),
        )
        .await?;
    expect(&requested, StatusCode::ACCEPTED, "instance requested")?;
    let instance = requested.json["instance_id"]
        .as_str()
        .context("instance_id")?
        .to_owned();
    let queued = api
        .get(&format!("/v1/staff/instances/{instance}"), Req::as_(&staff))
        .await?;
    ensure!(
        queued.json["state"] == "requested"
            && queued.json["provisioning"]["state"] == "queued"
            && queued.json.get("machine").is_none(),
        "{}",
        queued.json
    );
    // Without a provisioner the job stays due (§8A failure policy).
    ensure!(
        ever_ops_worker::jobs::run_due(&api.sys, &Jobs::default(), 10).await? == 0,
        "no provisioner, no run"
    );

    let fake = ever_one_platform_fake::spawn(ever_one_platform_fake::FakeConfig::default()).await?;
    let ran =
        ever_ops_worker::jobs::run_due(&api.sys, &jobs_for(&fake.base_url(), "ever-ops")?, 10)
            .await?;
    ensure!(ran == 1, "one job ran, got {ran}");
    let provisioned = api
        .get(&format!("/v1/staff/instances/{instance}"), Req::as_(&staff))
        .await?;
    expect(&provisioned, StatusCode::OK, "staff instance")?;
    ensure!(
        provisioned.json["state"] == "provisioning"
            && provisioned.json["provisioning"]["state"] == "done"
            && provisioned.json["machine"]["platform_machine_id"].is_string(),
        "{}",
        provisioned.json
    );
    let machine_id = provisioned.json["machine"]["platform_machine_id"]
        .as_str()
        .context("machine")?
        .to_owned();
    let client = ever_one_platform_client::PlatformClient::new(
        ever_one_platform_client::ClientConfig::new(fake.base_url()).fake_caller("ever-ops"),
    )?;
    let view = client.machine(&machine_id).await?;
    ensure!(
        view.labels.get("engagement").cloned().flatten() == Some(eng.clone())
            && view.labels.get("agent").cloned().flatten().as_deref() == Some("fx-a-automated")
            && view.tenant_id == t.provider_a.to_string()
            && view.client_id.as_deref() == Some(org_a.to_string().as_str())
            && view.instance_id == instance,
        "Ever One got tenant = provider, client = org, label engagement: {view:?}"
    );
    // The mirror shows what Ever One placed (a VM backend answers `sandbox` with a VM).
    ensure!(
        provisioned.json["machine"]["isolation"] == view.isolation.as_str()
            && provisioned.json["machine"]["state"] == "running"
            && provisioned.json["machine"]["region"].is_string(),
        "mirror = Ever One's view: {} vs {view:?}",
        provisioned.json["machine"]
    );
    let tokens: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM enrollment_tokens WHERE instance_id = $1::uuid AND used_at IS NULL",
    )
    .bind(&instance)
    .fetch_one(&api.sys)
    .await?;
    ensure!(tokens == 1, "one enrollment token stored (hash only)");
    let seen = api
        .get(
            &format!("/v1/client/instances/{instance}"),
            Req::as_(&buyer),
        )
        .await?;
    ensure!(
        seen.json["state"] == "provisioning" && seen.json.get("machine").is_none(),
        "{}",
        seen.json
    );
    // Running the queue again changes nothing (the job is done; the instance left `requested`).
    ensure!(
        ever_ops_worker::jobs::run_due(&api.sys, &jobs_for(&fake.base_url(), "ever-ops")?, 10)
            .await?
            == 0,
        "nothing left"
    );

    // Known-bad control 1: a caller Ever One never registered is refused — the **caller**, not the
    // request: the job is parked, the instance stays `requested`; staff resume it once fixed.
    let second = api
        .post(
            "/v1/staff/instances",
            Req::as_(&staff)
                .idem()
                .json(json!({ "engagement_id": eng, "agent_slug": "fx-a-automated" })),
        )
        .await?;
    expect(&second, StatusCode::ACCEPTED, "second instance")?;
    let second_id = second.json["instance_id"]
        .as_str()
        .context("id")?
        .to_owned();
    ensure!(second_id != instance, "a new instance (next ordinal)");
    ever_ops_worker::jobs::run_due(&api.sys, &jobs_for(&fake.base_url(), "stranger")?, 10).await?;
    let held = api
        .get(
            &format!("/v1/staff/instances/{second_id}"),
            Req::as_(&staff),
        )
        .await?;
    ensure!(
        held.json["state"] == "requested"
            && held.json["provisioning"]["state"] == "parked"
            && held.json["provisioning"]["last_error"]
                .as_str()
                .is_some_and(|e| e.contains("forbidden")),
        "control: an unregistered caller is refused and the instance is left alone — {}",
        held.json
    );
    ensure!(
        ever_ops_worker::jobs::run_due(&api.sys, &jobs_for(&fake.base_url(), "ever-ops")?, 10)
            .await?
            == 0,
        "a parked job stays parked"
    );
    let resumed = api
        .post(
            &format!("/v1/staff/instances/{second_id}/retry-step"),
            Req::as_(&staff).idem(),
        )
        .await?;
    expect(&resumed, StatusCode::ACCEPTED, "retry-step")?;
    ensure!(
        ever_ops_worker::jobs::run_due(&api.sys, &jobs_for(&fake.base_url(), "ever-ops")?, 10)
            .await?
            == 1,
        "the resumed job runs"
    );
    let second_view = api
        .get(
            &format!("/v1/staff/instances/{second_id}"),
            Req::as_(&staff),
        )
        .await?;
    ensure!(
        second_view.json["state"] == "provisioning",
        "{}",
        second_view.json
    );
    expect_code(
        &api.post(
            &format!("/v1/staff/instances/{second_id}/retry-step"),
            Req::as_(&staff).idem(),
        )
        .await?,
        StatusCode::CONFLICT,
        "invalid_state",
        "nothing to retry once provisioning",
    )?;

    // A step that fails after Ever One accepted the machine (the read times out) is retried with the
    // byte-identical request under the same key: Ever One answers the same machine, never a second
    // one, and never `idempotency_mismatch`.
    let third = api
        .post(
            "/v1/staff/instances",
            Req::as_(&staff)
                .idem()
                .json(json!({ "engagement_id": eng, "agent_slug": "fx-a-automated" })),
        )
        .await?;
    let third_id = third.json["instance_id"].as_str().context("id")?.to_owned();
    let flaky = Arc::new(FlakyRead {
        inner: PlatformEverOne::new(&PlatformConfig::fake(fake.base_url(), "ever-ops"))
            .map_err(|e| anyhow::anyhow!("{e}"))?,
        failures_left: AtomicUsize::new(1),
    });
    let flaky_jobs = Jobs {
        provisioner: Some(flaky.clone()),
        provision: ever_ops_worker::jobs::ProvisionConfig::default(),
        evernow: None,
        webhooks: None,
        ..Default::default()
    };
    let measured = ever_ops_worker::WorkerMetrics::default();
    ever_ops_worker::jobs::run_due_measured(&api.sys, &flaky_jobs, 10, &measured).await?;
    let mid = api
        .get(&format!("/v1/staff/instances/{third_id}"), Req::as_(&staff))
        .await?;
    ensure!(
        mid.json["state"] == "requested" && mid.json["provisioning"]["state"] == "queued",
        "the failed read is retried later: {}",
        mid.json
    );
    sqlx::query("UPDATE ops_job SET run_at = now() WHERE payload->>'instance_id' = $1")
        .bind(&third_id)
        .execute(&api.sys)
        .await?;
    ever_ops_worker::jobs::run_due_measured(&api.sys, &flaky_jobs, 10, &measured).await?;
    // the registry's worker metrics saw both attempts (observability-spec §2.1: outcome ok | failed)
    let text = measured.render();
    ensure!(
        text.contains("ever_ops_jobs_total{kind=\"instance.provision\",outcome=\"failed\"} 1")
            && text.contains("ever_ops_jobs_total{kind=\"instance.provision\",outcome=\"ok\"} 1")
            && text.contains("ever_ops_job_duration_seconds_count{kind=\"instance.provision\"} 2"),
        "{text}"
    );
    let done = api
        .get(&format!("/v1/staff/instances/{third_id}"), Req::as_(&staff))
        .await?;
    ensure!(
        done.json["state"] == "provisioning"
            && done.json["provisioning"]["state"] == "done"
            && done.json["provisioning"]["attempts"] == 2,
        "{}",
        done.json
    );
    let machines = client
        .machines(&ever_one_platform_client::MachineQuery {
            instance_id: Some(third_id.clone()),
            ..Default::default()
        })
        .await?;
    ensure!(
        machines.items.len() == 1,
        "exactly one machine for the retried instance, got {}",
        machines.items.len()
    );
    let token_left: Option<serde_json::Value> = sqlx::query_scalar(
        "SELECT payload->'enroll' FROM ops_job WHERE payload->>'instance_id' = $1",
    )
    .bind(&third_id)
    .fetch_one(&api.sys)
    .await?;
    ensure!(
        token_left.is_none(),
        "the token leaves the job once the machine is mirrored"
    );

    // Known-bad control 2: Ever One refuses the **request** (the tenant's quota is full) → the
    // instance is `failed`, the job parked with Ever One's reason.
    client
        .put_tenant_quota(
            &t.provider_a.to_string(),
            &ever_one_platform_api_quota(3),
            Some("ops-test.quota"),
        )
        .await?;
    let fourth = api
        .post(
            "/v1/staff/instances",
            Req::as_(&staff)
                .idem()
                .json(json!({ "engagement_id": eng, "agent_slug": "fx-a-automated" })),
        )
        .await?;
    let fourth_id = fourth.json["instance_id"]
        .as_str()
        .context("id")?
        .to_owned();
    ever_ops_worker::jobs::run_due(&api.sys, &jobs_for(&fake.base_url(), "ever-ops")?, 10).await?;
    let failed = api
        .get(
            &format!("/v1/staff/instances/{fourth_id}"),
            Req::as_(&staff),
        )
        .await?;
    ensure!(
        failed.json["state"] == "failed"
            && failed.json["provisioning"]["state"] == "parked"
            && failed.json["provisioning"]["last_error"]
                .as_str()
                .is_some_and(|e| e.contains("quota")),
        "control: a refused request fails the instance — {}",
        failed.json
    );
    let listed = api
        .get(
            &format!("/v1/staff/instances?engagement={eng}"),
            Req::as_(&staff),
        )
        .await?;
    ensure!(
        listed.json["items"].as_array().map(Vec::len) == Some(4),
        "{}",
        listed.json
    );

    // ── coverage ──────────────────────────────────────────────────────────────────────────────────
    let mine = |t: &str| {
        (t.contains("/engagements") || t.contains("/instances"))
            && !t.ends_with("/hours")
            && !t.ends_with("/balance")
            && !t.starts_with("/v1/instance/")
            // the gate writes, retention and settings prove their coverage in `api_gate`
            && !t.contains("/deploy-")
            && !t.ends_with("/retention")
            && !t.ends_with("/settings")
            && !t.ends_with("/trusted-actions")
            // approvals and the plan prove their coverage in `api_approvals`
            && !t.ends_with("/approvals")
            && !t.ends_with("/send-plan")
            // tasks and diaries prove their coverage in `api_work`
            && !t.ends_with("/tasks")
            && !t.ends_with("/diary")
            // the lifecycle commands prove their coverage in `api_lifecycle`
            && !t.ends_with("/suspend")
            && !t.ends_with("/resume")
            && !t.ends_with("/end")
            && !t.ends_with("/end-request")
            && !t.ends_with("/pause")
            // the gateway's routes prove their coverage in `gateway_linear`
            && !t.ends_with("/routes")
            // time logs prove their coverage in `api_time_logs`
            && !t.ends_with("/time-logs")
            && !t.ends_with("/human-summary")
            // the offboarding record proves its coverage in `engagement_offboarding`
            && !t.contains("/offboarding")
    };
    let uncovered = api.contract.uncovered_where(|o| {
        mine(&o.template)
            && !(o.method == "PUT" && o.template.ends_with("/gate"))
            && !(o.method == "PATCH" && o.template == "/v1/client/instances/{id}")
    });
    ensure!(
        uncovered.is_empty(),
        "engagement / instance operations never exercised: {uncovered:?}"
    );
    eprintln!(
        "engagements: {} engagement + instance operations exercised and answered per contract",
        api.contract
            .operations()
            .iter()
            .filter(|o| mine(&o.template) && !(o.method == "PUT" && o.template.ends_with("/gate")))
            .count()
    );
    api.world.db.drop_database().await?;
    Ok(())
}
