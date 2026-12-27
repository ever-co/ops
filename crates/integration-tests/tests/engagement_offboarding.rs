// SPDX-License-Identifier: Apache-2.0
//! The offboarding of an ended engagement (runbooks/engagement-lifecycle.md §5; `docs/specs/offboarding-spec.md`):
//! the worker job `engagement.offboard` writes the record and moves every step the system can vouch for; the
//! provider's operator marks the steps only a person can do; staff confirm the retention wipe; the client and
//! the operator read every step.
//!
//! - before the end: `not_started`, no steps;
//! - staff end a team engagement → the job writes the eight steps: the final hours and the revoked access are
//!   done at once (the engagement's route into the client's tool is switched off), the machine, the operator's
//!   steps and the wipe wait; the provider's queue says what waits for a person;
//! - **idempotent:** a second pass writes no step and no event twice;
//! - the operator marks `notice`, `handover` and `export` (skipped); a system step, an unknown step, a wrong
//!   state and a contradicting second mark are refused; the same mark again answers the same record;
//! - the wipe cannot be confirmed while the machine stands, while the retention runs or under a legal hold;
//!   once Ever One reported the machine destroyed after a verified export and the retention is over, staff
//!   confirm it — then the record closes: the engagement is archived and **one** confirmation e-mail per owner
//!   is queued as its own job (`engagement.offboard_mail`), which the worker sends once;
//! - an engagement without a machine — or whose only instance never got one — skips the machine and the wipe
//!   and closes as soon as the operator is done;
//! - controls: a customer cannot mark a step; the record of another tenant is `404` (the isolation suite).

use std::sync::Arc;

use anyhow::{Context, Result, ensure};
use axum::http::StatusCode;
use ever_ops_integration_tests::api::{Answer, Api, Outbox, Req};
use serde_json::{Value, json};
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

/// `step → state` of a record.
fn states(record: &Value) -> Vec<(String, String)> {
    record["steps"]
        .as_array()
        .map(|a| {
            a.iter()
                .map(|s| {
                    (
                        s["step"].as_str().unwrap_or_default().to_owned(),
                        s["state"].as_str().unwrap_or_default().to_owned(),
                    )
                })
                .collect()
        })
        .unwrap_or_default()
}

fn state_of(record: &Value, step: &str) -> String {
    states(record)
        .into_iter()
        .find(|(s, _)| s == step)
        .map(|(_, state)| state)
        .unwrap_or_default()
}

/// The closing mails of engagement `code` in an outbox.
fn closing_in(outbox: &Outbox, code: &str) -> Vec<ever_ops_notifier_api::Mail> {
    outbox.0.lock().map_or_else(
        |_| Vec::new(),
        |mails| {
            mails
                .iter()
                .filter(|m| m.subject.contains("engagement is closed") && m.text.contains(code))
                .cloned()
                .collect()
        },
    )
}

/// The closing mails of engagement `code`: the worker's job sends them; the API, which closes the record on
/// the last mark, must send none itself.
fn closing_mails(
    api: &Api,
    worker: &Outbox,
    code: &str,
) -> Result<Vec<ever_ops_notifier_api::Mail>> {
    ensure!(
        closing_in(api.outbox.as_ref(), code).is_empty(),
        "the API sends no closing mail itself: it queues the job"
    );
    Ok(closing_in(worker, code))
}

/// A deployment that sends no mail.
struct NoMail;

#[async_trait::async_trait]
impl ever_ops_notifier_api::MailSender for NoMail {
    fn provider(&self) -> &'static str {
        "none"
    }

    fn delivers(&self) -> bool {
        false
    }

    async fn send(
        &self,
        _mail: &ever_ops_notifier_api::Mail,
    ) -> Result<(), ever_ops_notifier_api::NotifyError> {
        Ok(())
    }
}

