// SPDX-License-Identifier: Apache-2.0
//! An engagement's lifecycle (api-spec §6.3 suspend / resume / end, §5A.4 end-request, §5.2 instance
//! pause / resume / rename), every answer checked against `/v1/openapi.json`.
//!
//! Covers: staff suspend an engagement — every live instance `suspended` with a `pause` command (the
//! per-customer kill switch) — and resume it (back to the state it left); the customer cannot resume a
//! staff-held instance (`409 paused_by_staff`); staff end an engagement with a fresh factor (instances
//! `archiving`, `retention_until` set, the job `engagement.offboard` queued once); the provider asks to end;
//! the customer pauses, resumes and renames an instance (`409 name_taken`). Known-bad controls: staff without
//! the scope, a stale staff factor, a viewer, a key without `instances:control`, a key renaming, an operator
//! asking to end, the same command twice.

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

async fn instance_state(api: &Api, id: Uuid) -> Result<String> {
    Ok(
        sqlx::query_scalar("SELECT state::text FROM agent_instances WHERE id = $1")
            .bind(id)
            .fetch_one(&api.sys)
            .await?,
    )
}

async fn last_command(api: &Api, instance: Uuid) -> Result<Option<Value>> {
    Ok(sqlx::query_scalar(
        "SELECT data -> 'frame' FROM ops_outbox WHERE topic = $1 AND event_type = 'instance.command' \
         ORDER BY seq DESC LIMIT 1",
    )
    .bind(format!("instance:{instance}:link"))
    .fetch_optional(&api.sys)
    .await?)
}

