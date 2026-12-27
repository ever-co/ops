// SPDX-License-Identifier: Apache-2.0
//! `ever-now-fake` completeness (testing-strategy §2.2): what Ever Now sends Ever Ops once a
//! linked profile sells, over real HTTP in both directions —
//!
//! - a purchase in the console emits **`time.slot_won`** in Ever Now's real shape (its schema v2: the buyer is
//!   an account id, no handle and no e-mail at the sale), signed (Standard Webhooks) and verifiable with the
//!   secret the workspace API handed out once; the read-back names the buyer once the payment is captured;
//! - **usage reports** go through Ever Ops's client (`ever-ops-plugin-evernow`, the contract's
//!   `SellerWorkspace::post_usage_report`): idempotent per slot, day and revision; a correction is a new
//!   revision; a correction down and back up settles nothing twice (the day's high-water mark); a stale or
//!   conflicting revision, revision 0, a report beyond the minute pool, an unknown slot and another
//!   workspace's slot are all refused (never retried as is);
//! - the **read APIs** show the slot, its pool and the settlement per accepted report; `?since`
//!   compares instants;
//! - a **payout** pays the unpaid settlement lines and emits **`payout.paid`** with them;
//! - a **trial** settles its $9 fee once, in full; its minutes settle nothing;
//! - controls: a credential without `usage.write` is refused; another workspace sees none of it.

use std::sync::{Arc, Mutex};

use anyhow::{Context, Result, ensure};
use axum::body::Bytes;
use axum::http::HeaderMap;
use ever_ops_evernow_api::{
    EverNowError, NewAccount, NewWebhook, SellerWorkspace, SellerWorkspaceApi, UsageReport, webhook,
};
use ever_ops_plugin_evernow::EverNowHttp;
use ever_ops_plugin_evernow_fake::server::{FakeEverNow, SCOPES};
use serde_json::{Value, json};

type Inbox = Arc<Mutex<Vec<(HeaderMap, Bytes)>>>;

async fn receiver() -> Result<(String, Inbox)> {
    let inbox: Inbox = Arc::default();
    let sink = inbox.clone();
    let app = axum::Router::new().route(
        "/hook",
        axum::routing::post(move |h: HeaderMap, b: Bytes| {
            let sink = sink.clone();
            async move {
                if let Ok(mut v) = sink.lock() {
                    v.push((h, b));
                }
                axum::http::StatusCode::NO_CONTENT
            }
        }),
    );
    let probe = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let url = format!("http://{}/hook", probe.local_addr()?);
    tokio::spawn(async move {
        let _ = axum::serve(probe, app).await;
    });
    Ok((url, inbox))
}

