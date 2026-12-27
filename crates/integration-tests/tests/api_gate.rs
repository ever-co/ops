// SPDX-License-Identifier: Apache-2.0
//! The customer's gate (api-spec §5.2B, §5.2C, §5.2 `settings`) and the provider's
//! trusted-kinds proposal (§5A.4), every answer checked against `/v1/openapi.json`.
//!
//! Covers: the gate read with the current waiver / consent texts and the `rev`; the provider proposes
//! trusted kinds (class R / G only — deploys, merges and forbidden kinds refused; a key, an operator, a
//! stale factor and a suspended provider refused; the same list again is a no-op; a proposal moves the
//! customer's `rev`; ten a day); the owner — in person, stepped up — moves through `provider_decides` (the
//! waiver records the list the owner was shown, the proposal is approved; a changed list is refused),
//! `no_gate` and back to `buyer_approves` (waiver and standing consents withdrawn, no step-up needed);
//! deploy environments (enabling needs the step-up, shrinking withdraws consents) and the standing deploy
//! consent (only under `no_gate`, only an enabled environment, only the current text; withdrawing is
//! idempotent and needs no step-up); retention 7–180; settings (letting members approve needs the
//! step-up). Every authorization rule has its known-bad control: a customer key, a member, a viewer, a
//! staff session, a stale sign-in (`reauth_required`), a missing / stale `If-Match`, another org's
//! engagement. Every change queues the runtime's `config.update` for the engagement's live instances —
//! an operated instance never carries the standing deploy consent.

use anyhow::{Context, Result, ensure};
use axum::http::StatusCode;
use ever_ops_integration_tests::api::{Answer, Api, Req};
use serde_json::{Value, json};
use uuid::Uuid;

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
        answer.status == status && answer.code() == code,
        "{what}: expected {status} `{code}`, got {} {}",
        answer.status,
        answer.json
    );
    Ok(())
}

async fn id_of(api: &Api, sql: &str) -> Result<Uuid> {
    sqlx::query_scalar(sqlx::AssertSqlSafe(sql.to_owned()))
        .fetch_one(&api.sys)
        .await
        .with_context(|| sql.to_owned())
}

async fn exec(api: &Api, sql: &str, user: Uuid) -> Result<()> {
    sqlx::query(sqlx::AssertSqlSafe(sql.to_owned()))
        .bind(user)
        .execute(&api.sys)
        .await
        .with_context(|| sql.to_owned())?;
    Ok(())
}

/// The newest `config.update` queued for an instance: `(config_version, frame)`.
async fn last_config(api: &Api, instance: Uuid) -> Result<Option<(i64, Value)>> {
    Ok(sqlx::query_as(
        "SELECT seq, data FROM ops_outbox WHERE topic = $1 AND event_type = 'config.update' ORDER BY seq DESC LIMIT 1",
    )
    .bind(format!("instance:{instance}:config"))
    .fetch_optional(&api.sys)
    .await?)
}

fn if_match(req: Req, rev: &Value) -> Req {
    req.header(
        "if-match",
        &format!("\"{}\"", rev.as_str().unwrap_or_default()),
    )
}

const AGE_SIGN_IN: &str = "UPDATE auth_sessions SET auth_time = now() - interval '1 hour' WHERE user_id = $1 AND revoked_at IS NULL";
const FRESH_SIGN_IN: &str =
    "UPDATE auth_sessions SET auth_time = now() WHERE user_id = $1 AND revoked_at IS NULL";

