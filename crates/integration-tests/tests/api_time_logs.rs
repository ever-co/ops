// SPDX-License-Identifier: Apache-2.0
//! Human time logs (api-spec §5.2A, §5A.4), every answer checked against `/v1/openapi.json`.
//!
//! Covers: the provider logs time (its own with `provider.console.operate`, anyone's with
//! `provider.engagements.write`; one person never overlaps; never in the future), corrects it until it is
//! approved (a corrected disputed log is pending again); the customer reads the logs and the week's summary,
//! approves (owner; a member only where members may approve; a key with `approvals:decide`), disputes within
//! 14 days with a reason (`410 expired` after). Known-bad controls: a member and a viewer deciding, keys without
//! `billing:read` / `approvals:decide`, an operator logging or correcting someone else's time, a person not on the
//! engagement, a provider key writing, time before the engagement started or shorter than a minute, another org's
//! log, a second decision, an approved log corrected, a disputed log "corrected" without a shorter span; a backdated
//! log waits for the buyer (no auto-approval), and a correction clears an earlier approval.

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

/// `hh:mm` UTC, `days` days ago (the dispute window is 14 days, so logs are recent).
fn at(days: i64, hm: &str) -> String {
    let day = time::OffsetDateTime::now_utc().date() - time::Duration::days(days);
    format!("{day}T{hm}:00Z")
}