/// The newest delivery of `kind`, its signature checked with `secret` (waits up to 10 s).
async fn delivered(inbox: &Inbox, kind: &str, secret: &str) -> Result<Value> {
    for _ in 0..100 {
        let found = inbox.lock().ok().and_then(|v| {
            v.iter().rev().find_map(|(h, b)| {
                let event: Value = serde_json::from_slice(b).ok()?;
                (event["type"] == kind).then(|| (h.clone(), b.clone(), event))
            })
        });
        if let Some((h, b, event)) = found {
            let header = |n: &str| h.get(n).and_then(|v| v.to_str().ok());
            webhook::verify(
                secret,
                header("webhook-id"),
                header("webhook-timestamp"),
                header("webhook-signature"),
                &b,
                time::OffsetDateTime::now_utc().unix_timestamp(),
            )
            .map_err(|e| anyhow::anyhow!("{kind}: the signature does not verify: {e:?}"))?;
            return Ok(event);
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    anyhow::bail!("no {kind} delivery")
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn purchases_usage_reports_settlements_and_payouts_over_http() -> Result<()> {
    let probe = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let base = format!("http://{}", probe.local_addr()?);
    let fake = FakeEverNow::new(&base);
    let router = fake.router();
    tokio::spawn(async move {
        let _ = axum::serve(probe, router).await;
    });
    let http = reqwest::Client::new();
    let (ws, credential) = fake.open_workspace("Sample Agency", "seller_of_record", &SCOPES);
    let (_, other) = fake.open_workspace("Northwind", "seller_of_record", &SCOPES);
    let (_, no_usage) =
        fake.open_workspace("No usage scope", "seller_of_record", &["accounts.write"]);
    let client = EverNowHttp::new(&base, &credential).map_err(|e| anyhow::anyhow!("{e}"))?;
    let (hook_url, inbox) = receiver().await?;
    let hook = client
        .register_webhook(&NewWebhook {
            url: hook_url,
            event_types: Vec::new(),
        })
        .await
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    let secret = hook.secret.context("the webhook secret, once")?;
    let account = client
        .create_account(&NewAccount {
            handle: "jolt-crane".to_owned(),
            kind: "agent".to_owned(),
            display_name: "Jolt Crane".to_owned(),
            idempotency_key: "sales-jolt".to_owned(),
        })
        .await
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    // no price yet: nothing can be bought (prices are entered in the console only)
    let early = http
        .post(format!("{base}/_console/purchases"))
        .json(&json!({ "handle": "jolt-crane", "hours": 2 }))
        .send()
        .await?;
    ensure!(
        early.status() == 409,
        "a sale before any price: {}",
        early.status()
    );
    let priced = http
        .put(format!("{base}/_console/accounts/jolt-crane/listing"))
        .json(&json!({ "price_minor": 2900, "currency": "USD" }))
        .send()
        .await?;
    ensure!(
        priced.status().is_success(),
        "console price: {}",
        priced.status()
    );

    // ── a buyer wins a slot: time.slot_won, signed ────────────────────────────────────────────────
    let sold: Value = http
        .post(format!("{base}/_console/purchases"))
        .json(&json!({ "handle": "jolt-crane", "hours": 2, "buyer_email": "buyer@example.test" }))
        .send()
        .await?
        .json()
        .await?;
    let slot_id = sold["slot_id"].as_str().context("slot id")?.to_owned();
    let won = delivered(&inbox, "time.slot_won", &secret).await?;
    ensure!(
        won["data"]["slot_id"] == slot_id.as_str()
            && won["data"]["block_hours"] == 2.0
            && won["data"]["price"]["amount_minor"] == 5800
            && won["data"]["price"]["seller_fee_minor"].is_null()
            && won["data"]["seller"] == account.handle.as_str()
            && won["data"].get("buyer_email").is_none()
            && won["data"]["buyer"].is_string()
            && won["data"]["buyer_handle"].is_null(),
        "time.slot_won: {won}"
    );
    ensure!(won["timestamp"].is_i64(), "unix seconds: {won}");
    // captured at once: the contact exchange follows, and the read-back then names the buyer
    let ready = delivered(&inbox, "slot.contact_exchange_ready", &secret).await?;
    ensure!(ready["data"]["slot_id"] == slot_id.as_str(), "{ready}");
    let read = client
        .slot(&slot_id)
        .await
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    ensure!(
        read.buyer_contact.as_ref().and_then(|c| c.email.as_deref()) == Some("buyer@example.test"),
        "the buyer's contact after the capture: {read:?}"
    );

    // ── usage reports through Ever Ops's client ─────────────────────────────────────────────────────
    let report = |day: &str, minutes: u32, revision: u32| UsageReport {
        slot_id: slot_id.clone(),
        day: day.to_owned(),
        minutes,
        revision,
    };
    let first = client
        .post_usage_report(report("2026-11-02", 90, 1))
        .await
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    ensure!(!first.duplicate, "first report");
    let again = client
        .post_usage_report(report("2026-11-02", 90, 1))
        .await
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    ensure!(
        again.duplicate && again.report_id == first.report_id,
        "idempotent re-post: {again:?}"
    );
    let corrected = client
        .post_usage_report(report("2026-11-02", 96, 2))
        .await
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    ensure!(!corrected.duplicate, "a correction is a new revision");
    // down and back up again: the day's high-water mark stays 96, so neither revision settles or draws more
    for (minutes, revision) in [(60, 3), (96, 4)] {
        let ack = client
            .post_usage_report(report("2026-11-02", minutes, revision))
            .await
            .map_err(|e| anyhow::anyhow!("{e}"))?;
        ensure!(!ack.duplicate, "revision {revision} is accepted");
    }
    // any accepted revision re-posted is a duplicate of itself; a different body under it is a conflict
    let replay = client
        .post_usage_report(report("2026-11-02", 96, 2))
        .await
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    ensure!(
        replay.duplicate && replay.report_id == corrected.report_id,
        "an earlier revision re-posted: {replay:?}"
    );
    let conflict = client.post_usage_report(report("2026-11-02", 50, 1)).await;
    ensure!(
        matches!(&conflict, Err(e) if e.code() == Some("revision_conflict")),
        "revision 1 with other minutes: {conflict:?}"
    );
    let zero = client.post_usage_report(report("2026-11-02", 96, 0)).await;
    ensure!(
        matches!(&zero, Err(EverNowError::Refused { status: 422, code, .. }) if code == "validation"),
        "revision 0: {zero:?}"
    );
    let too_much = client.post_usage_report(report("2026-11-03", 30, 1)).await;
    ensure!(
        matches!(too_much, Err(EverNowError::Rejected(_))),
        "96 + 30 minutes exceed the 120-minute pool: {too_much:?}"
    );
    // a later day, then a stale revision of it
    client
        .post_usage_report(report("2026-11-05", 4, 3))
        .await
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    let stale = client.post_usage_report(report("2026-11-05", 4, 2)).await;
    ensure!(
        matches!(&stale, Err(e) if e.code() == Some("stale_revision")),
        "revision 2 after revision 3: {stale:?}"
    );
    // an unknown slot, and this slot from another workspace's credential: Rejected
    let unknown = client
        .post_usage_report(UsageReport {
            slot_id: "slot_unknown".to_owned(),
            ..report("2026-11-05", 1, 1)
        })
        .await;
    ensure!(
        matches!(unknown, Err(EverNowError::Rejected(_))),
        "an unknown slot: {unknown:?}"
    );
    let theirs = EverNowHttp::new(&base, &other)
        .map_err(|e| anyhow::anyhow!("{e}"))?
        .post_usage_report(report("2026-11-05", 1, 4))
        .await;
    ensure!(
        matches!(theirs, Err(EverNowError::Rejected(_))),
        "another workspace reporting on this slot: {theirs:?}"
    );
    // control: a credential without usage.write is refused
    let denied = EverNowHttp::new(&base, &no_usage)
        .map_err(|e| anyhow::anyhow!("{e}"))?
        .post_usage_report(report("2026-11-04", 6, 1))
        .await;
    ensure!(
        matches!(&denied, Err(e) if e.code() == Some("missing_scope")),
        "no usage.write: {denied:?}"
    );

    // ── reads: the slot, its pool and the settlement per accepted report ──────────────────────────
    let slot: Value = http
        .get(format!("{base}/v1/seller-workspace/slots/{slot_id}"))
        .bearer_auth(&credential)
        .send()
        .await?
        .json()
        .await?;
    // 90 minutes ($43.50 at $29/h, $39.15 after the 10 % fee), 6 more ($2.61), nothing for 60 → 96, then 4
    // on another day ($1.74)
    ensure!(
        slot["used_minutes"] == 100
            && slot["settled_minor"] == 3915 + 261 + 174
            && slot["reports"].as_array().map(Vec::len) == Some(2)
            && slot["reports"][0]["revision"] == 4
            && slot["reports"][0]["minutes"] == 96,
        "slot: {slot}"
    );
    let foreign = http
        .get(format!("{base}/v1/seller-workspace/slots/{slot_id}"))
        .bearer_auth(&other)
        .send()
        .await?;
    ensure!(
        foreign.status() == 404,
        "another workspace never sees the slot: {}",
        foreign.status()
    );

    // ── the payout: payout.paid with its lines ────────────────────────────────────────────────────
    let paid: Value = http
        .post(format!("{base}/_console/payouts"))
        .json(&json!({ "workspace_id": ws }))
        .send()
        .await?
        .json()
        .await?;
    ensure!(
        paid["amount_minor"] == 4350 && paid["lines"].as_array().map(Vec::len) == Some(3),
        "payout: {paid}"
    );
    let event = delivered(&inbox, "payout.paid", &secret).await?;
    ensure!(
        event["data"]["payout_id"] == paid["payout_id"]
            && event["data"]["lines"][0]["slot_id"] == slot_id.as_str()
            && event["data"]["lines"][0]["kind"] == "usage",
        "payout.paid: {event}"
    );
    let listed: Value = http
        .get(format!("{base}/v1/seller-workspace/payouts"))
        .bearer_auth(&credential)
        .send()
        .await?
        .json()
        .await?;
    ensure!(
        listed["items"].as_array().map(Vec::len) == Some(1),
        "payouts: {listed}"
    );
    let nothing = http
        .post(format!("{base}/_console/payouts"))
        .json(&json!({ "workspace_id": ws }))
        .send()
        .await?;
    ensure!(
        nothing.status() == 409,
        "a second payout has nothing to pay: {}",
        nothing.status()
    );
    let nobody = http
        .post(format!("{base}/_console/payouts"))
        .json(&json!({ "workspace_id": "ws_unknown" }))
        .send()
        .await?;
    ensure!(
        nobody.status() == 404,
        "an unknown workspace: {}",
        nobody.status()
    );

    // ── a trial: the $9 fee settles once, in full; its minutes settle nothing ─────────────────────
    let trial: Value = http
        .post(format!("{base}/_console/purchases"))
        .json(&json!({ "handle": "jolt-crane", "hours": 4, "sale_type": "trial" }))
        .send()
        .await?
        .json()
        .await?;
    ensure!(
        trial["pool_minutes"] == 240
            && trial["price_paid_minor"] == 900
            && trial["settled_minor"] == 900,
        "trial: {trial}"
    );
    let trial_slot = trial["slot_id"].as_str().context("trial slot id")?;
    let used: Value = http
        .post(format!("{base}/v1/seller-workspace/usage-reports"))
        .bearer_auth(&credential)
        .json(&json!({ "slot_id": trial_slot, "day": "2026-11-06", "minutes": 30, "revision": 1 }))
        .send()
        .await?
        .json()
        .await?;
    ensure!(
        used["status"] == "accepted" && used["settlement"]["amount_minor"] == 0,
        "trial minutes: {used}"
    );
    let trial_paid: Value = http
        .post(format!("{base}/_console/payouts"))
        .json(&json!({ "workspace_id": ws }))
        .send()
        .await?
        .json()
        .await?;
    ensure!(
        trial_paid["amount_minor"] == 900
            && trial_paid["lines"].as_array().map(Vec::len) == Some(1)
            && trial_paid["lines"][0]["kind"] == "trial_fee"
            && trial_paid["lines"][0]["report_id"].is_null()
            && trial_paid["lines"][0]["minutes"].is_null(),
        "trial payout: {trial_paid}"
    );

    // ── ?since compares instants; a malformed one is refused ──────────────────────────────────────
    let since = |path: &str, since: &str| {
        // RFC 3339 instants in Z form: nothing to escape but `+`, which never appears here
        http.get(format!("{base}/v1/seller-workspace/{path}?since={since}"))
            .bearer_auth(&credential)
            .send()
    };
    let later: Value = since(
        "payouts",
        trial_paid["paid_at"].as_str().unwrap_or_default(),
    )
    .await?
    .json()
    .await?;
    ensure!(
        later["items"].as_array().map(Vec::len) == Some(1)
            && later["items"][0]["payout_id"] == trial_paid["payout_id"],
        "payouts since the trial payout: {later}"
    );
    let future: Value = since("slots", "2999-01-01T00:00:00Z").await?.json().await?;
    ensure!(
        future["items"].as_array().map(Vec::len) == Some(0),
        "slots since 2999: {future}"
    );
    let malformed = since("payouts", "yesterday").await?;
    ensure!(
        malformed.status() == 422,
        "a malformed since: {}",
        malformed.status()
    );
    Ok(())
}
