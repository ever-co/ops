// SPDX-License-Identifier: Apache-2.0
//! Approvals (api-spec §5.2 approvals, §5A.4 `…/approvals` and `send-plan`, §5A.5 console queue),
//! every answer checked against `/v1/openapi.json`.
//!
//! Covers: the buyer's inbox (filters, both approvers, another org's approval `404`), a buyer decision by an
//! owner, by a member only where the engagement lets members approve, by a key with `approvals:decide`; a
//! production deploy or a merge decided only by an owner in person, after the operator's review for an operated
//! agent (`409 operator_review_pending` before it); an edited message; a rejection without a comment (`422
//! comment_required`); `409 already_decided`; `410 expired` (the approval becomes `expired`, the action is
//! dropped); a trusted-kinds proposal approved only with its waiver (`409 waiver_required`); the provider's
//! plan (`send-plan` → buyer approval → the accepted plan on the engagement); the operator console queue
//! (claim, approve, edit, reject, the review that forwards a deploy to the customer or withdraws it; an admin
//! without a person `403 not_an_operator`; an operator not assigned `403 not_assigned`; a billing member and a
//! provider key `scope_missing`; another operator's claim `409`); edits that change a message's target
//! refused; every decision's `action.result` frame queued for the instance and its audit row; a retry after
//! `410` replays it; console items close when their approval is decided anywhere.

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

/// Inserts a pending approval (as the gate engine will) and returns its id.
#[allow(clippy::too_many_arguments)]
async fn pending(
    api: &Api,
    instance: Option<Uuid>,
    engagement: Uuid,
    subject: &str,
    action: Option<&str>,
    payload: Value,
    approver: &str,
    expired: bool,
) -> Result<Uuid> {
    let (requested, expires) = if expired {
        ("now() - interval '2 days'", "now() - interval '1 day'")
    } else {
        ("now()", "now() + interval '1 day'")
    };
    let sql = format!(
        "INSERT INTO approvals (instance_id, engagement_id, subject, action, proposed_payload, approver_kind, \
           requested_at, expires_at) \
         VALUES ($1, $2, $3::approval_subject, $4::action_kind, $5, $6::approver_kind, {requested}, {expires}) RETURNING id"
    );
    Ok(sqlx::query_scalar(sqlx::AssertSqlSafe(sql))
        .bind(instance)
        .bind(engagement)
        .bind(subject)
        .bind(action)
        .bind(payload)
        .bind(approver)
        .fetch_one(&api.sys)
        .await?)
}

/// A console queue item for an approval (as the gate engine raises it).
async fn queue_item(api: &Api, provider: Uuid, approval: Uuid, engagement: Uuid) -> Result<Uuid> {
    Ok(sqlx::query_scalar(
        "INSERT INTO needs_a_look_items (provider_id, kind, dedupe_key, engagement_id, approval_id, priority, severity, title) \
         VALUES ($1, 'approval', 'approval:' || $2::text, $3, $2, 'P1', 'warn', 'Approve an action') RETURNING id",
    )
    .bind(provider)
    .bind(approval)
    .bind(engagement)
    .fetch_one(&api.sys)
    .await?)
}

async fn frame_of(api: &Api, instance: Uuid, approval: Uuid) -> Result<Option<Value>> {
    Ok(sqlx::query_scalar(
        "SELECT data -> 'frame' FROM ops_outbox WHERE topic = $1 AND event_type = 'action.result' \
           AND data ->> 'approval_id' = $2 ORDER BY seq DESC LIMIT 1",
    )
    .bind(format!("instance:{instance}:link"))
    .bind(approval.to_string())
    .fetch_optional(&api.sys)
    .await?)
}