fn log(started: &str, ended: &str, extra: &Value) -> Value {
    let mut v = json!({ "started_at": started, "ended_at": ended, "description": "Pairing on the login fix" });
    if let (Some(o), Some(e)) = (v.as_object_mut(), extra.as_object()) {
        for (k, x) in e {
            o.insert(k.clone(), x.clone());
        }
    }
    v
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn time_logs_approval_dispute_and_summary() -> Result<()> {
    let api = Api::new().await?;
    let t = api.world.t.clone();
    let org_a = t.org_a;
    let team = id_of(&api, "SELECT id FROM engagements WHERE code = 'FX-A-02'").await?;
    let b_log = id_of(
        &api,
        "SELECT h.id FROM human_time_entries h JOIN engagements e ON e.id = h.engagement_id WHERE e.code = 'FX-B-01'",
    )
    .await?;

    let owner_a = api.sign_in(&t.provider_a_owner.1, "web").await?;
    api.second_factor(&owner_a, "/v1/provider/2fa").await?;
    // An operator whose person is the team's lead: logs its own time only.
    {
        let mut c = api.sys.acquire().await?;
        let u = ever_ops_domain_identities::ensure_user(&mut c, "lead-a@example.test", "Lead A")
            .await?;
        sqlx::query(
            "INSERT INTO provider_members (provider_id, user_id, role, person_id) \
             SELECT $1, $2, 'operator', id FROM people WHERE slug = 'fx-a-lead'",
        )
        .bind(t.provider_a)
        .bind(u)
        .execute(&mut *c)
        .await?;
    }
    let lead = api.sign_in("lead-a@example.test", "web").await?;
    api.second_factor(&lead, "/v1/provider/2fa").await?;
    // the fixture's engagements start in the future; this one started a month ago
    sqlx::query("UPDATE engagements SET started_at = now() - interval '30 days' WHERE id = $1")
        .bind(team)
        .execute(&api.sys)
        .await?;
    let logs = format!("/v1/provider/agency-a/engagements/{team}/time-logs");

    // ── the provider logs time ────────────────────────────────────────────────────────────────────
    let first = api
        .post(
            &logs,
            Req::as_(&lead).json(log(&at(1, "09:00"), &at(1, "10:30"), &json!({}))),
        )
        .await?;
    expect(&first, StatusCode::CREATED, "the lead logs its own time")?;
    ensure!(
        first.json["minutes"] == 90
            && first.json["status"] == "pending"
            && first.json["person"]["slug"] == "fx-a-lead"
            && first.json["person"]["name"] == "Lead A."
            && first.json["auto_approves_at"].is_string(),
        "{}",
        first.json
    );
    // the lead of a team_rate team: its time joins the team-hour union
    let kind: String =
        sqlx::query_scalar("SELECT kind FROM human_time_entries WHERE id = $1::uuid")
            .bind(first.json["id"].as_str().context("id")?)
            .fetch_one(&api.sys)
            .await?;
    ensure!(kind == "team_lead", "kind {kind}");
    expect_code(
        &api.post(
            &logs,
            Req::as_(&lead).json(log(&at(1, "10:00"), &at(1, "11:00"), &json!({}))),
        )
        .await?,
        StatusCode::UNPROCESSABLE_ENTITY,
        "validation",
        "overlapping time",
    )?;
    expect_code(
        &api.post(
            &logs,
            Req::as_(&lead).json(log(
                "2099-01-01T09:00:00Z",
                "2099-01-01T10:00:00Z",
                &json!({}),
            )),
        )
        .await?,
        StatusCode::UNPROCESSABLE_ENTITY,
        "validation",
        "time in the future",
    )?;
    expect_code(
        &api.post(
            &logs,
            Req::as_(&lead).json(log(
                &at(2, "09:00"),
                &at(2, "10:00"),
                &json!({ "person": "fx-a-op" }),
            )),
        )
        .await?,
        StatusCode::FORBIDDEN,
        "scope_missing",
        "an operator never logs someone else's time (control)",
    )?;
    let a_agent = id_of(&api, "SELECT id FROM engagements WHERE code = 'FX-A-01'").await?;
    expect_code(
        &api.post(
            &format!("/v1/provider/agency-a/engagements/{a_agent}/time-logs"),
            Req::as_(&owner_a).json(log(
                &at(2, "12:00"),
                &at(2, "13:00"),
                &json!({ "person": "fx-a-lead" }),
            )),
        )
        .await?,
        StatusCode::FORBIDDEN,
        "not_assigned",
        "a person not on the engagement (control)",
    )?;
    for (from, to, what) in [
        (
            at(40, "09:00"),
            at(40, "10:00"),
            "time before the engagement started",
        ),
        (
            at(3, "09:00"),
            at(3, "09:00").replace("T09:00:00Z", "T09:00:30Z"),
            "less than a minute",
        ),
    ] {
        expect_code(
            &api.post(&logs, Req::as_(&lead).json(log(&from, &to, &json!({}))))
                .await?,
            StatusCode::UNPROCESSABLE_ENTITY,
            "validation",
            &format!("{what} (control)"),
        )?;
    }
    let pkey = api
        .post(
            "/v1/provider/agency-a/api-keys",
            Req::as_(&owner_a)
                .idem()
                .json(json!({ "name": "ci", "scopes": ["provider.engagements.write"] })),
        )
        .await?;
    let pkey = pkey.json["key"]
        .as_str()
        .context("provider key")?
        .to_owned();
    expect_code(
        &api.post(
            &logs,
            Req::as_(&pkey).json(log(
                &at(3, "12:00"),
                &at(3, "13:00"),
                &json!({ "person": "fx-a-lead" }),
            )),
        )
        .await?,
        StatusCode::FORBIDDEN,
        "key_not_allowed",
        "a provider key logging time (control)",
    )?;
    // the assigned operator's log, which the lead may not correct
    let op_log = api
        .post(
            &logs,
            Req::as_(&owner_a).json(log(
                &at(3, "09:00"),
                &at(3, "10:00"),
                &json!({ "person": "fx-a-op" }),
            )),
        )
        .await?;
    expect(
        &op_log,
        StatusCode::CREATED,
        "the owner logs the operator's time",
    )?;
    expect_code(
        &api.patch(
            &format!(
                "/v1/provider/agency-a/time-logs/{}",
                op_log.json["id"].as_str().context("id")?
            ),
            Req::as_(&lead).json(json!({ "description": "Not mine" })),
        )
        .await?,
        StatusCode::FORBIDDEN,
        "scope_missing",
        "an operator correcting someone else's log (control)",
    )?;
    // written ten days after it ended: no auto-approval, the buyer decides
    let backdated = api
        .post(
            &logs,
            Req::as_(&owner_a).json(log(
                &at(10, "09:00"),
                &at(10, "10:00"),
                &json!({ "person": "fx-a-lead" }),
            )),
        )
        .await?;
    expect(&backdated, StatusCode::CREATED, "a backdated log")?;
    ensure!(
        backdated.json.get("auto_approves_at").is_none(),
        "a backdated log waits for the buyer: {}",
        backdated.json
    );
    let second = api
        .post(
            &logs,
            Req::as_(&owner_a).json(log(
                &at(2, "09:00"),
                &at(2, "11:00"),
                &json!({ "person": "fx-a-lead", "evidence": ["https://example.test/pr/12"] }),
            )),
        )
        .await?;
    expect(
        &second,
        StatusCode::CREATED,
        "the owner logs the lead's time",
    )?;
    let first_id = first.json["id"].as_str().context("id")?.to_owned();
    let second_id = second.json["id"].as_str().context("id")?.to_owned();

    // ── the customer reads and decides ────────────────────────────────────────────────────────────
    let buyer = api.sign_in(&t.org_a_owner.1, "web").await?;
    let member_of = |email: &'static str, role: &'static str| {
        let api = &api;
        async move {
            let mut c = api.sys.acquire().await?;
            let u = ever_ops_domain_identities::ensure_user(&mut c, email, "Fixture").await?;
            sqlx::query(
                "INSERT INTO memberships (org_id, user_id, role) VALUES ($1, $2, $3::role)",
            )
            .bind(org_a)
            .bind(u)
            .bind(role)
            .execute(&mut *c)
            .await?;
            drop(c);
            api.sign_in(email, "web").await
        }
    };
    let member = member_of("member-a@example.test", "member").await?;
    let viewer = member_of("viewer-a@example.test", "viewer").await?;
    let key_with = |scopes: Value| {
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
    let reader = key_with(json!(["billing:read"])).await?;
    let decider = key_with(json!(["approvals:decide"])).await?;
    let read_path = format!("/v1/client/engagements/{team}/time-logs");
    let listed = api.get(&read_path, Req::as_(&reader)).await?;
    expect(&listed, StatusCode::OK, "time logs")?;
    ensure!(
        listed.json["items"].as_array().is_some_and(|i| i
            .iter()
            .any(|l| l["id"] == first_id.as_str() && l["person"]["name"] == "Lead A.")),
        "{}",
        listed.json
    );
    expect_code(
        &api.get(&read_path, Req::as_(&decider)).await?,
        StatusCode::FORBIDDEN,
        "scope_missing",
        "a key without billing:read (control)",
    )?;
    let approve = |id: &str| format!("/v1/client/time-logs/{id}/approve");
    for (who, code, what) in [
        (
            &member,
            "forbidden",
            "a member while members may not approve",
        ),
        (&viewer, "forbidden", "a viewer"),
        (&reader, "scope_missing", "a key without approvals:decide"),
    ] {
        expect_code(
            &api.post(&approve(&first_id), Req::as_(who).idem()).await?,
            StatusCode::FORBIDDEN,
            code,
            &format!("{what} (control)"),
        )?;
    }
    expect_code(
        &api.post(&approve(&b_log.to_string()), Req::as_(&buyer).idem())
            .await?,
        StatusCode::NOT_FOUND,
        "not_found",
        "another org's log",
    )?;
    let req = Req::as_(&decider).idem();
    let approved = api.post(&approve(&first_id), req.clone()).await?;
    expect(
        &approved,
        StatusCode::OK,
        "a key with approvals:decide approves",
    )?;
    ensure!(approved.json["status"] == "approved", "{}", approved.json);
    let replay = api.post(&approve(&first_id), req).await?;
    ensure!(
        replay.headers.get("idempotent-replayed").is_some(),
        "replay"
    );
    expect_code(
        &api.post(&approve(&first_id), Req::as_(&buyer).idem())
            .await?,
        StatusCode::CONFLICT,
        "already_decided",
        "a second decision",
    )?;
    expect_code(
        &api.patch(
            &format!("/v1/provider/agency-a/time-logs/{first_id}"),
            Req::as_(&lead).json(json!({ "description": "Rewritten" })),
        )
        .await?,
        StatusCode::CONFLICT,
        "already_decided",
        "an approved log is never corrected",
    )?;

    // ── dispute and correction ────────────────────────────────────────────────────────────────────
    let dispute = format!("/v1/client/time-logs/{second_id}/dispute");
    for (body, what) in [
        (
            json!({ "reason": "too short", "minutes_disputed": 30 }),
            "a short reason",
        ),
        (
            json!({ "reason": "We were offline that morning entirely.", "minutes_disputed": 500 }),
            "more minutes than logged",
        ),
    ] {
        expect_code(
            &api.post(&dispute, Req::as_(&buyer).idem().json(body))
                .await?,
            StatusCode::UNPROCESSABLE_ENTITY,
            "validation",
            what,
        )?;
    }
    let disputed = api
        .post(
            &dispute,
            Req::as_(&buyer).idem().json(
                json!({ "reason": "We were offline that morning entirely.", "minutes_disputed": 60 }),
            ),
        )
        .await?;
    expect(&disputed, StatusCode::OK, "dispute")?;
    ensure!(
        disputed.json["status"] == "disputed" && disputed.json["dispute"]["minutes"] == 60,
        "{}",
        disputed.json
    );
    let correct = format!("/v1/provider/agency-a/time-logs/{second_id}");
    for (body, code, what) in [
        (json!({}), "unchanged", "an empty correction"),
        (
            json!({ "description": "Same time, other words" }),
            "correction_required",
            "a disputed log corrected without changing its span",
        ),
        (
            json!({ "ended_at": at(2, "11:30") }),
            "correction_required",
            "a disputed log corrected with more minutes",
        ),
    ] {
        let a = api.patch(&correct, Req::as_(&owner_a).json(body)).await?;
        ensure!(
            a.status == StatusCode::UNPROCESSABLE_ENTITY && a.json["errors"][0]["code"] == code,
            "{what} (control): {} {}",
            a.status,
            a.json
        );
    }
    let corrected = api
        .patch(
            &correct,
            Req::as_(&owner_a).json(json!({ "ended_at": at(2, "10:00") })),
        )
        .await?;
    expect(&corrected, StatusCode::OK, "the provider corrects it")?;
    ensure!(
        corrected.json["status"] == "pending"
            && corrected.json["minutes"] == 60
            && corrected.json.get("dispute").is_none(),
        "{}",
        corrected.json
    );
    // an approved log disputed and corrected is pending again, its approval cleared
    let redispute = api
        .post(
            &format!("/v1/client/time-logs/{first_id}/dispute"),
            Req::as_(&buyer).idem().json(
                json!({ "reason": "The pairing session ended at ten.", "minutes_disputed": 30 }),
            ),
        )
        .await?;
    expect(&redispute, StatusCode::OK, "an approved log disputed")?;
    let recorrected = api
        .patch(
            &format!("/v1/provider/agency-a/time-logs/{first_id}"),
            Req::as_(&lead).json(json!({ "ended_at": at(1, "10:00") })),
        )
        .await?;
    expect(
        &recorrected,
        StatusCode::OK,
        "the lead corrects its own log",
    )?;
    ensure!(
        recorrected.json["status"] == "pending"
            && recorrected.json["minutes"] == 60
            && recorrected.json.get("approved_at").is_none()
            && recorrected.json["auto_approves_at"].is_string(),
        "{}",
        recorrected.json
    );
    // An old log: the dispute window has passed.
    let old: Uuid = sqlx::query_scalar(
        "INSERT INTO human_time_entries (engagement_id, person_id, kind, started_at, ended_at, description, source, billing, \
           created_at) \
         SELECT $1, id, 'team_member', now() - interval '20 days 2 hours', now() - interval '20 days', 'Old work', 'manual', 'pool', \
           now() - interval '20 days' \
         FROM people WHERE slug = 'fx-a-lead' RETURNING id",
    )
    .bind(team)
    .fetch_one(&api.sys)
    .await?;
    expect_code(
        &api.post(
            &format!("/v1/client/time-logs/{old}/dispute"),
            Req::as_(&buyer).idem().json(
                json!({ "reason": "We were offline that morning entirely.", "minutes_disputed": 6 }),
            ),
        )
        .await?,
        StatusCode::GONE,
        "expired",
        "after the dispute window",
    )?;

    // ── the week's summary and the provider's view ────────────────────────────────────────────────
    let summary = api
        .get(
            &format!("/v1/client/engagements/{team}/human-summary"),
            Req::as_(&buyer),
        )
        .await?;
    expect(&summary, StatusCode::OK, "summary")?;
    ensure!(
        summary.json["pending"].as_i64().is_some_and(|n| n >= 1),
        "{}",
        summary.json
    );
    let plist = api.get(&logs, Req::as_(&owner_a)).await?;
    expect(&plist, StatusCode::OK, "provider list")?;
    let audit: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM audit_events WHERE target_kind = 'time_log' AND org_id = $1",
    )
    .bind(org_a)
    .fetch_one(&api.sys)
    .await?;
    ensure!(
        audit >= 4,
        "every change is audited for both parties: {audit}"
    );

    // ── coverage ──────────────────────────────────────────────────────────────────────────────────
    let mine = |o: &ever_ops_integration_tests::contract::Operation| {
        o.template.contains("/time-logs") || o.template.ends_with("/human-summary")
    };
    let uncovered = api.contract.uncovered_where(mine);
    ensure!(
        uncovered.is_empty(),
        "time-log operations never exercised: {uncovered:?}"
    );
    api.world.db.drop_database().await?;
    Ok(())
}