async fn org_member(api: &Api, org: Uuid, email: &str, role: &str) -> Result<String> {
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
async fn suspend_resume_end_end_request_and_instance_controls() -> Result<()> {
    let api = Api::new().await?;
    let t = api.world.t.clone();
    let org_a = t.org_a;
    let solo = id_of(&api, "SELECT id FROM engagements WHERE code = 'FX-A-01'").await?;
    let team = id_of(&api, "SELECT id FROM engagements WHERE code = 'FX-A-02'").await?;
    let auto_inst = id_of(
        &api,
        "SELECT i.id FROM agent_instances i JOIN engagements e ON e.id = i.engagement_id WHERE e.code = 'FX-A-01'",
    )
    .await?;
    let team_inst = id_of(
        &api,
        "SELECT i.id FROM agent_instances i JOIN engagements e ON e.id = i.engagement_id WHERE e.code = 'FX-A-02'",
    )
    .await?;

    api.make_staff(
        "ops@ever.example.test",
        &["platform.engagements.suspend", "platform.engagements.write"],
    )
    .await?;
    let staff = api.sign_in("ops@ever.example.test", "admin").await?;
    api.second_factor(&staff, "/v1/staff/2fa").await?;
    api.make_staff("viewer@ever.example.test", &["platform.engagements.write"])
        .await?;
    let staff_ro = api.sign_in("viewer@ever.example.test", "admin").await?;
    api.second_factor(&staff_ro, "/v1/staff/2fa").await?;

    // ── staff suspend / resume ────────────────────────────────────────────────────────────────────
    let suspend = format!("/v1/staff/engagements/{solo}/suspend");
    expect_code(
        &api.post(
            &suspend,
            Req::as_(&staff_ro)
                .idem()
                .json(json!({ "reason": "abuse report" })),
        )
        .await?,
        StatusCode::FORBIDDEN,
        "scope_missing",
        "staff without platform.engagements.suspend (control)",
    )?;
    expect_code(
        &api.post(
            &suspend,
            Req::as_(&staff).idem().json(json!({ "reason": " " })),
        )
        .await?,
        StatusCode::UNPROCESSABLE_ENTITY,
        "validation",
        "a blank reason",
    )?;
    let req = Req::as_(&staff)
        .idem()
        .json(json!({ "reason": "abuse report" }));
    let held = api.post(&suspend, req.clone()).await?;
    expect(&held, StatusCode::OK, "suspend")?;
    ensure!(
        held.json["state"] == "paused" && held.json["instances"][0]["state"] == "suspended",
        "{}",
        held.json
    );
    let replay = api.post(&suspend, req).await?;
    ensure!(
        replay.headers.get("idempotent-replayed").is_some() && replay.json == held.json,
        "replay"
    );
    ensure!(
        instance_state(&api, auto_inst).await? == "suspended"
            && last_command(&api, auto_inst).await?.context("command")?["command"] == "pause",
        "the instance is held and told to pause"
    );
    expect_code(
        &api.post(
            &suspend,
            Req::as_(&staff).idem().json(json!({ "reason": "again" })),
        )
        .await?,
        StatusCode::CONFLICT,
        "invalid_state",
        "suspending twice",
    )?;
    let buyer = api.sign_in(&t.org_a_owner.1, "web").await?;
    let resume_path = format!("/v1/client/instances/{auto_inst}/resume");
    expect_code(
        &api.post(&resume_path, Req::as_(&buyer).idem().json(json!({})))
            .await?,
        StatusCode::CONFLICT,
        "paused_by_staff",
        "the customer cannot resume a staff-held instance",
    )?;
    let back = api
        .post(
            &format!("/v1/staff/engagements/{solo}/resume"),
            Req::as_(&staff).idem().json(json!({ "reason": "cleared" })),
        )
        .await?;
    expect(&back, StatusCode::OK, "resume")?;
    ensure!(
        back.json["state"] == "active" && instance_state(&api, auto_inst).await? == "ready",
        "{}",
        back.json
    );

    // ── the customer pauses, resumes and renames an instance ──────────────────────────────────────
    let viewer = org_member(&api, org_a, "viewer-a@example.test", "viewer").await?;
    let member = org_member(&api, org_a, "member-a@example.test", "member").await?;
    let keys = |scopes: Value| {
        let api = &api;
        let buyer = buyer.clone();
        async move {
            let a = api
                .post(
                    &format!("/v1/client/orgs/{org_a}/api-keys"),
                    Req::as_(&buyer)
                        .idem()
                        .json(json!({ "name": "ci", "scopes": scopes })),
                )
                .await?;
            a.json["key"].as_str().map(ToOwned::to_owned).context("key")
        }
    };
    let read_key = keys(json!(["instances:read"])).await?;
    let control_key = keys(json!(["instances:control"])).await?;
    let pause_path = format!("/v1/client/instances/{auto_inst}/pause");
    expect_code(
        &api.post(&pause_path, Req::as_(&viewer).idem().json(json!({})))
            .await?,
        StatusCode::FORBIDDEN,
        "forbidden",
        "a viewer (control)",
    )?;
    expect_code(
        &api.post(&pause_path, Req::as_(&read_key).idem().json(json!({})))
            .await?,
        StatusCode::FORBIDDEN,
        "scope_missing",
        "a key without instances:control (control)",
    )?;
    let paused = api
        .post(
            &pause_path,
            Req::as_(&member)
                .idem()
                .json(json!({ "reason": "weekend" })),
        )
        .await?;
    expect(&paused, StatusCode::ACCEPTED, "a member pauses")?;
    ensure!(paused.json["state"] == "paused", "{}", paused.json);
    expect_code(
        &api.post(&pause_path, Req::as_(&buyer).idem().json(json!({})))
            .await?,
        StatusCode::CONFLICT,
        "invalid_state",
        "pausing a paused instance",
    )?;
    let resumed = api
        .post(&resume_path, Req::as_(&control_key).idem().json(json!({})))
        .await?;
    expect(&resumed, StatusCode::ACCEPTED, "a key resumes")?;
    ensure!(
        resumed.json["state"] == "ready"
            && last_command(&api, auto_inst).await?.context("command")?["command"] == "resume",
        "{}",
        resumed.json
    );
    expect_code(
        &api.post(&resume_path, Req::as_(&buyer).idem().json(json!({})))
            .await?,
        StatusCode::CONFLICT,
        "invalid_state",
        "resuming a running instance",
    )?;
    let rename = format!("/v1/client/instances/{auto_inst}");
    let named = api
        .patch(
            &rename,
            Req::as_(&buyer).json(json!({ "display_name": "Bolt prod" })),
        )
        .await?;
    expect(&named, StatusCode::OK, "rename")?;
    expect_code(
        &api.patch(
            &format!("/v1/client/instances/{team_inst}"),
            Req::as_(&buyer).json(json!({ "display_name": "bolt PROD" })),
        )
        .await?,
        StatusCode::CONFLICT,
        "name_taken",
        "a name taken in the org",
    )?;
    expect_code(
        &api.patch(
            &rename,
            Req::as_(&control_key).json(json!({ "display_name": "x" })),
        )
        .await?,
        StatusCode::FORBIDDEN,
        "key_not_allowed",
        "a key never renames (control)",
    )?;
    let cleared = api
        .patch(
            &rename,
            Req::as_(&buyer).json(json!({ "display_name": null })),
        )
        .await?;
    ensure!(
        cleared.status == StatusCode::OK && cleared.json.get("display_name").is_none(),
        "{}",
        cleared.json
    );
    expect_code(
        &api.patch(&rename, Req::as_(&buyer).json(json!({}))).await?,
        StatusCode::UNPROCESSABLE_ENTITY,
        "validation",
        "an empty body never clears the name",
    )?;

    // ── the kill switch leaves a paused instance and one not running yet alone ────────────────────
    api.make_staff("kill@ever.example.test", &["platform.kill_switch"])
        .await?;
    let killer = api.sign_in("kill@ever.example.test", "admin").await?;
    api.second_factor(&killer, "/v1/staff/2fa").await?;
    let requested: Uuid = sqlx::query_scalar(
        "INSERT INTO agent_instances (engagement_id, agent_profile_id, release_id, ordinal, runtime, state) \
         SELECT engagement_id, agent_profile_id, release_id, 2, runtime, 'requested' FROM agent_instances \
         WHERE id = $1 RETURNING id",
    )
    .bind(auto_inst)
    .fetch_one(&api.sys)
    .await?;
    expect(
        &api.post(&pause_path, Req::as_(&buyer).idem().json(json!({})))
            .await?,
        StatusCode::ACCEPTED,
        "the customer pauses before the kill switch",
    )?;
    let held = api
        .post(
            &suspend,
            Req::as_(&killer)
                .idem()
                .json(json!({ "reason": "incident" })),
        )
        .await?;
    expect(&held, StatusCode::OK, "platform.kill_switch suspends")?;
    ensure!(
        held.json["instances"] == json!([])
            && instance_state(&api, auto_inst).await? == "paused"
            && instance_state(&api, requested).await? == "requested",
        "a paused and a requested instance are left alone: {}",
        held.json
    );
    expect_code(
        &api.post(&resume_path, Req::as_(&buyer).idem().json(json!({})))
            .await?,
        StatusCode::CONFLICT,
        "paused_by_staff",
        "the customer's own pause while staff hold the engagement",
    )?;
    let resume_engagement = format!("/v1/staff/engagements/{solo}/resume");
    expect_code(
        &api.post(
            &resume_engagement,
            Req::as_(&staff_ro).idem().json(json!({ "reason": "ok" })),
        )
        .await?,
        StatusCode::FORBIDDEN,
        "scope_missing",
        "staff without the scope never resume (control)",
    )?;
    expect(
        &api.post(
            &resume_engagement,
            Req::as_(&killer)
                .idem()
                .json(json!({ "reason": "resolved" })),
        )
        .await?,
        StatusCode::OK,
        "resume",
    )?;
    ensure!(
        instance_state(&api, auto_inst).await? == "paused",
        "the customer's pause survives the staff resume"
    );
    expect_code(
        &api.post(
            &resume_engagement,
            Req::as_(&staff).idem().json(json!({ "reason": "again" })),
        )
        .await?,
        StatusCode::CONFLICT,
        "invalid_state",
        "resuming an engagement staff did not suspend",
    )?;
    // The meter and the worker hold an instance for its balance, a cap or a dispute.
    for (reason, code) in [
        ("balance_exhausted", "no_hours"),
        ("cap_weekly", "cap_reached"),
        ("payment_overdue", "payment_overdue"),
    ] {
        sqlx::query("UPDATE agent_instances SET state_reason = $2::meter_reason WHERE id = $1")
            .bind(auto_inst)
            .bind(reason)
            .execute(&api.sys)
            .await?;
        expect_code(
            &api.post(&resume_path, Req::as_(&buyer).idem().json(json!({})))
                .await?,
            StatusCode::CONFLICT,
            code,
            &format!("held for {reason}"),
        )?;
    }
    sqlx::query("UPDATE agent_instances SET state_reason = 'client_pause' WHERE id = $1")
        .bind(auto_inst)
        .execute(&api.sys)
        .await?;
    sqlx::query("UPDATE providers SET status = 'suspended' WHERE id = $1")
        .bind(t.provider_a)
        .execute(&api.sys)
        .await?;
    expect_code(
        &api.post(&resume_path, Req::as_(&buyer).idem().json(json!({})))
            .await?,
        StatusCode::CONFLICT,
        "paused_by_staff",
        "a suspended provider (control)",
    )?;
    sqlx::query("UPDATE providers SET status = 'active' WHERE id = $1")
        .bind(t.provider_a)
        .execute(&api.sys)
        .await?;
    expect(
        &api.post(&resume_path, Req::as_(&buyer).idem().json(json!({})))
            .await?,
        StatusCode::ACCEPTED,
        "the customer resumes its own pause",
    )?;
    let instance_events: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM ops_outbox WHERE topic = $1 AND event_type = 'instance.state' AND data ->> 'by' = 'staff'",
    )
    .bind(format!("org:{org_a}:instances"))
    .fetch_one(&api.sys)
    .await?;
    ensure!(
        instance_events >= 2,
        "the customer's live view hears staff changes: {instance_events}"
    );

    // ── the provider asks to end ──────────────────────────────────────────────────────────────────
    let owner_a = api.sign_in(&t.provider_a_owner.1, "web").await?;
    api.second_factor(&owner_a, "/v1/provider/2fa").await?;
    let end_request = format!("/v1/provider/agency-a/engagements/{team}/end-request");
    {
        let mut c = api.sys.acquire().await?;
        let op = ever_ops_domain_identities::ensure_user(&mut c, "op-a@example.test", "Op").await?;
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
        &api.post(
            &end_request,
            Req::as_(&operator).json(json!({ "message": "please end" })),
        )
        .await?,
        StatusCode::FORBIDDEN,
        "scope_missing",
        "an operator never asks to end (control)",
    )?;
    let asked = api
        .post(
            &end_request,
            Req::as_(&owner_a).json(json!({ "message": "The client moved on." })),
        )
        .await?;
    expect(&asked, StatusCode::ACCEPTED, "end request")?;
    let pk = api
        .post(
            "/v1/provider/agency-a/api-keys",
            Req::as_(&owner_a)
                .idem()
                .json(json!({ "name": "desk", "scopes": ["provider.engagements.write"] })),
        )
        .await?;
    let pkey = pk.json["key"].as_str().context("pkey")?.to_owned();
    expect(
        &api.post(
            &end_request,
            Req::as_(&pkey).json(json!({ "message": "From the agency's desk." })),
        )
        .await?,
        StatusCode::ACCEPTED,
        "a provider key asks to end (allowed)",
    )?;
    let plan: Value = sqlx::query_scalar("SELECT plan FROM engagements WHERE id = $1")
        .bind(team)
        .fetch_one(&api.sys)
        .await?;
    ensure!(
        plan["end_request"]["message"] == "From the agency's desk.",
        "{plan}"
    );

    // ── staff end, with a fresh factor ────────────────────────────────────────────────────────────
    let end = format!("/v1/staff/engagements/{team}/end");
    let staff_user: Uuid =
        sqlx::query_scalar("SELECT id FROM users WHERE email = 'ops@ever.example.test'")
            .fetch_one(&api.sys)
            .await?;
    sqlx::query(
        "UPDATE auth_sessions SET factor_presented_at = now() - interval '10 minutes' WHERE user_id = $1",
    )
    .bind(staff_user)
    .execute(&api.sys)
    .await?;
    expect_code(
        &api.post(
            &end,
            Req::as_(&staff)
                .idem()
                .json(json!({ "reason": "client request" })),
        )
        .await?,
        StatusCode::FORBIDDEN,
        "factor_stale",
        "ending with a stale factor (control)",
    )?;
    sqlx::query("UPDATE auth_sessions SET factor_presented_at = now() WHERE user_id = $1")
        .bind(staff_user)
        .execute(&api.sys)
        .await?;
    expect_code(
        &api.post(
            &end,
            Req::as_(&killer)
                .idem()
                .json(json!({ "reason": "client request" })),
        )
        .await?,
        StatusCode::FORBIDDEN,
        "scope_missing",
        "the kill switch never ends an engagement (control)",
    )?;
    let end_req = Req::as_(&staff)
        .idem()
        .json(json!({ "reason": "client request" }));
    let ended = api.post(&end, end_req.clone()).await?;
    expect(&ended, StatusCode::OK, "end")?;
    let replayed = api.post(&end, end_req).await?;
    ensure!(
        replayed.headers.get("idempotent-replayed").is_some() && replayed.json == ended.json,
        "an end replays"
    );
    expect_code(
        &api.post(
            &end_request,
            Req::as_(&owner_a).json(json!({ "message": "too late" })),
        )
        .await?,
        StatusCode::CONFLICT,
        "invalid_state",
        "asking to end an ended engagement",
    )?;
    ensure!(
        ended.json["state"] == "ended"
            && instance_state(&api, team_inst).await? == "archiving"
            && last_command(&api, team_inst).await?.context("command")?["command"] == "drain",
        "{}",
        ended.json
    );
    let (until, jobs): (Option<time::OffsetDateTime>, i64) = sqlx::query_as(
        "SELECT retention_until, (SELECT count(*) FROM ops_job WHERE kind = 'engagement.offboard' \
           AND payload ->> 'engagement_id' = $1::text) FROM engagements WHERE id = $1",
    )
    .bind(team)
    .fetch_one(&api.sys)
    .await?;
    ensure!(
        until.is_some() && jobs == 1,
        "retention clock {until:?}, offboard jobs {jobs}"
    );
    expect_code(
        &api.post(
            &end,
            Req::as_(&staff).idem().json(json!({ "reason": "again" })),
        )
        .await?,
        StatusCode::CONFLICT,
        "invalid_state",
        "ending twice",
    )?;
    let audit: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM audit_events WHERE action IN ('engagement.suspended','engagement.resumed', \
           'engagement.ended','engagement.end_requested','instance.pause_requested','instance.resume_requested', \
           'instance.renamed')",
    )
    .fetch_one(&api.sys)
    .await?;
    ensure!(audit >= 8, "every command is audited: {audit}");

    // ── coverage ──────────────────────────────────────────────────────────────────────────────────
    let mine = |o: &ever_ops_integration_tests::contract::Operation| {
        o.template.ends_with("/suspend")
            || o.template.ends_with("/resume")
            || o.template.ends_with("/end")
            || o.template.ends_with("/end-request")
            || o.template.ends_with("/pause")
            || (o.method == "PATCH" && o.template == "/v1/client/instances/{id}")
    };
    let uncovered = api.contract.uncovered_where(mine);
    ensure!(
        uncovered.is_empty(),
        "lifecycle operations never exercised: {uncovered:?}"
    );
    api.world.db.drop_database().await?;
    Ok(())
}
