// SPDX-License-Identifier: Apache-2.0
//! The work an engagement's agents did (api-spec §5.2 tasks / diary / daily reports, §5A.4 provider
//! reads, §5A.5 daily-report drafts), every answer checked against `/v1/openapi.json`.
//!
//! Covers: the customer's tasks (filters; another org's task `404`) with client-safe events only — never an
//! operator note, a budget threshold, the approval or action plumbing, an instance state; payloads projected to
//! allow-listed keys, actors without ids — the diary hour buckets (operator notes hidden; the current version's
//! billable minutes for an instance billed on its own, worked minutes only for a team hour; `from` rounds down;
//! window limits), the sent daily reports only; the provider's console reads every event and the notes, a
//! provider key the client-safe view; an operator edits a draft (`If-Match`; stale `409`) and sends it as
//! previewed (`If-Match`); a sent report never changes (API and database). Known-bad controls: keys without
//! `tasks:read` / `diary:read`, another org, another provider, a provider key on the console, an admin without a
//! person, an operator not on the engagement, a suspended provider.

use anyhow::{Context, Result, ensure};
use axum::http::StatusCode;
use ever_ops_integration_tests::api::{Answer, Api, Req};
use serde_json::json;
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

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn tasks_diary_and_daily_reports() -> Result<()> {
    let api = Api::new().await?;
    let t = api.world.t.clone();
    let org_a = t.org_a;
    let team = id_of(&api, "SELECT id FROM engagements WHERE code = 'FX-A-02'").await?;
    let inst = id_of(
        &api,
        "SELECT i.id FROM agent_instances i JOIN engagements e ON e.id = i.engagement_id WHERE e.code = 'FX-A-02'",
    )
    .await?;
    let task = id_of(
        &api,
        "SELECT id FROM tasks WHERE title = 'Fix the login page'",
    )
    .await?;
    let b_task = id_of(&api, "SELECT id FROM tasks WHERE title = 'Ship the report'").await?;
    let b_inst = id_of(
        &api,
        "SELECT i.id FROM agent_instances i JOIN engagements e ON e.id = i.engagement_id WHERE e.code = 'FX-B-01' LIMIT 1",
    )
    .await?;
    let report = id_of(
        &api,
        "SELECT d.id FROM daily_reports d JOIN engagements e ON e.id = d.engagement_id WHERE e.code = 'FX-A-02'",
    )
    .await?;
    // An operator note (internal), a PR event (client-safe), and a recent diary hour with a note and minutes.
    sqlx::query(
        "INSERT INTO task_events (task_id, instance_id, kind, actor, payload, occurred_at) VALUES \
         ($1, $2, 'operator.note', 'operator', '{\"text\": \"internal: client is slow\"}', now() - interval '2 hours'), \
         ($1, $2, 'pr.opened', 'agent', '{\"pr\": 12}', now() - interval '1 hour'), \
         ($1, $2, 'task.state_changed', 'operator:00000000-0000-0000-0000-000000000001', \
            '{\"from\": \"in_progress\", \"to\": \"waiting_operator\", \"reason\": \"internal: needs a look\"}', \
            now() - interval '50 minutes'), \
         ($1, $2, 'budget.threshold', 'system', '{\"pct\": 80}', now() - interval '40 minutes'), \
         ($1, $2, 'approval.requested', 'agent', '{\"kind\": \"branch.delete\"}', now() - interval '30 minutes'), \
         ($1, $2, 'instance.state_changed', 'system', '{\"to\": \"waiting\"}', now() - interval '20 minutes')",
    )
    .bind(task)
    .bind(inst)
    .execute(&api.sys)
    .await?;
    sqlx::query(
        "INSERT INTO task_events (task_id, instance_id, kind, action, actor, payload, occurred_at) \
         VALUES ($1, $2, 'action.executed', 'branch.push', 'agent', '{\"branch\": \"fix\"}', now() - interval '10 minutes')",
    )
    .bind(task)
    .bind(inst)
    .execute(&api.sys)
    .await?;
    // The solo automated instance: an hour billed on its own (a retired version and the current one).
    let solo_inst = id_of(
        &api,
        "SELECT i.id FROM agent_instances i JOIN engagements e ON e.id = i.engagement_id WHERE e.code = 'FX-A-01'",
    )
    .await?;
    sqlx::query(
        "INSERT INTO work_diary_entries (instance_id, hour_bucket, messages_sent, summary) \
         VALUES ($1, '2026-11-02 10:00Z', 1, 'Ran the suite')",
    )
    .bind(solo_inst)
    .execute(&api.sys)
    .await?;
    sqlx::query(
        "INSERT INTO billable_minutes (instance_id, org_id, provider_id, billed_via, hour_bucket, billing_day, version, \
           working_seconds, cumulative_seconds, billable_minutes, is_current) VALUES \
         ($1, $2, $3, 'self', '2026-11-02 10:00Z', '2026-11-02', 1, 1800, 1800, 30, false), \
         ($1, $2, $3, 'self', '2026-11-02 10:00Z', '2026-11-02', 2, 720, 720, 12, true)",
    )
    .bind(solo_inst)
    .bind(org_a)
    .bind(t.provider_a)
    .execute(&api.sys)
    .await?;
    sqlx::query(
        "INSERT INTO work_diary_entries (instance_id, hour_bucket, task_ids, messages_sent, operator_notes, summary) \
         VALUES ($1, date_trunc('hour', now()) - interval '2 hours', ARRAY[$2]::uuid[], 4, \
                 '[{\"text\": \"internal: watch the tests\"}]', 'Opened PR #12')",
    )
    .bind(inst)
    .bind(task)
    .execute(&api.sys)
    .await?;

    let buyer = api.sign_in(&t.org_a_owner.1, "web").await?;
    let key_with = |scopes: serde_json::Value| {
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
    let reader = key_with(json!(["tasks:read", "diary:read"])).await?;
    let other = key_with(json!(["engagements:read"])).await?;

    // ── tasks ─────────────────────────────────────────────────────────────────────────────────────
    let tasks = api
        .get(&format!("/v1/client/orgs/{org_a}/tasks"), Req::as_(&reader))
        .await?;
    expect(&tasks, StatusCode::OK, "tasks")?;
    ensure!(
        tasks.json["items"]
            .as_array()
            .is_some_and(|i| i.iter().any(|x| x["id"] == task.to_string())
                && !i.iter().any(|x| x["id"] == b_task.to_string())),
        "{}",
        tasks.json
    );
    expect_code(
        &api.get(&format!("/v1/client/orgs/{org_a}/tasks"), Req::as_(&other))
            .await?,
        StatusCode::FORBIDDEN,
        "scope_missing",
        "a key without tasks:read (control)",
    )?;
    expect_code(
        &api.get(
            &format!("/v1/client/orgs/{org_a}/tasks?state=sleeping"),
            Req::as_(&buyer),
        )
        .await?,
        StatusCode::UNPROCESSABLE_ENTITY,
        "validation",
        "closed state enum",
    )?;
    let one = api
        .get(&format!("/v1/client/tasks/{task}"), Req::as_(&buyer))
        .await?;
    expect(&one, StatusCode::OK, "task")?;
    let kinds: Vec<&str> = one.json["events"]
        .as_array()
        .context("events")?
        .iter()
        .filter_map(|e| e["kind"].as_str())
        .collect();
    ensure!(
        kinds.contains(&"pr.opened")
            && kinds.contains(&"task.state_changed")
            && !kinds.iter().any(|k| [
                "operator.note",
                "budget.threshold",
                "approval.requested",
                "instance.state_changed",
                "action.executed"
            ]
            .contains(k)),
        "client-safe events only: {kinds:?}"
    );
    let changed = one.json["events"]
        .as_array()
        .and_then(|e| e.iter().find(|x| x["kind"] == "task.state_changed"))
        .context("state change")?;
    ensure!(
        changed["payload"] == json!({ "from": "in_progress", "to": "waiting_operator" })
            && changed["actor"] == "operator",
        "no internal reason, no person id: {changed}"
    );
    expect_code(
        &api.get(&format!("/v1/client/tasks/{b_task}"), Req::as_(&buyer))
            .await?,
        StatusCode::NOT_FOUND,
        "not_found",
        "another org's task",
    )?;

    // ── diary ─────────────────────────────────────────────────────────────────────────────────────
    let diary = api
        .get(
            &format!("/v1/client/instances/{inst}/diary"),
            Req::as_(&reader),
        )
        .await?;
    expect(&diary, StatusCode::OK, "diary")?;
    let hour = &diary.json["items"][0];
    ensure!(
        hour["summary"] == "Opened PR #12" && hour.get("operator_notes").is_none(),
        "the customer never reads operator notes: {}",
        diary.json
    );
    expect_code(
        &api.get(
            &format!("/v1/client/instances/{inst}/diary?from=2026-01-01T00:00:00Z&to=2026-06-01T00:00:00Z"),
            Req::as_(&buyer),
        )
        .await?,
        StatusCode::UNPROCESSABLE_ENTITY,
        "validation",
        "a window over 31 days",
    )?;
    expect_code(
        &api.get(
            &format!("/v1/client/instances/{b_inst}/diary"),
            Req::as_(&buyer),
        )
        .await?,
        StatusCode::NOT_FOUND,
        "not_found",
        "another org's instance",
    )?;
    for path in [
        format!("/v1/client/instances/{inst}/diary"),
        format!("/v1/client/orgs/{org_a}/daily-reports"),
    ] {
        expect_code(
            &api.get(&path, Req::as_(&other)).await?,
            StatusCode::FORBIDDEN,
            "scope_missing",
            "a key without diary:read (control)",
        )?;
    }
    // Billable minutes: the current version of an hour billed on its own; a team hour shows worked
    // minutes only (the team bills the union of its members' time). `from` rounds down to its hour.
    let window = "from=2026-11-02T00:30:00Z&to=2026-11-02T23:00:00Z";
    let solo_diary = api
        .get(
            &format!("/v1/client/instances/{solo_inst}/diary?{window}&billable_only=true"),
            Req::as_(&buyer),
        )
        .await?;
    ensure!(
        solo_diary.json["items"][0]["billable_minutes"] == 12
            && solo_diary.json["items"][0]["worked_minutes"] == 12,
        "the current version only: {}",
        solo_diary.json
    );
    let team_diary = api
        .get(
            &format!("/v1/client/instances/{inst}/diary?from=2026-11-02T09:30:00Z&to=2026-11-02T23:00:00Z"),
            Req::as_(&buyer),
        )
        .await?;
    let nine = team_diary.json["items"]
        .as_array()
        .and_then(|i| i.iter().find(|h| h["hour_start"] == "2026-11-02T09:00:00Z"))
        .context("the 09:00 hour (from rounds down)")?;
    ensure!(
        nine.get("billable_minutes").is_none() && nine["worked_minutes"] == 30,
        "a team hour: worked minutes only: {nine}"
    );

    // ── daily reports: drafts are the provider's ──────────────────────────────────────────────────
    let reports = api
        .get(
            &format!("/v1/client/orgs/{org_a}/daily-reports"),
            Req::as_(&buyer),
        )
        .await?;
    expect(&reports, StatusCode::OK, "reports")?;
    ensure!(
        reports.json["items"].as_array().is_some_and(Vec::is_empty),
        "a draft never reaches the customer: {}",
        reports.json
    );

    // ── provider ──────────────────────────────────────────────────────────────────────────────────
    let owner_a = api.sign_in(&t.provider_a_owner.1, "web").await?;
    api.second_factor(&owner_a, "/v1/provider/2fa").await?;
    let ptasks = api
        .get(
            &format!("/v1/provider/agency-a/engagements/{team}/tasks"),
            Req::as_(&owner_a),
        )
        .await?;
    expect(&ptasks, StatusCode::OK, "provider tasks")?;
    let ptask = api
        .get(
            &format!("/v1/provider/agency-a/tasks/{task}"),
            Req::as_(&owner_a),
        )
        .await?;
    ensure!(
        ptask.json["events"]
            .as_array()
            .is_some_and(|e| e.iter().any(|x| x["kind"] == "operator.note")),
        "the provider reads every event: {}",
        ptask.json
    );
    expect_code(
        &api.get(
            &format!("/v1/provider/agency-a/tasks/{b_task}"),
            Req::as_(&owner_a),
        )
        .await?,
        StatusCode::NOT_FOUND,
        "not_found",
        "another provider's task",
    )?;
    let pdiary = api
        .get(
            &format!("/v1/provider/agency-a/instances/{inst}/diary"),
            Req::as_(&owner_a),
        )
        .await?;
    ensure!(
        pdiary.json["items"][0]["operator_notes"][0]["text"] == "internal: watch the tests",
        "{}",
        pdiary.json
    );
    let drafts = api
        .get(
            "/v1/provider/agency-a/console/daily-reports?state=draft",
            Req::as_(&owner_a),
        )
        .await?;
    expect(&drafts, StatusCode::OK, "drafts")?;
    let draft = api
        .get(
            &format!("/v1/provider/agency-a/console/daily-reports/{report}"),
            Req::as_(&owner_a),
        )
        .await?;
    ensure!(draft.json["state"] == "draft", "{}", draft.json);
    let path = format!("/v1/provider/agency-a/console/daily-reports/{report}");
    expect_code(
        &api.patch(
            &path,
            Req::as_(&owner_a)
                .header("if-match", "\"nope\"")
                .json(json!({ "body_md": "Edited" })),
        )
        .await?,
        StatusCode::CONFLICT,
        "stale",
        "a stale draft",
    )?;
    let rev = draft.json["rev"].as_str().unwrap_or_default().to_owned();
    let edited = api
        .patch(
            &path,
            Req::as_(&owner_a)
                .header("if-match", &format!("\"{rev}\""))
                .json(json!({ "body_md": "Shipped the login fix; PR #12 is open." })),
        )
        .await?;
    expect(&edited, StatusCode::OK, "edit draft")?;
    let pk = api
        .post(
            "/v1/provider/agency-a/api-keys",
            Req::as_(&owner_a)
                .idem()
                .json(json!({ "name": "ci", "scopes": ["provider.engagements.read"] })),
        )
        .await?;
    let pkey = pk.json["key"].as_str().context("pkey")?.to_owned();
    let new_rev = format!("\"{}\"", edited.json["rev"].as_str().unwrap_or_default());
    expect_code(
        &api.post(
            &format!("{path}/send"),
            Req::as_(&pkey).header("if-match", &new_rev),
        )
        .await?,
        StatusCode::FORBIDDEN,
        "scope_missing",
        "a provider key never sends a report (control)",
    )?;
    // A provider key reads tasks the way the customer does (no operator note).
    let key_task = api
        .get(
            &format!("/v1/provider/agency-a/tasks/{task}"),
            Req::as_(&pkey),
        )
        .await?;
    ensure!(
        key_task.status == StatusCode::OK
            && key_task.json["events"]
                .as_array()
                .is_some_and(|e| !e.iter().any(|x| x["kind"] == "operator.note")),
        "a key sees the client-safe view: {}",
        key_task.json
    );
    // Who may send: an admin without a person never; an operator not on the engagement never.
    let member_of = |email: &'static str, role: &'static str, person: Option<&'static str>| {
        let api = &api;
        async move {
            let mut c = api.sys.acquire().await?;
            let u = ever_ops_domain_identities::ensure_user(&mut c, email, "Fixture").await?;
            let person: Option<Uuid> = match person {
                Some(slug) => Some(
                    sqlx::query_scalar("SELECT id FROM people WHERE slug = $1")
                        .bind(slug)
                        .fetch_one(&mut *c)
                        .await?,
                ),
                None => None,
            };
            sqlx::query(
                "INSERT INTO provider_members (provider_id, user_id, role, person_id) VALUES ($1, $2, $3::provider_role, $4)",
            )
            .bind(t.provider_a)
            .bind(u)
            .bind(role)
            .bind(person)
            .execute(&mut *c)
            .await?;
            drop(c);
            let s = api.sign_in(email, "web").await?;
            api.second_factor(&s, "/v1/provider/2fa").await?;
            anyhow::Ok(s)
        }
    };
    let admin = member_of("admin-a@example.test", "provider_admin", None).await?;
    let stranger = member_of("op2-a@example.test", "operator", Some("fx-a-lead")).await?;
    for (who, code, what) in [
        (&admin, "not_an_operator", "an admin without a person"),
        (
            &stranger,
            "not_assigned",
            "an operator not on the engagement",
        ),
    ] {
        expect_code(
            &api.post(
                &format!("{path}/send"),
                Req::as_(who).header("if-match", &new_rev),
            )
            .await?,
            StatusCode::FORBIDDEN,
            code,
            &format!("{what} never sends (control)"),
        )?;
    }
    expect_code(
        &api.post(
            &format!("{path}/send"),
            Req::as_(&owner_a).header("if-match", &format!("\"{rev}\"")),
        )
        .await?,
        StatusCode::CONFLICT,
        "stale",
        "sending a draft that changed since the preview",
    )?;
    sqlx::query("UPDATE providers SET status = 'suspended' WHERE id = $1")
        .bind(t.provider_a)
        .execute(&api.sys)
        .await?;
    expect_code(
        &api.post(
            &format!("{path}/send"),
            Req::as_(&owner_a).header("if-match", &new_rev),
        )
        .await?,
        StatusCode::FORBIDDEN,
        "provider_suspended",
        "a suspended provider never sends (control)",
    )?;
    sqlx::query("UPDATE providers SET status = 'active' WHERE id = $1")
        .bind(t.provider_a)
        .execute(&api.sys)
        .await?;
    let sent = api
        .post(
            &format!("{path}/send"),
            Req::as_(&owner_a).header("if-match", &new_rev),
        )
        .await?;
    expect(&sent, StatusCode::OK, "send")?;
    ensure!(
        sqlx::query("UPDATE daily_reports SET draft_md = 'rewritten' WHERE id = $1")
            .bind(report)
            .execute(&api.sys)
            .await
            .is_err(),
        "the database refuses to rewrite a sent report"
    );
    ensure!(sent.json["state"] == "sent", "{}", sent.json);
    expect_code(
        &api.patch(
            &path,
            Req::as_(&owner_a)
                .header(
                    "if-match",
                    &format!("\"{}\"", sent.json["rev"].as_str().unwrap_or_default()),
                )
                .json(json!({ "body_md": "Rewritten" })),
        )
        .await?,
        StatusCode::CONFLICT,
        "invalid_state",
        "a sent report never changes",
    )?;
    let reports = api
        .get(
            &format!("/v1/client/orgs/{org_a}/daily-reports"),
            Req::as_(&reader),
        )
        .await?;
    ensure!(
        reports.json["items"][0]["body_md"] == "Shipped the login fix; PR #12 is open.",
        "the customer reads the sent report: {}",
        reports.json
    );

    // ── coverage ──────────────────────────────────────────────────────────────────────────────────
    let mine = |o: &ever_ops_integration_tests::contract::Operation| {
        o.template.contains("/tasks")
            || o.template.ends_with("/diary")
            || o.template.contains("/daily-reports")
    };
    let uncovered = api.contract.uncovered_where(mine);
    ensure!(
        uncovered.is_empty(),
        "work operations never exercised: {uncovered:?}"
    );
    api.world.db.drop_database().await?;
    Ok(())
}