async fn count(api: &Api, sql: &str, id: Uuid) -> Result<i64> {
    Ok(sqlx::query_scalar(sqlx::AssertSqlSafe(sql.to_owned()))
        .bind(id)
        .fetch_one(&api.sys)
        .await?)
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn an_ended_engagement_is_offboarded_step_by_step() -> Result<()> {
    let api = Api::new().await?;
    let t = api.world.t.clone();
    let team: Uuid = sqlx::query_scalar("SELECT id FROM engagements WHERE code = 'FX-A-02'")
        .fetch_one(&api.sys)
        .await?;
    api.make_staff(
        "ops@ever.example.test",
        &["platform.engagements.suspend", "platform.engagements.write"],
    )
    .await?;
    let staff = api.sign_in("ops@ever.example.test", "admin").await?;
    api.second_factor(&staff, "/v1/staff/2fa").await?;
    let buyer = api.sign_in(&t.org_a_owner.1, "web").await?;
    let operator = api.sign_in(&t.provider_a_owner.1, "web").await?;
    api.second_factor(&operator, "/v1/provider/2fa").await?;
    let client_read = format!("/v1/client/engagements/{team}/offboarding");
    let provider_read = format!("/v1/provider/agency-a/engagements/{team}/offboarding");
    let mark = |step: &str| format!("/v1/provider/agency-a/engagements/{team}/offboarding/{step}");
    let confirm = format!("/v1/staff/engagements/{team}/offboarding/retention_wipe");

    // ── before the end ───────────────────────────────────────────────────────────────────────────
    let before = api.get(&client_read, Req::as_(&buyer)).await?;
    expect(&before, StatusCode::OK, "the record before the end")?;
    ensure!(
        before.json["state"] == "not_started" && states(&before.json).is_empty(),
        "{}",
        before.json
    );
    expect_code(
        &api.post(
            &mark("notice"),
            Req::as_(&operator).json(json!({ "state": "done" })),
        )
        .await?,
        StatusCode::NOT_FOUND,
        "not_found",
        "no step to mark before the end",
    )?;

    // the team's agent runs on a machine (an instance without one has nothing to archive: see the last part)
    let machine: Uuid = sqlx::query_scalar(
        "INSERT INTO machines (platform_machine_id, backend, backend_ref, region, server_type, image, state) \
         VALUES ('m_fx_offboard', 'hetzner', 'm_fx_offboard', 'fsn1', 'cpx31', 'base', 'running') RETURNING id",
    )
    .fetch_one(&api.sys)
    .await?;
    sqlx::query("UPDATE agent_instances SET machine_id = $2 WHERE engagement_id = $1")
        .bind(team)
        .bind(machine)
        .execute(&api.sys)
        .await?;

    // ── staff end the engagement; the worker writes the record ───────────────────────────────────
    let ended = api
        .post(
            &format!("/v1/staff/engagements/{team}/end"),
            Req::as_(&staff)
                .idem()
                .json(json!({ "reason": "the project is finished" })),
        )
        .await?;
    ensure!(
        ended.status.is_success(),
        "end: {} {}",
        ended.status,
        ended.json
    );
    let mail = Arc::new(Outbox::default());
    let jobs = ever_ops_worker::Jobs {
        mail: mail.clone(),
        ..Default::default()
    };
    ever_ops_worker::jobs::run_due(&api.sys, &jobs, 50).await?;
    let record = api.get(&client_read, Req::as_(&buyer)).await?;
    expect(&record, StatusCode::OK, "the client reads the record")?;
    ensure!(
        states(&record.json)
            == [
                ("notice", "pending"),
                ("handover", "pending"),
                ("final_hours", "done"),
                ("export", "pending"),
                ("access_revoked", "done"),
                ("machine_archived", "pending"),
                ("retention_wipe", "pending"),
                ("closed", "pending"),
            ]
            .map(|(s, st)| (s.to_owned(), st.to_owned()))
            && record.json["state"] == "in_progress"
            && record.json["retention_until"].is_string(),
        "{}",
        record.json
    );
    ensure!(
        record.json["steps"][4]["detail"]
            .as_str()
            .is_some_and(|d| d.starts_with("1 route(s)")),
        "the access step says what was switched off: {}",
        record.json["steps"][4]
    );
    ensure!(
        count(
            &api,
            "SELECT count(*) FROM routes WHERE engagement_id = $1 AND active",
            team
        )
        .await?
            == 0,
        "the engagement's route into the client's tool is off"
    );
    let theirs = api.get(&provider_read, Req::as_(&operator)).await?;
    expect(&theirs, StatusCode::OK, "the operator reads the record")?;
    ensure!(
        theirs.json["steps"] == record.json["steps"],
        "both sides read the same steps"
    );
    let queue = api
        .get("/v1/provider/agency-a/console/queue", Req::as_(&operator))
        .await?;
    ensure!(
        queue.json["items"]
            .as_array()
            .is_some_and(|a| a.iter().any(|i| i["kind"] == "engagement-offboarding"
                && i["detail"]
                    .as_str()
                    .is_some_and(|d| d.contains("notice, handover, export")))),
        "the provider's queue says what waits for a person: {}",
        queue.json
    );

    // ── idempotent: more passes write nothing twice ──────────────────────────────────────────────
    let events = "SELECT count(*) FROM ops_outbox WHERE event_type = 'engagement.offboarding_step' \
                  AND data->>'engagement_id' = $1::text";
    let written = count(&api, events, team).await?;
    ensure!(written == 4, "two steps, told to both sides: {written}");
    for _ in 0..2 {
        let (open, closed) =
            ever_ops_domain_engagements::offboarding::advance_open(&api.sys, "Ever Ops").await;
        ensure!(open == 1 && closed == 0, "{open} open, {closed} closed");
    }
    ensure!(
        count(&api, events, team).await? == written
            && count(
                &api,
                "SELECT count(*) FROM engagement_offboarding_steps WHERE engagement_id = $1",
                team
            )
            .await?
                == 8,
        "a second pass writes no step and no event twice"
    );

    // ── the operator's steps ─────────────────────────────────────────────────────────────────────
    expect_code(
        &api.post(
            &mark("notice"),
            Req::as_(&buyer).json(json!({ "state": "done" })),
        )
        .await?,
        StatusCode::FORBIDDEN,
        "not_provider_member",
        "a customer marks no step",
    )?;
    expect_code(
        &api.post(
            &mark("final_hours"),
            Req::as_(&operator).json(json!({ "state": "done" })),
        )
        .await?,
        StatusCode::CONFLICT,
        "invalid_state",
        "a system step is not an operator's",
    )?;
    expect_code(
        &api.post(
            &mark("retention_wipe"),
            Req::as_(&operator).json(json!({ "state": "done" })),
        )
        .await?,
        StatusCode::CONFLICT,
        "invalid_state",
        "the wipe is confirmed by staff",
    )?;
    expect_code(
        &api.post(
            &mark("celebrate"),
            Req::as_(&operator).json(json!({ "state": "done" })),
        )
        .await?,
        StatusCode::UNPROCESSABLE_ENTITY,
        "validation",
        "an unknown step",
    )?;
    expect_code(
        &api.post(
            &mark("notice"),
            Req::as_(&operator).json(json!({ "state": "skipped" })),
        )
        .await?,
        StatusCode::UNPROCESSABLE_ENTITY,
        "validation",
        "only the export can be skipped",
    )?;
    let noticed = api
        .post(
            &mark("notice"),
            Req::as_(&operator).json(
                json!({ "state": "done", "detail": "Stop date 12 December confirmed by e-mail" }),
            ),
        )
        .await?;
    expect(&noticed, StatusCode::OK, "notice")?;
    ensure!(
        state_of(&noticed.json, "notice") == "done"
            && noticed.json["steps"][0]["detail"] == "Stop date 12 December confirmed by e-mail",
        "{}",
        noticed.json
    );
    let again = api
        .post(
            &mark("notice"),
            Req::as_(&operator).json(json!({ "state": "done" })),
        )
        .await?;
    expect(&again, StatusCode::OK, "the same mark again")?;
    ensure!(
        again.json["steps"][0] == noticed.json["steps"][0],
        "a repeated mark changes nothing: {}",
        again.json
    );
    expect(
        &api.post(
            &mark("handover"),
            Req::as_(&operator).json(json!({ "state": "done" })),
        )
        .await?,
        StatusCode::OK,
        "handover",
    )?;
    let skipped = api
        .post(
            &mark("export"),
            Req::as_(&operator).json(json!({ "state": "skipped" })),
        )
        .await?;
    expect(&skipped, StatusCode::OK, "export skipped")?;
    ensure!(
        skipped.json["steps"][3]["detail"] == "no export was asked for"
            && skipped.json["state"] == "in_progress",
        "{}",
        skipped.json
    );
    expect_code(
        &api.post(
            &mark("export"),
            Req::as_(&operator).json(json!({ "state": "done" })),
        )
        .await?,
        StatusCode::CONFLICT,
        "invalid_state",
        "a contradicting second mark",
    )?;
    let queue = api
        .get("/v1/provider/agency-a/console/queue", Req::as_(&operator))
        .await?;
    ensure!(
        !queue.json["items"]
            .as_array()
            .is_some_and(|a| a.iter().any(|i| i["kind"] == "engagement-offboarding")),
        "nothing waits for the operator any more: {}",
        queue.json
    );

    // ── the machine and the wipe ─────────────────────────────────────────────────────────────────
    expect_code(
        &api.post(&confirm, Req::as_(&staff).json(json!({ "state": "done" })))
            .await?,
        StatusCode::CONFLICT,
        "invalid_state",
        "no wipe while the machine stands",
    )?;
    // Ever One reports the verified export, then the destroyed machine
    sqlx::query(
        "UPDATE agent_instances SET workspace_export_id = 'exp_fx_1', workspace_export_verified_at = now() \
         WHERE engagement_id = $1",
    )
    .bind(team)
    .execute(&api.sys)
    .await?;
    sqlx::query("UPDATE agent_instances SET state = 'destroyed' WHERE engagement_id = $1")
        .bind(team)
        .execute(&api.sys)
        .await?;
    ever_ops_domain_engagements::offboarding::advance_open(&api.sys, "Ever Ops").await;
    let record = api.get(&client_read, Req::as_(&buyer)).await?;
    ensure!(
        state_of(&record.json, "machine_archived") == "done"
            && state_of(&record.json, "retention_wipe") == "pending",
        "{}",
        record.json
    );
    expect_code(
        &api.post(&confirm, Req::as_(&staff).json(json!({ "state": "done" })))
            .await?,
        StatusCode::CONFLICT,
        "invalid_state",
        "no wipe while the retention runs",
    )?;
    // the retention period passes
    sqlx::query(
        "UPDATE engagements SET started_at = now() - interval '90 days', ended_at = now() - interval '31 days' \
         WHERE id = $1",
    )
    .bind(team)
    .execute(&api.sys)
    .await?;
    // … but the engagement is under a legal hold: nobody is asked for the wipe and it cannot be confirmed
    sqlx::query("UPDATE engagements SET legal_hold = true WHERE id = $1")
        .bind(team)
        .execute(&api.sys)
        .await?;
    ever_ops_domain_engagements::offboarding::advance_open(&api.sys, "Ever Ops").await;
    let asked = |queue: &Value| {
        queue["items"]
            .as_array()
            .is_some_and(|a| a.iter().any(|i| i["kind"] == "engagement-retention-ended"))
    };
    let queue = api
        .get("/v1/provider/agency-a/console/queue", Req::as_(&operator))
        .await?;
    ensure!(
        !asked(&queue.json),
        "no wipe is asked for under a legal hold: {}",
        queue.json
    );
    expect_code(
        &api.post(&confirm, Req::as_(&staff).json(json!({ "state": "done" })))
            .await?,
        StatusCode::CONFLICT,
        "invalid_state",
        "no wipe under a legal hold",
    )?;
    sqlx::query("UPDATE engagements SET legal_hold = false WHERE id = $1")
        .bind(team)
        .execute(&api.sys)
        .await?;
    ever_ops_domain_engagements::offboarding::advance_open(&api.sys, "Ever Ops").await;
    let queue = api
        .get("/v1/provider/agency-a/console/queue", Req::as_(&operator))
        .await?;
    ensure!(
        asked(&queue.json),
        "the provider is told the retention is over: {}",
        queue.json
    );
    ensure!(
        closing_mails(&api, &mail, "FX-A-02")?.is_empty(),
        "no closing mail before the last step"
    );
    let closed = api
        .post(&confirm, Req::as_(&staff).json(json!({ "state": "done" })))
        .await?;
    expect(&closed, StatusCode::OK, "staff confirm the wipe")?;
    ensure!(
        closed.json["state"] == "closed"
            && states(&closed.json).iter().all(|(_, s)| s != "pending"),
        "{}",
        closed.json
    );
    let archived: bool =
        sqlx::query_scalar("SELECT archived_at IS NOT NULL FROM engagements WHERE id = $1")
            .bind(team)
            .fetch_one(&api.sys)
            .await?;
    ensure!(archived, "a closed engagement is archived");
    let mail_jobs = "SELECT count(*) FROM ops_job WHERE kind = 'engagement.offboard_mail' \
                     AND payload->>'engagement_id' = $1::text";
    ensure!(
        count(&api, mail_jobs, team).await? == 1
            && closing_mails(&api, &mail, "FX-A-02")?.is_empty(),
        "closing queued one mail job for the one owner and sent nothing in the request"
    );
    ensure!(
        closed.json["steps"][7]["detail"] == "confirmation e-mail to 1 owner(s)",
        "{}",
        closed.json["steps"][7]
    );
    ever_ops_worker::jobs::run_due(&api.sys, &jobs, 50).await?;
    {
        let sent = closing_mails(&api, &mail, "FX-A-02")?;
        ensure!(sent.len() == 1, "one closing mail: {}", sent.len());
        let m = &sent[0];
        ensure!(
            m.to == t.org_a_owner.1
                && m.subject.contains("engagement is closed")
                && m.text.contains("FX-A-02")
                && m.text.contains("machine(s) destroyed")
                && m.text.contains("no export was asked for")
                && !m.text.contains('$'),
            "the closing mail says what the record says: {} / {}",
            m.subject,
            m.text
        );
    }
    // more passes and a repeated confirmation send nothing again
    ever_ops_domain_engagements::offboarding::advance_open(&api.sys, "Ever Ops").await;
    ever_ops_worker::jobs::run_due(&api.sys, &jobs, 50).await?;
    expect(
        &api.post(&confirm, Req::as_(&staff).json(json!({ "state": "done" })))
            .await?,
        StatusCode::OK,
        "the same confirmation again",
    )?;
    ever_ops_worker::jobs::run_due(&api.sys, &jobs, 50).await?;
    ensure!(
        closing_mails(&api, &mail, "FX-A-02")?.len() == 1
            && count(&api, mail_jobs, team).await? == 1,
        "the closing mail is queued once and goes once"
    );
    {
        // the mail job by itself: somebody who is not an owner gets nothing; a deployment without mail sends none
        use ever_ops_domain_engagements::offboarding::{ClosingMail, send_closing_mail};
        let not_owner = send_closing_mail(
            &api.sys,
            mail.as_ref(),
            "Ever Ops",
            team,
            t.provider_a_owner.0,
        )
        .await?;
        let no_mail =
            send_closing_mail(&api.sys, &NoMail, "Ever Ops", team, t.org_a_owner.0).await?;
        ensure!(
            not_owner == ClosingMail::NoRecipient && no_mail == ClosingMail::MailOff,
            "{not_owner:?} / {no_mail:?}"
        );
        ensure!(
            closing_mails(&api, &mail, "FX-A-02")?.len() == 1,
            "neither sent anything"
        );
    }
    let final_read = api.get(&client_read, Req::as_(&buyer)).await?;
    ensure!(final_read.json["state"] == "closed", "{}", final_read.json);
    let queue = api
        .get("/v1/provider/agency-a/console/queue", Req::as_(&operator))
        .await?;
    ensure!(
        !queue.json["items"]
            .as_array()
            .is_some_and(|a| a.iter().any(|i| i["kind"]
                .as_str()
                .is_some_and(|k| k.starts_with("engagement-")))),
        "nothing of this offboarding is left on the queue: {}",
        queue.json
    );

    // ── an engagement without a machine: nothing to archive, nothing kept ────────────────────────
    let bare: Uuid = sqlx::query_scalar(
        "INSERT INTO engagements (org_id, provider_id, kind, code, channel, direct_source, state, started_at) \
         VALUES ($1, $2, 'agent', 'FX-A-09', 'direct', 'offline', 'active', now() - interval '3 days') RETURNING id",
    )
    .bind(t.org_a)
    .bind(t.provider_a)
    .fetch_one(&api.sys)
    .await?;
    // its one agent was requested and never provisioned: `end` moves it to `archiving`, where it would wait
    // for a machine's destruction that can never come
    sqlx::query(
        "INSERT INTO agent_instances (engagement_id, agent_profile_id, release_id, ordinal, runtime, state) \
         SELECT $1, i.agent_profile_id, i.release_id, 7, 'claude-code', 'requested' \
         FROM agent_instances i WHERE i.engagement_id = $2 LIMIT 1",
    )
    .bind(bare)
    .bind(team)
    .execute(&api.sys)
    .await?;
    let ended = api
        .post(
            &format!("/v1/staff/engagements/{bare}/end"),
            Req::as_(&staff)
                .idem()
                .json(json!({ "reason": "the client stopped" })),
        )
        .await?;
    ensure!(
        ended.status.is_success(),
        "end: {} {}",
        ended.status,
        ended.json
    );
    ever_ops_worker::jobs::run_due(&api.sys, &jobs, 50).await?;
    let bare_read = format!("/v1/provider/agency-a/engagements/{bare}/offboarding");
    let record = api.get(&bare_read, Req::as_(&operator)).await?;
    ensure!(
        state_of(&record.json, "machine_archived") == "skipped"
            && state_of(&record.json, "retention_wipe") == "skipped"
            && state_of(&record.json, "final_hours") == "done"
            && record.json["steps"][2]["detail"] == "no hours were counted for this engagement"
            && record.json["state"] == "in_progress",
        "{}",
        record.json
    );
    ensure!(
        count(
            &api,
            "SELECT count(*) FROM agent_instances WHERE engagement_id = $1 AND state = 'archiving' \
               AND machine_id IS NULL",
            bare
        )
        .await?
            == 1,
        "the never-provisioned instance is archiving with no machine, and holds nothing open"
    );
    let mut last = Value::Null;
    for (step, state) in [("notice", "done"), ("handover", "done"), ("export", "done")] {
        let a = api
            .post(
                &format!("/v1/provider/agency-a/engagements/{bare}/offboarding/{step}"),
                Req::as_(&operator).json(json!({ "state": state })),
            )
            .await?;
        expect(&a, StatusCode::OK, step)?;
        last = a.json;
    }
    ensure!(
        last["state"] == "closed",
        "the operator's last mark closes it: {last}"
    );
    ever_ops_worker::jobs::run_due(&api.sys, &jobs, 50).await?;
    ensure!(
        closing_mails(&api, &mail, "FX-A-09")?.len() == 1,
        "its closing mail went too, once"
    );

    // ── coverage ─────────────────────────────────────────────────────────────────────────────────
    let uncovered = api
        .contract
        .uncovered_where(|o| o.template.contains("/offboarding"));
    ensure!(
        uncovered.is_empty(),
        "offboarding operations never exercised: {uncovered:?}"
    );
    api.world.db.drop_database().await.context("drop")?;
    Ok(())
}