async fn customer_member(api: &Api, org: Uuid, email: &str, role: &str) -> Result<String> {
    let mut c = api.sys.acquire().await?;
    let user = ever_ops_domain_identities::ensure_user(&mut c, email, "Fixture").await?;
    sqlx::query("INSERT INTO memberships (org_id, user_id, role) VALUES ($1, $2, $3::role)")
        .bind(org)
        .bind(user)
        .bind(role)
        .execute(&mut *c)
        .await?;
    drop(c);
    api.sign_in(email, "web").await
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn gate_modes_waivers_deploys_retention_settings_and_trusted_kinds() -> Result<()> {
    let api = Api::new().await?;
    let t = api.world.t.clone();
    let org_a = t.org_a;
    let buyer_id = t.org_a_owner.0;
    let solo = id_of(&api, "SELECT id FROM engagements WHERE code = 'FX-A-01'").await?;
    let team = id_of(&api, "SELECT id FROM engagements WHERE code = 'FX-A-02'").await?;
    let b_eng = id_of(&api, "SELECT id FROM engagements WHERE code = 'FX-B-01'").await?;
    let team_inst = id_of(
        &api,
        "SELECT i.id FROM agent_instances i JOIN engagements e ON e.id = i.engagement_id WHERE e.code = 'FX-A-02'",
    )
    .await?;
    let solo_inst = id_of(
        &api,
        "SELECT i.id FROM agent_instances i JOIN engagements e ON e.id = i.engagement_id WHERE e.code = 'FX-A-01'",
    )
    .await?;
    // The provider_decides waiver text (the fixture world publishes the no_gate one and the consent).
    sqlx::query(
        "INSERT INTO legal_versions (kind, version, effective_at, package_ref, publication) \
         VALUES ('gate_waiver_provider_decides', '2026.11', '2026-11-01', 'legal/2026.11/waiver-provider-decides', 'published')",
    )
    .execute(&api.sys)
    .await?;

    let buyer = api.sign_in(&t.org_a_owner.1, "web").await?;
    let member = customer_member(&api, org_a, "member-a@example.test", "member").await?;
    let viewer = customer_member(&api, org_a, "viewer-a@example.test", "viewer").await?;
    let made = api
        .post(
            &format!("/v1/client/orgs/{org_a}/api-keys"),
            Req::as_(&buyer)
                .idem()
                .json(json!({ "name": "ci", "scopes": ["engagements:read", "approvals:decide"] })),
        )
        .await?;
    expect(&made, StatusCode::CREATED, "customer key")?;
    let key = made.json["key"].as_str().context("key")?.to_owned();
    api.make_staff("staff-gate@example.test", &["platform.engagements.write"])
        .await?;
    let staff = api.sign_in("staff-gate@example.test", "admin").await?;

    // ── the gate read ─────────────────────────────────────────────────────────────────────────────
    let gate_path = format!("/v1/client/engagements/{team}/gate");
    let gate = api.get(&gate_path, Req::as_(&buyer)).await?;
    expect(&gate, StatusCode::OK, "gate read")?;
    ensure!(
        gate.json["gate_mode"] == "buyer_approves"
            && gate.json["waiver_texts"]["no_gate"]["version"] == "2026.11"
            && gate.json["waiver_texts"]["provider_decides"]["version"] == "2026.11"
            && gate.json["deploy_consent_text"]["version"] == "2026.11"
            && gate.json["has_automated_agent"] == true
            && gate.json["provider_trusted_action_kinds"] == json!([])
            && gate.json["rev"].is_string(),
        "{}",
        gate.json
    );
    expect_code(
        &api.get(&gate_path, Req::as_(&staff)).await?,
        StatusCode::FORBIDDEN,
        "forbidden",
        "a staff session on the customer surface (control)",
    )?;

    // ── the provider proposes trusted kinds ───────────────────────────────────────────────────────
    let owner_a = api.sign_in(&t.provider_a_owner.1, "web").await?;
    api.second_factor(&owner_a, "/v1/provider/2fa").await?;
    let trusted_path = format!("/v1/provider/agency-a/engagements/{team}/trusted-actions");
    for bad in [
        "deploy.preview",
        "deploy.production",
        "pr.merge",
        "repo.delete",
        "message.ack",
        "rm.rf",
    ] {
        let answer = api
            .put(
                &trusted_path,
                Req::as_(&owner_a).json(json!({ "action_kinds": ["pr.ready", bad] })),
            )
            .await?;
        expect_code(
            &answer,
            StatusCode::UNPROCESSABLE_ENTITY,
            "validation",
            &format!("trusted {bad}"),
        )?;
    }
    let pk = api
        .post(
            "/v1/provider/agency-a/api-keys",
            Req::as_(&owner_a).idem().json(
                json!({ "name": "ci", "scopes": ["provider.engagements.read", "provider.engagements.write"] }),
            ),
        )
        .await?;
    expect(&pk, StatusCode::CREATED, "provider key")?;
    let pkey = pk.json["key"].as_str().context("pkey")?.to_owned();
    let one = json!({ "action_kinds": ["pr.ready"] });
    expect_code(
        &api.put(&trusted_path, Req::as_(&pkey).json(one.clone()))
            .await?,
        StatusCode::FORBIDDEN,
        "key_not_allowed",
        "a key never proposes trusted kinds (control)",
    )?;
    {
        let mut c = api.sys.acquire().await?;
        let op =
            ever_ops_domain_identities::ensure_user(&mut c, "op-a@example.test", "Op A").await?;
        sqlx::query(
            "INSERT INTO provider_members (provider_id, user_id, role) VALUES ($1, $2, 'operator')",
        )
        .bind(t.provider_a)
        .bind(op)
        .execute(&mut *c)
        .await?;
    }
    let operator = api.sign_in("op-a@example.test", "web").await?;
    api.second_factor(&operator, "/v1/provider/2fa").await?;
    expect_code(
        &api.put(&trusted_path, Req::as_(&operator).json(one.clone()))
            .await?,
        StatusCode::FORBIDDEN,
        "scope_missing",
        "an operator never proposes trusted kinds (control)",
    )?;
    expect_code(
        &api.put(
            &format!("/v1/provider/agency-a/engagements/{b_eng}/trusted-actions"),
            Req::as_(&owner_a).json(one.clone()),
        )
        .await?,
        StatusCode::NOT_FOUND,
        "not_found",
        "another provider's engagement",
    )?;
    sqlx::query("UPDATE providers SET status = 'suspended' WHERE id = $1")
        .bind(t.provider_a)
        .execute(&api.sys)
        .await?;
    expect_code(
        &api.put(&trusted_path, Req::as_(&owner_a).json(one.clone()))
            .await?,
        StatusCode::FORBIDDEN,
        "provider_suspended",
        "a suspended provider (control)",
    )?;
    sqlx::query("UPDATE providers SET status = 'active' WHERE id = $1")
        .bind(t.provider_a)
        .execute(&api.sys)
        .await?;
    // A factor older than 5 minutes is refused (control), then presented again.
    exec(
        &api,
        "UPDATE auth_sessions SET factor_presented_at = now() - interval '10 minutes' WHERE user_id = $1 AND revoked_at IS NULL",
        t.provider_a_owner.0,
    )
    .await?;
    expect_code(
        &api.put(&trusted_path, Req::as_(&owner_a).json(one.clone()))
            .await?,
        StatusCode::FORBIDDEN,
        "factor_stale",
        "a stale factor (control)",
    )?;
    exec(
        &api,
        "UPDATE auth_sessions SET factor_presented_at = now() WHERE user_id = $1 AND revoked_at IS NULL",
        t.provider_a_owner.0,
    )
    .await?;
    let first = api
        .put(
            &trusted_path,
            Req::as_(&owner_a).json(json!({ "action_kinds": ["issue.close"] })),
        )
        .await?;
    expect(&first, StatusCode::ACCEPTED, "first proposal")?;
    let rev_before = api.get(&gate_path, Req::as_(&buyer)).await?.json["rev"].clone();
    let proposed = api
        .put(
            &trusted_path,
            Req::as_(&owner_a)
                .json(json!({ "action_kinds": ["pr.ready", "branch.delete", "pr.ready"] })),
        )
        .await?;
    expect(&proposed, StatusCode::ACCEPTED, "proposal")?;
    ensure!(
        proposed.json["action_kinds"] == json!(["branch.delete", "pr.ready"])
            && proposed.json["state"] == "pending",
        "{}",
        proposed.json
    );
    let superseded: String = sqlx::query_scalar("SELECT state::text FROM approvals WHERE id = $1")
        .bind(Uuid::parse_str(
            first.json["approval_id"].as_str().unwrap_or_default(),
        )?)
        .fetch_one(&api.sys)
        .await?;
    ensure!(
        superseded == "superseded",
        "the older proposal: {superseded}"
    );
    let gate = api.get(&gate_path, Req::as_(&buyer)).await?;
    ensure!(
        gate.json["provider_trusted_action_kinds"] == json!(["branch.delete", "pr.ready"])
            && gate.json["trusted_actions_proposal"]["approval_id"] == proposed.json["approval_id"]
            && gate.json["trusted_action_kinds"] == json!([])
            && gate.json["rev"] != rev_before,
        "nothing applies before the customer accepts; the rev moved: {}",
        gate.json
    );
    let again = api
        .put(
            &trusted_path,
            Req::as_(&owner_a).json(json!({ "action_kinds": ["branch.delete", "pr.ready"] })),
        )
        .await?;
    expect(&again, StatusCode::ACCEPTED, "the same proposal again")?;
    ensure!(
        again.json["approval_id"] == proposed.json["approval_id"]
            && api.get(&gate_path, Req::as_(&buyer)).await?.json["rev"] == gate.json["rev"],
        "the same list again changes nothing: {}",
        again.json
    );
    let rev = gate.json["rev"].clone();

    // ── provider_decides: owner, in person, stepped up, with the current waiver and the list shown ──
    let shown = json!(["pr.ready", "branch.delete"]);
    let pd = json!({ "gate_mode": "provider_decides", "waiver_version": "2026.11", "trusted_action_kinds": shown });
    expect_code(
        &api.put(&gate_path, Req::as_(&buyer).idem().json(pd.clone()))
            .await?,
        StatusCode::PRECONDITION_REQUIRED,
        "precondition_required",
        "no If-Match",
    )?;
    expect_code(
        &api.put(
            &gate_path,
            if_match(Req::as_(&buyer).idem(), &rev_before).json(pd.clone()),
        )
        .await?,
        StatusCode::CONFLICT,
        "stale",
        "the rev from before the proposal",
    )?;
    expect_code(
        &api.put(
            &gate_path,
            if_match(Req::as_(&key).idem(), &rev).json(pd.clone()),
        )
        .await?,
        StatusCode::FORBIDDEN,
        "key_not_allowed",
        "a key never changes the gate (control)",
    )?;
    for (who, what) in [(&member, "a member"), (&viewer, "a viewer")] {
        expect_code(
            &api.put(
                &gate_path,
                if_match(Req::as_(who).idem(), &rev).json(pd.clone()),
            )
            .await?,
            StatusCode::FORBIDDEN,
            "forbidden",
            &format!("{what} never changes the gate (control)"),
        )?;
    }
    expect_code(
        &api.put(
            &format!("/v1/client/engagements/{b_eng}/gate"),
            if_match(Req::as_(&buyer).idem(), &rev).json(pd.clone()),
        )
        .await?,
        StatusCode::NOT_FOUND,
        "not_found",
        "another org's engagement",
    )?;
    // A sign-in older than 15 minutes: step up first (control).
    exec(&api, AGE_SIGN_IN, buyer_id).await?;
    let stale_auth = api
        .put(
            &gate_path,
            if_match(Req::as_(&buyer).idem(), &rev).json(pd.clone()),
        )
        .await?;
    expect_code(
        &stale_auth,
        StatusCode::FORBIDDEN,
        "reauth_required",
        "an old sign-in (control)",
    )?;
    ensure!(
        stale_auth.json["reauth_url"].is_string(),
        "{}",
        stale_auth.json
    );
    exec(&api, FRESH_SIGN_IN, buyer_id).await?;
    for (body, what) in [
        (
            json!({ "gate_mode": "provider_decides", "trusted_action_kinds": shown }),
            "no waiver",
        ),
        (
            json!({ "gate_mode": "provider_decides", "waiver_version": "2025.01", "trusted_action_kinds": shown }),
            "an old waiver",
        ),
    ] {
        let answer = api
            .put(
                &gate_path,
                if_match(Req::as_(&buyer).idem(), &rev).json(body),
            )
            .await?;
        expect_code(&answer, StatusCode::CONFLICT, "waiver_required", what)?;
        ensure!(
            answer.json["current_version"] == "2026.11",
            "{}",
            answer.json
        );
    }
    expect_code(
        &api.put(
            &gate_path,
            if_match(Req::as_(&buyer).idem(), &rev)
                .json(json!({ "gate_mode": "provider_decides", "waiver_version": "2026.11" })),
        )
        .await?,
        StatusCode::UNPROCESSABLE_ENTITY,
        "validation",
        "the list shown is required",
    )?;
    let changed = api
        .put(
            &gate_path,
            if_match(Req::as_(&buyer).idem(), &rev).json(json!({ "gate_mode": "provider_decides",
                "waiver_version": "2026.11", "trusted_action_kinds": ["issue.close"] })),
        )
        .await?;
    expect_code(
        &changed,
        StatusCode::CONFLICT,
        "trusted_list_changed",
        "a list the provider no longer proposes",
    )?;
    ensure!(
        changed.json["current"] == json!(["branch.delete", "pr.ready"]),
        "{}",
        changed.json
    );
    expect_code(
        &api.put(
            &gate_path,
            if_match(Req::as_(&buyer).idem(), &rev).json(json!({ "gate_mode": "yolo" })),
        )
        .await?,
        StatusCode::UNPROCESSABLE_ENTITY,
        "validation",
        "closed mode enum",
    )?;
    let req = if_match(Req::as_(&buyer).idem(), &rev).json(pd.clone());
    let set = api.put(&gate_path, req.clone()).await?;
    expect(&set, StatusCode::OK, "provider_decides")?;
    ensure!(
        set.json["gate_mode"] == "provider_decides"
            && set.json["trusted_action_kinds"] == json!(["branch.delete", "pr.ready"])
            && set.json["waiver"]["version"] == "2026.11"
            && set.json["waiver"]["trusted_action_kinds"] == json!(["branch.delete", "pr.ready"])
            && set.json.get("trusted_actions_proposal").is_none(),
        "{}",
        set.json
    );
    let replay = api.put(&gate_path, req).await?;
    ensure!(
        replay.status == StatusCode::OK
            && replay.headers.get("idempotent-replayed").is_some()
            && replay.json == set.json,
        "replay: {} {}",
        replay.status,
        replay.json
    );
    let accepted: String = sqlx::query_scalar("SELECT state::text FROM approvals WHERE id = $1")
        .bind(Uuid::parse_str(
            proposed.json["approval_id"].as_str().unwrap_or_default(),
        )?)
        .fetch_one(&api.sys)
        .await?;
    ensure!(accepted == "approved", "the proposal: {accepted}");
    let (v1, frame) = last_config(&api, team_inst)
        .await?
        .context("config.update queued")?;
    ensure!(
        frame["gate_mode"] == "provider_decides"
            && frame["managed"] == true
            && frame["config_version"] == json!(v1)
            && frame["gate"]["trusted_action_kinds"] == json!(["branch.delete", "pr.ready"])
            && frame["gate"]["waiver_ref"] == set.json["waiver"]["id"]
            && frame["retention_days"] == 30,
        "{frame}"
    );
    let audit: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM audit_events WHERE action = 'engagement.gate_mode_changed' AND target_id = $1",
    )
    .bind(team.to_string())
    .fetch_one(&api.sys)
    .await?;
    ensure!(audit == 1, "one audit row, got {audit}");
    let pg = api
        .get(
            &format!("/v1/provider/agency-a/engagements/{team}/gate"),
            Req::as_(&owner_a),
        )
        .await?;
    ensure!(
        pg.status == StatusCode::OK && pg.json["waiver"]["version"] == "2026.11",
        "the provider sees the same settings: {}",
        pg.json
    );

    // ── no_gate, deploy environments and the standing deploy consent ──────────────────────────────
    let ng = api
        .put(
            &gate_path,
            if_match(Req::as_(&buyer).idem(), &set.json["rev"])
                .json(json!({ "gate_mode": "no_gate", "waiver_version": "2026.11" })),
        )
        .await?;
    expect(&ng, StatusCode::OK, "no_gate")?;
    ensure!(
        ng.json["waiver"]["gate_mode"] == "no_gate" && ng.json["trusted_action_kinds"] == json!([]),
        "{}",
        ng.json
    );
    // The provider's list falls back to the last provider_decides waiver once nothing is proposed.
    ensure!(
        ng.json["provider_trusted_action_kinds"] == json!(["branch.delete", "pr.ready"]),
        "{}",
        ng.json
    );
    let envs_path = format!("/v1/client/engagements/{team}/deploy-envs");
    for (body, what) in [
        (json!({ "envs": ["Production"] }), "upper case"),
        (json!({ "envs": ["production", "production"] }), "twice"),
    ] {
        expect_code(
            &api.put(&envs_path, Req::as_(&buyer).json(body)).await?,
            StatusCode::UNPROCESSABLE_ENTITY,
            "validation",
            what,
        )?;
    }
    let prod = json!({ "envs": ["production", "staging"] });
    for (who, code, what) in [
        (&member, "forbidden", "a member"),
        (&key, "key_not_allowed", "a key"),
    ] {
        expect_code(
            &api.put(&envs_path, Req::as_(who).json(prod.clone()))
                .await?,
            StatusCode::FORBIDDEN,
            code,
            &format!("{what} never enables deploys (control)"),
        )?;
    }
    exec(&api, AGE_SIGN_IN, buyer_id).await?;
    expect_code(
        &api.put(&envs_path, Req::as_(&buyer).json(prod.clone()))
            .await?,
        StatusCode::FORBIDDEN,
        "reauth_required",
        "enabling an environment after an old sign-in (control)",
    )?;
    exec(&api, FRESH_SIGN_IN, buyer_id).await?;
    let envs = api.put(&envs_path, Req::as_(&buyer).json(prod)).await?;
    expect(&envs, StatusCode::OK, "deploy envs")?;
    ensure!(
        envs.json["deploy_envs"] == json!(["production", "staging"]),
        "{}",
        envs.json
    );
    let consents = format!("/v1/client/engagements/{team}/deploy-consents");
    let consent = |env: &str, version: &str| json!({ "env": env, "consent_version": version });
    expect_code(
        &api.post(
            &consents,
            Req::as_(&buyer).idem().json(consent("preview", "2026.11")),
        )
        .await?,
        StatusCode::FORBIDDEN,
        "deploy_not_enabled",
        "an environment not enabled",
    )?;
    expect_code(
        &api.post(
            &consents,
            Req::as_(&buyer)
                .idem()
                .json(consent("production", "2020.01")),
        )
        .await?,
        StatusCode::CONFLICT,
        "consent_required",
        "an old consent text",
    )?;
    expect_code(
        &api.post(
            &consents,
            Req::as_(&key).idem().json(consent("production", "2026.11")),
        )
        .await?,
        StatusCode::FORBIDDEN,
        "key_not_allowed",
        "a key never consents (control)",
    )?;
    exec(&api, AGE_SIGN_IN, buyer_id).await?;
    expect_code(
        &api.post(
            &consents,
            Req::as_(&buyer)
                .idem()
                .json(consent("production", "2026.11")),
        )
        .await?,
        StatusCode::FORBIDDEN,
        "reauth_required",
        "a consent after an old sign-in (control)",
    )?;
    exec(&api, FRESH_SIGN_IN, buyer_id).await?;
    let given = api
        .post(
            &consents,
            Req::as_(&buyer)
                .idem()
                .json(consent("production", "2026.11")),
        )
        .await?;
    expect(&given, StatusCode::CREATED, "consent")?;
    ensure!(
        given.json["deploy_consents"][0]["env"] == "production"
            && given.json["production_deploy_approved"] == true,
        "{}",
        given.json
    );
    // The team's instance is operated: its frame never carries the standing consent.
    let (_, frame) = last_config(&api, team_inst).await?.context("frame")?;
    ensure!(
        frame["gate_mode"] == "no_gate"
            && frame["gate"]["deploy_envs"] == json!(["production", "staging"])
            && frame["gate"]["production_deploy_approved"] == false
            && frame["gate"]["deploy_consents"] == json!([]),
        "an operated instance asks for every deploy: {frame}"
    );
    let again = api
        .post(
            &consents,
            Req::as_(&buyer)
                .idem()
                .json(consent("production", "2026.11")),
        )
        .await?;
    expect(
        &again,
        StatusCode::OK,
        "the same consent again changes nothing",
    )?;
    let withdraw = format!("/v1/client/engagements/{team}/deploy-consents/production");
    for (who, code, what) in [
        (&member, "forbidden", "a member"),
        (&key, "key_not_allowed", "a key"),
    ] {
        expect_code(
            &api.delete(&withdraw, Req::as_(who)).await?,
            StatusCode::FORBIDDEN,
            code,
            &format!("{what} never withdraws a consent (control)"),
        )?;
    }
    // Withdrawing only tightens: no step-up, and a repeat answers 204 again.
    exec(&api, AGE_SIGN_IN, buyer_id).await?;
    expect(
        &api.delete(&withdraw, Req::as_(&buyer)).await?,
        StatusCode::NO_CONTENT,
        "withdraw after an old sign-in",
    )?;
    expect(
        &api.delete(&withdraw, Req::as_(&buyer)).await?,
        StatusCode::NO_CONTENT,
        "withdraw again",
    )?;
    expect_code(
        &api.delete(
            &format!("/v1/client/engagements/{team}/deploy-consents/staging"),
            Req::as_(&buyer),
        )
        .await?,
        StatusCode::NOT_FOUND,
        "not_found",
        "an environment that never had a consent",
    )?;
    exec(&api, FRESH_SIGN_IN, buyer_id).await?;
    // Shrinking the environments withdraws their consents (and needs no step-up).
    expect(
        &api.post(
            &consents,
            Req::as_(&buyer).idem().json(consent("staging", "2026.11")),
        )
        .await?,
        StatusCode::CREATED,
        "a staging consent",
    )?;
    exec(&api, AGE_SIGN_IN, buyer_id).await?;
    let shrunk = api
        .put(
            &envs_path,
            Req::as_(&buyer).json(json!({ "envs": ["production"] })),
        )
        .await?;
    expect(&shrunk, StatusCode::OK, "shrink after an old sign-in")?;
    ensure!(
        shrunk.json["deploy_consents"] == json!([]),
        "{}",
        shrunk.json
    );
    let live: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM deploy_consents WHERE engagement_id = $1 AND withdrawn_at IS NULL",
    )
    .bind(team)
    .fetch_one(&api.sys)
    .await?;
    ensure!(live == 0, "the staging consent was withdrawn: {live} live");
    exec(&api, FRESH_SIGN_IN, buyer_id).await?;

    // The automated solo engagement: its frame carries the standing consent; going back to
    // buyer_approves — without a step-up, with a stale If-Match — withdraws it (database trigger).
    let solo_gate = api
        .get(
            &format!("/v1/client/engagements/{solo}/gate"),
            Req::as_(&buyer),
        )
        .await?;
    ensure!(
        solo_gate.json["production_deploy_approved"] == true,
        "{}",
        solo_gate.json
    );
    exec(&api, AGE_SIGN_IN, buyer_id).await?;
    let back = api
        .put(
            &format!("/v1/client/engagements/{solo}/gate"),
            Req::as_(&buyer)
                .idem()
                .header("if-match", "\"1\"")
                .json(json!({ "gate_mode": "buyer_approves" })),
        )
        .await?;
    expect(&back, StatusCode::OK, "back to buyer_approves")?;
    ensure!(
        back.json["gate_mode"] == "buyer_approves"
            && back.json["production_deploy_approved"] == false
            && back.json["deploy_consents"] == json!([])
            && back.json.get("waiver").is_none(),
        "{}",
        back.json
    );
    exec(&api, FRESH_SIGN_IN, buyer_id).await?;
    let (_, frame) = last_config(&api, solo_inst).await?.context("frame")?;
    ensure!(
        frame["managed"] == false
            && frame["gate_mode"] == "buyer_approves"
            && frame["gate"]["production_deploy_approved"] == false
            && frame["gate"]["waiver_ref"] == "",
        "{frame}"
    );
    let withdrawn: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM deploy_consents WHERE engagement_id = $1 AND withdrawn_at IS NULL",
    )
    .bind(solo)
    .fetch_one(&api.sys)
    .await?;
    ensure!(
        withdrawn == 0,
        "every standing consent withdrawn: {withdrawn} left"
    );
    expect_code(
        &api.post(
            &format!("/v1/client/engagements/{solo}/deploy-consents"),
            Req::as_(&buyer)
                .idem()
                .json(consent("production", "2026.11")),
        )
        .await?,
        StatusCode::CONFLICT,
        "invalid_state",
        "a consent outside no_gate",
    )?;

    // ── retention ─────────────────────────────────────────────────────────────────────────────────
    let ret = format!("/v1/client/engagements/{team}/retention");
    let read = api.get(&ret, Req::as_(&key)).await?;
    expect(&read, StatusCode::OK, "retention read by a key")?;
    ensure!(read.json["retention_days"] == 30, "{}", read.json);
    for days in [6, 181] {
        expect_code(
            &api.put(
                &ret,
                Req::as_(&buyer).json(json!({ "retention_days": days })),
            )
            .await?,
            StatusCode::UNPROCESSABLE_ENTITY,
            "validation",
            &format!("{days} days"),
        )?;
    }
    for (who, code, what) in [
        (&member, "forbidden", "a member"),
        (&key, "key_not_allowed", "a key"),
    ] {
        expect_code(
            &api.put(&ret, Req::as_(who).json(json!({ "retention_days": 90 })))
                .await?,
            StatusCode::FORBIDDEN,
            code,
            &format!("{what} never changes retention (control)"),
        )?;
    }
    exec(&api, AGE_SIGN_IN, buyer_id).await?;
    expect_code(
        &api.put(&ret, Req::as_(&buyer).json(json!({ "retention_days": 90 })))
            .await?,
        StatusCode::FORBIDDEN,
        "reauth_required",
        "retention after an old sign-in (control)",
    )?;
    exec(&api, FRESH_SIGN_IN, buyer_id).await?;
    let changed = api
        .put(&ret, Req::as_(&buyer).json(json!({ "retention_days": 90 })))
        .await?;
    expect(&changed, StatusCode::OK, "retention")?;
    ensure!(changed.json["retention_days"] == 90, "{}", changed.json);
    let (_, frame) = last_config(&api, team_inst).await?.context("frame")?;
    ensure!(frame["retention_days"] == 90, "{frame}");

    // ── settings ──────────────────────────────────────────────────────────────────────────────────
    let st = format!("/v1/client/engagements/{team}/settings");
    let set_s = api.get(&st, Req::as_(&viewer)).await?;
    expect(&set_s, StatusCode::OK, "settings read")?;
    ensure!(
        set_s.json["members_can_approve"] == false
            && set_s.json["notify_thresholds_pct"] == json!([80, 100]),
        "{}",
        set_s.json
    );
    for (who, code, what) in [
        (&member, "forbidden", "a member"),
        (&key, "key_not_allowed", "a key"),
    ] {
        expect_code(
            &api.patch(
                &st,
                Req::as_(who).json(json!({ "members_can_approve": true })),
            )
            .await?,
            StatusCode::FORBIDDEN,
            code,
            &format!("{what} never changes settings (control)"),
        )?;
    }
    expect_code(
        &api.patch(
            &st,
            Req::as_(&buyer).json(json!({ "notify_thresholds_pct": [0] })),
        )
        .await?,
        StatusCode::UNPROCESSABLE_ENTITY,
        "validation",
        "threshold 0",
    )?;
    exec(&api, AGE_SIGN_IN, buyer_id).await?;
    expect_code(
        &api.patch(
            &st,
            Req::as_(&buyer).json(json!({ "members_can_approve": true })),
        )
        .await?,
        StatusCode::FORBIDDEN,
        "reauth_required",
        "letting members approve after an old sign-in (control)",
    )?;
    let thresholds = api
        .patch(
            &st,
            Req::as_(&buyer).json(json!({ "notify_thresholds_pct": [100, 50, 50] })),
        )
        .await?;
    expect(&thresholds, StatusCode::OK, "thresholds need no step-up")?;
    exec(&api, FRESH_SIGN_IN, buyer_id).await?;
    let set_s = api
        .patch(
            &st,
            Req::as_(&buyer).json(json!({ "members_can_approve": true })),
        )
        .await?;
    expect(&set_s, StatusCode::OK, "settings")?;
    ensure!(
        set_s.json["members_can_approve"] == true
            && set_s.json["notify_thresholds_pct"] == json!([50, 100]),
        "{}",
        set_s.json
    );

    // ── ten proposals a day per engagement ────────────────────────────────────────────────────────
    let solo_trusted = format!("/v1/provider/agency-a/engagements/{solo}/trusted-actions");
    let kinds = ["pr.ready", "issue.close", "comment.pr", "issue.create"];
    let mut limited = None;
    for count in 0..12 {
        let answer = api
            .put(
                &solo_trusted,
                Req::as_(&owner_a).json(json!({ "action_kinds": [kinds[count % kinds.len()]] })),
            )
            .await?;
        if answer.status != StatusCode::ACCEPTED {
            limited = Some((count, answer));
            break;
        }
    }
    let (count, answer) = limited.context("the eleventh proposal of the day is refused")?;
    ensure!(count == 10, "refused after {count} proposals");
    expect_code(
        &answer,
        StatusCode::TOO_MANY_REQUESTS,
        "rate_limited",
        "the eleventh proposal",
    )?;

    // ── an ended engagement's gate and retention are fixed ────────────────────────────────────────
    sqlx::query(
        "UPDATE engagements SET state = 'ended', ended_at = '2026-11-20 00:00Z' WHERE id = $1",
    )
    .bind(solo)
    .execute(&api.sys)
    .await?;
    expect_code(
        &api.put(
            &format!("/v1/client/engagements/{solo}/retention"),
            Req::as_(&buyer).json(json!({ "retention_days": 60 })),
        )
        .await?,
        StatusCode::CONFLICT,
        "invalid_state",
        "retention after the end",
    )?;

    // ── coverage ──────────────────────────────────────────────────────────────────────────────────
    let mine = |o: &ever_ops_integration_tests::contract::Operation| {
        (o.method == "PUT" && o.template.ends_with("/gate"))
            || o.template.contains("/deploy-")
            || o.template.ends_with("/retention")
            || o.template.ends_with("/settings")
            || o.template.ends_with("/trusted-actions")
    };
    let uncovered = api.contract.uncovered_where(mine);
    ensure!(
        uncovered.is_empty(),
        "gate operations never exercised: {uncovered:?}"
    );
    api.world.db.drop_database().await?;
    Ok(())
}