async fn state_of(api: &Api, approval: Uuid) -> Result<String> {
    Ok(
        sqlx::query_scalar("SELECT state::text FROM approvals WHERE id = $1")
            .bind(approval)
            .fetch_one(&api.sys)
            .await?,
    )
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn approvals_inbox_decisions_plan_and_console_queue() -> Result<()> {
    let api = Api::new().await?;
    let t = api.world.t.clone();
    let org_a = t.org_a;
    let solo = id_of(&api, "SELECT id FROM engagements WHERE code = 'FX-A-01'").await?;
    let team = id_of(&api, "SELECT id FROM engagements WHERE code = 'FX-A-02'").await?;
    let b_eng = id_of(&api, "SELECT id FROM engagements WHERE code = 'FX-B-01'").await?;
    let auto_inst = id_of(
        &api,
        "SELECT i.id FROM agent_instances i JOIN engagements e ON e.id = i.engagement_id WHERE e.code = 'FX-A-01'",
    )
    .await?;
    let op_inst = id_of(
        &api,
        "SELECT i.id FROM agent_instances i JOIN engagements e ON e.id = i.engagement_id WHERE e.code = 'FX-A-02'",
    )
    .await?;
    let b_approval = id_of(
        &api,
        "SELECT a.id FROM approvals a JOIN engagements e ON e.id = a.engagement_id WHERE e.code = 'FX-B-01' LIMIT 1",
    )
    .await?;
    // FX-A-01 runs an automated agent; deploys to production are enabled, merges too.
    sqlx::query("UPDATE engagements SET merge_enabled = true WHERE id IN ($1, $2)")
        .bind(solo)
        .bind(team)
        .execute(&api.sys)
        .await?;
    sqlx::query("UPDATE engagements SET deploy_envs = '{production}' WHERE id = $1")
        .bind(team)
        .execute(&api.sys)
        .await?;

    let buyer = api.sign_in(&t.org_a_owner.1, "web").await?;
    let member_id = {
        let mut c = api.sys.acquire().await?;
        let m =
            ever_ops_domain_identities::ensure_user(&mut c, "member-a@example.test", "Member A")
                .await?;
        sqlx::query("INSERT INTO memberships (org_id, user_id, role) VALUES ($1, $2, 'member')")
            .bind(org_a)
            .bind(m)
            .execute(&mut *c)
            .await?;
        m
    };
    let member = api.sign_in("member-a@example.test", "web").await?;
    let made = api
        .post(
            &format!("/v1/client/orgs/{org_a}/api-keys"),
            Req::as_(&buyer)
                .idem()
                .json(json!({ "name": "ci", "scopes": ["approvals:decide"] })),
        )
        .await?;
    expect(&made, StatusCode::CREATED, "customer key")?;
    let key = made.json["key"].as_str().context("key")?.to_owned();
    let read_key = api
        .post(
            &format!("/v1/client/orgs/{org_a}/api-keys"),
            Req::as_(&buyer)
                .idem()
                .json(json!({ "name": "ro", "scopes": ["engagements:read"] })),
        )
        .await?
        .json["key"]
        .as_str()
        .context("ro key")?
        .to_owned();
    let _ = member_id;

    // ── the inbox ─────────────────────────────────────────────────────────────────────────────────
    let inbox = format!("/v1/client/orgs/{org_a}/approvals");
    let all = api.get(&inbox, Req::as_(&buyer)).await?;
    expect(&all, StatusCode::OK, "inbox")?;
    let items = all.json["items"].as_array().context("items")?;
    ensure!(
        items
            .iter()
            .any(|a| a["approver"] == "buyer" && a["action"] == "spend.external")
            && items.iter().any(|a| a["approver"] == "operator")
            && items.iter().all(|a| a["provider"]["slug"] == "agency-a"),
        "{}",
        all.json
    );
    let buyers = api
        .get(
            &format!("{inbox}?approver=buyer&state=pending"),
            Req::as_(&key),
        )
        .await?;
    ensure!(
        buyers.json["items"]
            .as_array()
            .is_some_and(|i| !i.is_empty() && i.iter().all(|a| a["approver"] == "buyer")),
        "{}",
        buyers.json
    );
    expect_code(
        &api.get(&format!("{inbox}?state=open"), Req::as_(&buyer))
            .await?,
        StatusCode::UNPROCESSABLE_ENTITY,
        "validation",
        "closed state filter",
    )?;
    expect_code(
        &api.get(&inbox, Req::as_(&read_key)).await?,
        StatusCode::FORBIDDEN,
        "scope_missing",
        "a key without approvals:decide or instances:read (control)",
    )?;
    expect_code(
        &api.get(
            &format!("/v1/client/approvals/{b_approval}"),
            Req::as_(&buyer),
        )
        .await?,
        StatusCode::NOT_FOUND,
        "not_found",
        "another org's approval",
    )?;

    // ── buyer decisions ───────────────────────────────────────────────────────────────────────────
    let spend = pending(
        &api,
        Some(auto_inst),
        solo,
        "action",
        Some("branch.delete"),
        json!({ "action_id": "act-1", "task_id": "t-1", "branch": "old" }),
        "buyer",
        false,
    )
    .await?;
    let decide = |id: Uuid| format!("/v1/client/approvals/{id}/decision");
    expect_code(
        &api.post(
            &decide(spend),
            Req::as_(&member)
                .idem()
                .json(json!({ "decision": "approve" })),
        )
        .await?,
        StatusCode::FORBIDDEN,
        "forbidden",
        "a member while members may not approve (control)",
    )?;
    expect_code(
        &api.post(
            &decide(spend),
            Req::as_(&buyer)
                .idem()
                .json(json!({ "decision": "reject" })),
        )
        .await?,
        StatusCode::UNPROCESSABLE_ENTITY,
        "comment_required",
        "a rejection without a comment",
    )?;
    let req = Req::as_(&key)
        .idem()
        .json(json!({ "decision": "approve", "comment": "ok" }));
    let ok = api.post(&decide(spend), req.clone()).await?;
    expect(&ok, StatusCode::OK, "a key with approvals:decide")?;
    ensure!(ok.json["state"] == "approved", "{}", ok.json);
    let replay = api.post(&decide(spend), req).await?;
    ensure!(
        replay.headers.get("idempotent-replayed").is_some() && replay.json == ok.json,
        "replay"
    );
    expect_code(
        &api.post(
            &decide(spend),
            Req::as_(&buyer)
                .idem()
                .json(json!({ "decision": "approve" })),
        )
        .await?,
        StatusCode::CONFLICT,
        "already_decided",
        "a second decision",
    )?;
    let frame = frame_of(&api, auto_inst, spend)
        .await?
        .context("action.result")?;
    ensure!(
        frame["action_id"] == "act-1" && frame["task_id"] == "t-1" && frame["status"] == "approved",
        "{frame}"
    );

    // Members decide once the engagement lets them (never a deploy or a merge).
    sqlx::query("UPDATE engagements SET members_can_approve = true WHERE id = $1")
        .bind(solo)
        .execute(&api.sys)
        .await?;
    let msg = pending(
        &api,
        Some(auto_inst),
        solo,
        "action",
        Some("message.external"),
        json!({ "action_id": "act-2", "text": "Hello" }),
        "buyer",
        false,
    )
    .await?;
    let edited = api
        .post(
            &decide(msg),
            Req::as_(&member).idem().json(
                json!({ "decision": "approve", "edited_payload": { "action_id": "act-2", "text": "Hello there" } }),
            ),
        )
        .await?;
    expect(
        &edited,
        StatusCode::OK,
        "a member edits and approves a message",
    )?;
    ensure!(
        edited.json["edited"] == true && edited.json["final_payload"]["text"] == "Hello there",
        "{}",
        edited.json
    );
    ensure!(
        frame_of(&api, auto_inst, msg).await?.context("frame")?["status"] == "approved"
            && frame_of(&api, auto_inst, msg).await?.context("frame")?["result"]["text"]
                == "Hello there",
        "edited frame"
    );
    let merge = pending(
        &api,
        Some(auto_inst),
        solo,
        "action",
        Some("pr.merge"),
        json!({ "action_id": "act-3", "pr": 7 }),
        "buyer",
        false,
    )
    .await?;
    for (who, code, what) in [
        (&member, "forbidden", "a member"),
        (&key, "forbidden", "a key"),
    ] {
        expect_code(
            &api.post(
                &decide(merge),
                Req::as_(who).idem().json(json!({ "decision": "approve" })),
            )
            .await?,
            StatusCode::FORBIDDEN,
            code,
            &format!("{what} never decides a merge (control)"),
        )?;
    }
    expect_code(
        &api.post(
            &decide(merge),
            Req::as_(&buyer)
                .idem()
                .json(json!({ "decision": "approve", "edited_payload": { "pr": 8 } })),
        )
        .await?,
        StatusCode::UNPROCESSABLE_ENTITY,
        "validation",
        "a merge is never edited",
    )?;
    expect(
        &api.post(
            &decide(merge),
            Req::as_(&buyer)
                .idem()
                .json(json!({ "decision": "approve" })),
        )
        .await?,
        StatusCode::OK,
        "the owner merges",
    )?;

    // Lapsed: 410, the approval becomes expired and the action is dropped.
    let lapsed = pending(
        &api,
        Some(auto_inst),
        solo,
        "action",
        Some("branch.delete"),
        json!({ "action_id": "act-4" }),
        "buyer",
        true,
    )
    .await?;
    let lapsed_req = Req::as_(&buyer)
        .idem()
        .json(json!({ "decision": "approve" }));
    expect_code(
        &api.post(&decide(lapsed), lapsed_req.clone()).await?,
        StatusCode::GONE,
        "expired",
        "a lapsed approval",
    )?;
    let again = api.post(&decide(lapsed), lapsed_req).await?;
    expect_code(
        &again,
        StatusCode::GONE,
        "expired",
        "a retry after 410 replays it",
    )?;
    ensure!(
        again.headers.get("idempotent-replayed").is_some(),
        "replayed"
    );
    // A viewer never decides.
    let viewer = {
        let mut c = api.sys.acquire().await?;
        let v =
            ever_ops_domain_identities::ensure_user(&mut c, "viewer-a@example.test", "Viewer A")
                .await?;
        sqlx::query("INSERT INTO memberships (org_id, user_id, role) VALUES ($1, $2, 'viewer')")
            .bind(org_a)
            .bind(v)
            .execute(&mut *c)
            .await?;
        drop(c);
        api.sign_in("viewer-a@example.test", "web").await?
    };
    let viewer_target = pending(
        &api,
        Some(auto_inst),
        solo,
        "action",
        Some("branch.delete"),
        json!({ "action_id": "act-v" }),
        "buyer",
        false,
    )
    .await?;
    expect_code(
        &api.post(
            &decide(viewer_target),
            Req::as_(&viewer)
                .idem()
                .json(json!({ "decision": "approve" })),
        )
        .await?,
        StatusCode::FORBIDDEN,
        "forbidden",
        "a viewer (control)",
    )?;
    // An edit never changes the message's target.
    let retarget = pending(
        &api,
        Some(auto_inst),
        solo,
        "action",
        Some("message.external"),
        json!({ "action_id": "act-t", "to": "client@example.test", "text": "Hi" }),
        "buyer",
        false,
    )
    .await?;
    for (edit, what) in [
        (
            json!({ "to": "attacker@example.test", "text": "Hi" }),
            "a new recipient",
        ),
        (
            json!({ "text": "Hi", "cc": "x@example.test" }),
            "an added field",
        ),
    ] {
        expect_code(
            &api.post(
                &decide(retarget),
                Req::as_(&buyer)
                    .idem()
                    .json(json!({ "decision": "approve", "edited_payload": edit })),
            )
            .await?,
            StatusCode::UNPROCESSABLE_ENTITY,
            "validation",
            what,
        )?;
    }
    ensure!(
        state_of(&api, lapsed).await? == "expired"
            && frame_of(&api, auto_inst, lapsed).await?.context("frame")?["status"] == "rejected",
        "lapsed → expired, dropped"
    );

    // An operator's approval is not the customer's.
    let op_approval = pending(
        &api,
        Some(op_inst),
        team,
        "action",
        Some("comment.pr"),
        json!({ "action_id": "act-5", "body": "LGTM" }),
        "operator",
        false,
    )
    .await?;
    expect_code(
        &api.post(
            &decide(op_approval),
            Req::as_(&buyer)
                .idem()
                .json(json!({ "decision": "approve" })),
        )
        .await?,
        StatusCode::FORBIDDEN,
        "forbidden",
        "the operator's approval (control)",
    )?;

    // A trusted-kinds proposal is accepted only with its waiver.
    let proposal = pending(
        &api,
        None,
        team,
        "trusted_actions",
        None,
        json!({ "action_kinds": ["pr.ready"] }),
        "buyer",
        false,
    )
    .await?;
    expect_code(
        &api.post(
            &decide(proposal),
            Req::as_(&buyer)
                .idem()
                .json(json!({ "decision": "approve" })),
        )
        .await?,
        StatusCode::CONFLICT,
        "waiver_required",
        "trusted kinds need the waiver",
    )?;
    expect(
        &api.post(
            &decide(proposal),
            Req::as_(&buyer)
                .idem()
                .json(json!({ "decision": "reject", "comment": "not now" })),
        )
        .await?,
        StatusCode::OK,
        "a proposal may be rejected",
    )?;

    // ── the provider's plan ───────────────────────────────────────────────────────────────────────
    let owner_a = api.sign_in(&t.provider_a_owner.1, "web").await?;
    api.second_factor(&owner_a, "/v1/provider/2fa").await?;
    let plan_path = format!("/v1/provider/agency-a/engagements/{team}/send-plan");
    expect_code(
        &api.post(
            &plan_path,
            Req::as_(&owner_a)
                .idem()
                .json(json!({ "title": "", "plan_md": "x" })),
        )
        .await?,
        StatusCode::UNPROCESSABLE_ENTITY,
        "validation",
        "an empty title",
    )?;
    expect_code(
        &api.post(
            &format!("/v1/provider/agency-a/engagements/{b_eng}/send-plan"),
            Req::as_(&owner_a)
                .idem()
                .json(json!({ "title": "Plan", "plan_md": "x" })),
        )
        .await?,
        StatusCode::NOT_FOUND,
        "not_found",
        "another provider's engagement",
    )?;
    let first_plan = api
        .post(
            &plan_path,
            Req::as_(&owner_a)
                .idem()
                .json(json!({ "title": "Week 0", "plan_md": "A first draft" })),
        )
        .await?;
    expect(&first_plan, StatusCode::ACCEPTED, "a first plan")?;
    let sent = api
        .post(
            &plan_path,
            Req::as_(&owner_a).idem().json(
                json!({ "title": "Week 1", "plan_md": "1. Fix the login\n2. Ship the report" }),
            ),
        )
        .await?;
    expect(&sent, StatusCode::ACCEPTED, "send-plan")?;
    ensure!(
        sent.json["superseded"] == first_plan.json["approval_id"],
        "the newer plan supersedes the older: {}",
        sent.json
    );
    let plan_id = Uuid::parse_str(sent.json["approval_id"].as_str().unwrap_or_default())?;
    let one = api
        .get(&format!("/v1/client/approvals/{plan_id}"), Req::as_(&buyer))
        .await?;
    ensure!(
        one.json["subject"] == "plan" && one.json["preview"]["title"] == "Week 1",
        "{}",
        one.json
    );
    expect(
        &api.post(
            &decide(plan_id),
            Req::as_(&buyer)
                .idem()
                .json(json!({ "decision": "approve" })),
        )
        .await?,
        StatusCode::OK,
        "the plan accepted",
    )?;
    let accepted: Value = sqlx::query_scalar("SELECT plan FROM engagements WHERE id = $1")
        .bind(team)
        .fetch_one(&api.sys)
        .await?;
    ensure!(accepted["accepted_plan"]["title"] == "Week 1", "{accepted}");
    let provider_view = api
        .get(
            &format!("/v1/provider/agency-a/engagements/{team}/approvals?state=all"),
            Req::as_(&owner_a),
        )
        .await?;
    expect(&provider_view, StatusCode::OK, "provider approvals")?;
    ensure!(
        provider_view.json["items"]
            .as_array()
            .is_some_and(|i| i.iter().any(|a| a["id"] == plan_id.to_string())),
        "{}",
        provider_view.json
    );

    // ── the operator console queue ────────────────────────────────────────────────────────────────
    let item = queue_item(&api, t.provider_a, op_approval, team).await?;
    let queue = api
        .get("/v1/provider/agency-a/console/queue", Req::as_(&owner_a))
        .await?;
    expect(&queue, StatusCode::OK, "queue")?;
    ensure!(
        queue.json["items"]
            .as_array()
            .is_some_and(|i| i.iter().any(|q| q["id"] == item.to_string())),
        "{}",
        queue.json
    );
    let detail = api
        .get(
            &format!("/v1/provider/agency-a/console/queue/{item}"),
            Req::as_(&owner_a),
        )
        .await?;
    ensure!(
        detail.json["approval"]["action"] == "comment.pr",
        "{}",
        detail.json
    );
    expect(
        &api.post(
            &format!("/v1/provider/agency-a/console/queue/{item}/claim"),
            Req::as_(&owner_a),
        )
        .await?,
        StatusCode::OK,
        "claim",
    )?;
    // The fixture's provider owner is also operator `a-op` (its person): it decides.
    let approved = api
        .post(
            &format!("/v1/provider/agency-a/console/queue/{item}/approve"),
            Req::as_(&owner_a).idem().json(json!({ "comment": "fine" })),
        )
        .await?;
    expect(&approved, StatusCode::OK, "operator approves")?;
    ensure!(
        approved.json["state"] == "resolved" && approved.json["approval"]["state"] == "approved",
        "{}",
        approved.json
    );
    ensure!(
        frame_of(&api, op_inst, op_approval)
            .await?
            .context("frame")?["status"]
            == "approved",
        "operator frame"
    );
    // An operated agent's production deploy: the operator reviews, then the owner decides.
    let deploy = pending(
        &api,
        Some(op_inst),
        team,
        "action",
        Some("deploy.production"),
        json!({ "action_id": "act-6", "env": "production" }),
        "buyer",
        false,
    )
    .await?;
    expect_code(
        &api.post(
            &decide(deploy),
            Req::as_(&buyer)
                .idem()
                .json(json!({ "decision": "approve" })),
        )
        .await?,
        StatusCode::CONFLICT,
        "operator_review_pending",
        "the customer before the operator's review",
    )?;
    let deploy_item = queue_item(&api, t.provider_a, deploy, team).await?;
    let fwd = api
        .post(
            &format!("/v1/provider/agency-a/console/queue/{deploy_item}/approve"),
            Req::as_(&owner_a).idem().json(json!({})),
        )
        .await?;
    expect(&fwd, StatusCode::OK, "operator review")?;
    ensure!(
        fwd.json["state"] == "waiting_client"
            && fwd.json["approval"]["state"] == "pending"
            && fwd.json["approval"]["operator_reviewed"] == true,
        "{}",
        fwd.json
    );
    expect(
        &api.post(
            &decide(deploy),
            Req::as_(&buyer)
                .idem()
                .json(json!({ "decision": "approve" })),
        )
        .await?,
        StatusCode::OK,
        "the owner approves the reviewed deploy",
    )?;
    // Edit and reject.
    let edit_approval = pending(
        &api,
        Some(op_inst),
        team,
        "action",
        Some("message.post"),
        json!({ "action_id": "act-7", "text": "Draft" }),
        "operator",
        false,
    )
    .await?;
    let edit_item = queue_item(&api, t.provider_a, edit_approval, team).await?;
    let edit = api
        .post(
            &format!("/v1/provider/agency-a/console/queue/{edit_item}/edit"),
            Req::as_(&owner_a)
                .idem()
                .json(json!({ "body": { "text": "Final" } })),
        )
        .await?;
    expect(&edit, StatusCode::OK, "operator edits")?;
    ensure!(edit.json["approval"]["edited"] == true, "{}", edit.json);
    let reject_approval = pending(
        &api,
        Some(op_inst),
        team,
        "action",
        Some("issue.close"),
        json!({ "action_id": "act-8" }),
        "operator",
        false,
    )
    .await?;
    let reject_item = queue_item(&api, t.provider_a, reject_approval, team).await?;
    expect_code(
        &api.post(
            &format!("/v1/provider/agency-a/console/queue/{reject_item}/reject"),
            Req::as_(&owner_a).json(json!({ "reason": " " })),
        )
        .await?,
        StatusCode::UNPROCESSABLE_ENTITY,
        "validation",
        "a rejection needs a reason",
    )?;
    let rejected = api
        .post(
            &format!("/v1/provider/agency-a/console/queue/{reject_item}/reject"),
            Req::as_(&owner_a).json(
                json!({ "reason": "Still in use", "instruct_agent": "Ask the client first" }),
            ),
        )
        .await?;
    expect(&rejected, StatusCode::OK, "operator rejects")?;
    let frame = frame_of(&api, op_inst, reject_approval)
        .await?
        .context("frame")?;
    ensure!(
        frame["status"] == "rejected"
            && frame["note"]
                .as_str()
                .is_some_and(|n| n.contains("Ask the client first")),
        "{frame}"
    );
    // Known-bad callers on the console.
    let pk = api
        .post(
            "/v1/provider/agency-a/api-keys",
            Req::as_(&owner_a)
                .idem()
                .json(json!({ "name": "ci", "scopes": ["provider.engagements.read"] })),
        )
        .await?;
    let pkey = pk.json["key"].as_str().context("pkey")?.to_owned();
    expect_code(
        &api.get("/v1/provider/agency-a/console/queue", Req::as_(&pkey))
            .await?,
        StatusCode::FORBIDDEN,
        "scope_missing",
        "a provider key never operates the console (control)",
    )?;
    expect_code(
        &api.post(
            &format!("/v1/provider/agency-a/console/queue/{edit_item}/approve"),
            Req::as_(&owner_a).idem().json(json!({})),
        )
        .await?,
        StatusCode::CONFLICT,
        "invalid_state",
        "a resolved item",
    )?;

    // More provider members: an admin without a person, an operator not assigned, a billing member.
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
    let billing = member_of("billing-a@example.test", "provider_billing", None).await?;
    let other_approval = pending(
        &api,
        Some(op_inst),
        team,
        "action",
        Some("issue.close"),
        json!({ "action_id": "act-9" }),
        "operator",
        false,
    )
    .await?;
    let other_item = queue_item(&api, t.provider_a, other_approval, team).await?;
    let approve_path = format!("/v1/provider/agency-a/console/queue/{other_item}/approve");
    for (who, code, what) in [
        (&admin, "not_an_operator", "an admin without a person"),
        (
            &stranger,
            "not_assigned",
            "an operator not assigned to the instance",
        ),
        (&billing, "scope_missing", "a billing member"),
    ] {
        expect_code(
            &api.post(&approve_path, Req::as_(who).idem().json(json!({})))
                .await?,
            StatusCode::FORBIDDEN,
            code,
            &format!("{what} (control)"),
        )?;
    }
    // Another operator's live claim holds the item.
    expect(
        &api.post(
            &format!("/v1/provider/agency-a/console/queue/{other_item}/claim"),
            Req::as_(&stranger),
        )
        .await?,
        StatusCode::OK,
        "a claim",
    )?;
    expect_code(
        &api.post(&approve_path, Req::as_(&owner_a).idem().json(json!({})))
            .await?,
        StatusCode::CONFLICT,
        "invalid_state",
        "another operator's claim",
    )?;
    // An automated agent's buyer approval behind a console item is the customer's.
    let auto_approval = pending(
        &api,
        Some(auto_inst),
        solo,
        "action",
        Some("branch.delete"),
        json!({ "action_id": "act-10" }),
        "buyer",
        false,
    )
    .await?;
    let auto_item = queue_item(&api, t.provider_a, auto_approval, solo).await?;
    expect_code(
        &api.post(
            &format!("/v1/provider/agency-a/console/queue/{auto_item}/approve"),
            Req::as_(&owner_a).idem().json(json!({})),
        )
        .await?,
        StatusCode::FORBIDDEN,
        "forbidden",
        "the operator never decides an automated agent's buyer approval (control)",
    )?;
    // The customer's decision closes the provider's console item.
    expect(
        &api.post(
            &decide(auto_approval),
            Req::as_(&buyer)
                .idem()
                .json(json!({ "decision": "approve" })),
        )
        .await?,
        StatusCode::OK,
        "the customer decides it",
    )?;
    let closed: String = sqlx::query_scalar(
        "SELECT state || '/' || resolution FROM needs_a_look_items WHERE id = $1",
    )
    .bind(auto_item)
    .fetch_one(&api.sys)
    .await?;
    ensure!(closed == "resolved/approved", "the item closed: {closed}");
    // The operator's refusal of an operated deploy withdraws it before it reaches the customer.
    let deploy2 = pending(
        &api,
        Some(op_inst),
        team,
        "action",
        Some("deploy.production"),
        json!({ "action_id": "act-11", "env": "production" }),
        "buyer",
        false,
    )
    .await?;
    let deploy2_item = queue_item(&api, t.provider_a, deploy2, team).await?;
    expect(
        &api.post(
            &format!("/v1/provider/agency-a/console/queue/{deploy2_item}/reject"),
            Req::as_(&owner_a).json(json!({ "reason": "Not on a Friday" })),
        )
        .await?,
        StatusCode::OK,
        "the operator refuses the deploy",
    )?;
    ensure!(
        state_of(&api, deploy2).await? == "withdrawn",
        "withdrawn before the customer saw it"
    );
    let audit: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM audit_events WHERE target_kind = 'approval' AND action IN \
           ('approval.decided','approval.forwarded_to_client','approval.expired')",
    )
    .fetch_one(&api.sys)
    .await?;
    ensure!(audit >= 10, "every decision is audited: {audit}");

    // ── coverage ──────────────────────────────────────────────────────────────────────────────────
    let mine = |o: &ever_ops_integration_tests::contract::Operation| {
        o.template.contains("/approvals")
            || o.template.contains("/console/queue")
            || o.template.ends_with("/send-plan")
    };
    let uncovered = api.contract.uncovered_where(mine);
    ensure!(
        uncovered.is_empty(),
        "approval operations never exercised: {uncovered:?}"
    );
    api.world.db.drop_database().await?;
    Ok(())
}
