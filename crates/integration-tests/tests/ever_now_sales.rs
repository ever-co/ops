// SPDX-License-Identifier: Apache-2.0
#![allow(
    clippy::print_stderr,
    reason = "the suite prints its evidence: how long a sale takes to become an engagement"
)]
//! Purchases in (`docs/specs/now-sync-spec.md`): **a sale on Ever Now becomes a running engagement in
//! Ever Ops, and its buyer activates it** — against `ever-now-fake`, which emits Ever Now's real event shapes
//! (validated against the schemas copied from `ever-co/now`), over real HTTP both ways: the fake delivers signed
//! webhooks to Ever Ops's `hooks` role, the worker runs the jobs, Ever Ops's client reads the buyer's contact and
//! the events back.
//!
//! The full path, in order:
//!
//! - Sample Agency's roster imported, its seller workspace linked (the registered endpoint hears the sale events), a
//!   team and an agent listed on Ever Now, priced in Ever Now's console;
//! - a buyer buys two hours of the team → a `pending_claim` organization, a `draft` team engagement and a pool of
//!   120 minutes keyed by the slot id; **no price leaves Ever Ops, the seller fee is not invented**;
//! - nothing is mailed before the payment is captured; `slot.contact_exchange_ready` → the buyer's contact is
//!   read back and the activation e-mail goes out with a one-time link;
//! - the activation page's preview is public and names no price; the buyer signs in and redeems: the
//!   organization is theirs, and **they read the engagement and its hours through the customer API**; the link
//!   works once (the same person again: the same answer; anybody else: refused); an unknown token is `404`;
//! - `time.slot_started` → `active`; a second purchase of the same profile tops the engagement up;
//! - a second buyer's team slot starts while the team is at capacity → the engagement stays `draft` and the
//!   provider's queue says why;
//! - **out of order**: `started` and `contact_exchange_ready` before `slot_won`, and `cancelled` before
//!   `slot_won`, end in the same state as in order;
//! - **missed deliveries**: with the endpoint disabled the catch-up replays the workspace's events and the sale
//!   still becomes an engagement; a full replay from the beginning changes nothing;
//! - a cancelled sale revokes its pool and ends the engagement that never started; its link stops working;
//! - a sale of a profile this provider does not list is kept as `unmatched` and raised on the provider's queue;
//!   a profile Ever Ops does not operate is kept as `ignored`;
//! - an expired link answers `410`; staff issue a fresh one;
//! - controls: another provider's member reads none of it; a customer reads no sale.

use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, ensure};
use axum::http::StatusCode;
use ever_ops_domain_catalog::roster::{self, ImportOptions};
use ever_ops_evernow_api::SellerWorkspaceApi;
use ever_ops_integration_tests::api::{Answer, Api, Outbox, Req};
use ever_ops_plugin_evernow::EverNowHttp;
use ever_ops_plugin_evernow_fake::server::{FakeEverNow, SCOPES};
use serde_json::{Value, json};
use sqlx::Row as _;

const KEK: &str = "4b454b4b454b4b454b4b454b4b454b4b454b4b454b4b454b4b454b4b454b4b45";
const OWNER: &str = "rhea@sample-agency.example.test";
const BUYER: &str = "buyer@acme.example.test";
const DEADLINE: Duration = Duration::from_secs(60);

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

async fn within<F, Fut>(what: &str, mut check: F) -> Result<Duration>
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = Result<bool>>,
{
    let since = Instant::now();
    loop {
        if check().await? {
            return Ok(since.elapsed());
        }
        ensure!(
            since.elapsed() < DEADLINE,
            "{what}: not within {DEADLINE:?}"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

fn lock_for(slug: &str) -> Result<String> {
    let raw = std::fs::read(
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("fixtures/agents-registry/manifests/jolt-crane/agent.lock.json"),
    )?;
    let mut lock: Value = serde_json::from_slice(&raw)?;
    lock["manifest"]["agent"]["slug"] = json!(slug);
    lock["release"]["id"] = json!(format!("{slug}@0.1.0-rc.1"));
    Ok(serde_json::to_string_pretty(&lock)? + "\n")
}

/// Unix seconds, now.
fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(0))
}

/// The console stand-in of the fake.
struct Console {
    http: reqwest::Client,
    base: String,
}

impl Console {
    async fn buy(&self, body: Value) -> Result<String> {
        let res = self
            .http
            .post(format!("{}/_console/purchases", self.base))
            .json(&body)
            .send()
            .await?;
        ensure!(
            res.status() == 201,
            "purchase {body}: {} {}",
            res.status(),
            res.text().await?
        );
        let sold: Value = res.json().await?;
        sold["slot_id"]
            .as_str()
            .map(ToOwned::to_owned)
            .context("slot id")
    }

    async fn step(&self, slot: &str, step: &str, body: Option<Value>) -> Result<()> {
        let req = self
            .http
            .post(format!("{}/_console/slots/{slot}/{step}", self.base));
        let res = match body {
            Some(b) => req.json(&b).send().await?,
            None => req.send().await?,
        };
        ensure!(
            res.status() == 200,
            "{step} {slot}: {} {}",
            res.status(),
            res.text().await?
        );
        Ok(())
    }

    async fn price(&self, handle: &str, minor: i64) -> Result<()> {
        let res = self
            .http
            .put(format!("{}/_console/accounts/{handle}/listing", self.base))
            .json(&json!({ "price_minor": minor, "currency": "USD" }))
            .send()
            .await?;
        ensure!(
            res.status().is_success(),
            "price {handle}: {}",
            res.status()
        );
        Ok(())
    }
}

/// One sale as the provider reads it (`None` until Ever Ops has heard of the slot).
async fn sale(api: &Api, owner: &str, slot: &str) -> Result<Option<Value>> {
    let list = api
        .get("/v1/provider/sample-agency/ever-now/sales", Req::as_(owner))
        .await?;
    expect(&list, StatusCode::OK, "sales")?;
    Ok(list.json["items"]
        .as_array()
        .and_then(|a| a.iter().find(|s| s["slot_id"] == slot))
        .cloned())
}

async fn imported(api: &Api, owner: &str, slot: &str) -> Result<Value> {
    within(&format!("sale {slot} imported"), || async {
        Ok(sale(api, owner, slot)
            .await?
            .is_some_and(|s| s["state"] == "imported"))
    })
    .await?;
    sale(api, owner, slot).await?.context("the sale")
}

/// The activation link of the newest mail to `to` (`None` when none was sent).
fn activation_token(outbox: &Outbox, to: &str) -> Option<String> {
    let mails = outbox.0.lock().ok()?;
    let mail = mails.iter().rev().find(|m| m.to == to)?;
    mail.text
        .split("/activate/")
        .nth(1)
        .and_then(|rest| rest.split_whitespace().next())
        .map(ToOwned::to_owned)
}

fn mails_to(outbox: &Outbox, to: &str) -> usize {
    outbox
        .0
        .lock()
        .map(|m| m.iter().filter(|x| x.to == to).count())
        .unwrap_or_default()
}

/// Stores one event exactly as the `hooks` role stores a delivery (and queues its job).
async fn deliver_raw(
    sys: &sqlx::PgPool,
    provider: uuid::Uuid,
    workspace: &str,
    event: &Value,
) -> Result<()> {
    let mut tx = sys.begin().await?;
    let inbox: Option<i64> = sqlx::query_scalar(
        "INSERT INTO webhook_inbox (source, provider_id, source_event, event_type, reference, occurred_at, signature_ok, raw) \
         VALUES ('ever_now', $1, 'ever_now:' || $2 || ':' || $3, $4, 'test', now(), true, $5) \
         ON CONFLICT (source_event) DO NOTHING RETURNING id",
    )
    .bind(provider)
    .bind(workspace)
    .bind(event["id"].as_str().context("event id")?)
    .bind(event["type"].as_str().context("event type")?)
    .bind(event)
    .fetch_optional(&mut *tx)
    .await?;
    if let Some(id) = inbox {
        sqlx::query("INSERT INTO ops_job (kind, payload) VALUES ('ever_now.handle_event', jsonb_build_object('inbox', $1::bigint))")
            .bind(id)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    Ok(())
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn a_sale_on_ever_now_becomes_an_engagement_the_buyer_activates() -> Result<()> {
    // Ever Now (the fake) and Ever Ops's hooks role, both on real sockets
    let probe = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let now_url = format!("http://{}", probe.local_addr()?);
    let fake = FakeEverNow::new(&now_url);
    let now_router = fake.router();
    tokio::spawn(async move {
        let _ = axum::serve(probe, now_router).await;
    });
    let hooks_probe = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let hooks_url = format!("http://{}", hooks_probe.local_addr()?);
    let api = Api::with_env(&[
        ("EVER_OPS_FLAGS", "ever_now.seller_workspace"),
        ("EVER_OPS_EVER_NOW_URL", &now_url),
        ("EVER_OPS_CONNECTORS_KEK", KEK),
        ("EVER_OPS_HOOKS_URL", &hooks_url),
    ])
    .await?;
    let hooks_router = api.hooks.clone();
    tokio::spawn(async move {
        let _ = axum::serve(hooks_probe, hooks_router).await;
    });
    // the worker, as `ever-ops-server --roles worker` runs it; its mail is captured apart from the API's sign-in mail
    let activation_mail = Arc::new(Outbox::default());
    let jobs = Arc::new(ever_ops_worker::Jobs {
        evernow: Some(ever_ops_worker::jobs::EverNowJobs {
            mail: activation_mail.clone(),
            // the cursor follows every event at once here; the hold has its own part below
            cursor_hold: Duration::ZERO,
            ..ever_ops_worker::jobs::EverNowJobs::new(
                now_url.clone(),
                ever_ops_domain_catalog::evernow::EverNowSettings {
                    kek: ever_ops_auth::sealed::SealKey::parse(KEK)?,
                    instance_url: "http://localhost:3000".to_owned(),
                },
            )
        }),
        ..Default::default()
    });
    let (worker_sys, worker_jobs) = (api.sys.clone(), jobs.clone());
    tokio::spawn(async move {
        loop {
            let _ = ever_ops_worker::jobs::run_due(&worker_sys, &worker_jobs, 50).await;
            tokio::time::sleep(Duration::from_millis(150)).await;
        }
    });
    let console = Console {
        http: reqwest::Client::new(),
        base: now_url.clone(),
    };

    // ── Sample Agency: roster, releases, the seller workspace, a team and an agent on Ever Now ────────
    ever_ops_db::seeds::apply(
        &api.sys,
        ever_ops_db::seeds::SeedSet::Platform,
        &ever_ops_db::seeds::SeedOptions::default(),
    )
    .await?;
    let releases = roster::read_registry_dir(
        &std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("fixtures/agents-registry"),
    )?;
    let sample_agency = roster::parse(include_str!("../../cli/rosters/sample-agency.toml"))?;
    roster::import(
        &api.sys,
        &sample_agency,
        &ImportOptions {
            owner_email: Some(OWNER.to_owned()),
            releases,
        },
        false,
    )
    .await?;
    let owner = api.sign_in(OWNER, "web").await?;
    api.second_factor(&owner, "/v1/provider/2fa").await?;
    let p = "/v1/provider/sample-agency";
    for slug in ["eider-dune", "lantern-quail", "dapple-otter"] {
        let r = api
            .post(
                &format!("{p}/releases"),
                Req::as_(&owner).idem().json(json!({ "git_tag": "v0.1.0-rc.1",
                    "git_sha": "d4e49a587aca6a4817073ec4d994dea31ce507ce", "lock": lock_for(slug)?, "set_current": true })),
            )
            .await?;
        expect(&r, StatusCode::CREATED, slug)?;
    }
    let (ws, credential) = fake.open_workspace("Sample Agency", "seller_of_record", &SCOPES);
    let linked = api
        .put(
            &format!("{p}/ever-now/workspace"),
            Req::as_(&owner).json(json!({ "workspace_ref": ws, "credential": credential })),
        )
        .await?;
    expect(&linked, StatusCode::OK, "link the workspace")?;
    for path in ["teams/jigsaw-squad", "agents/jolt-crane"] {
        let listed = api
            .post(
                &format!("{p}/ever-now/listings/{path}"),
                Req::as_(&owner).idem(),
            )
            .await?;
        expect(&listed, StatusCode::ACCEPTED, path)?;
    }
    let pushed = |handle: &str| {
        fake.public_profile(handle)
            .is_some_and(|p| p["profile_version"].as_u64().is_some_and(|v| v > 0))
    };
    within("accounts created and facts pushed", || async {
        Ok(pushed("jigsaw-squad") && pushed("jolt-crane"))
    })
    .await?;
    console.price("jigsaw-squad", 8900).await?;
    console.price("jolt-crane", 2900).await?;
    let provider: uuid::Uuid =
        sqlx::query_scalar("SELECT id FROM providers WHERE slug = 'sample-agency'")
            .fetch_one(&api.sys)
            .await?;

    // ── a buyer buys two hours of the team: organization, engagement, hours ─────────────────────
    let bought_at = Instant::now();
    let first = console
        .buy(json!({ "handle": "jigsaw-squad", "hours": 2, "buyer": "01BUYERACME", "buyer_handle": "acme",
            "buyer_email": BUYER, "capture": false }))
        .await?;
    let s = imported(&api, &owner, &first).await?;
    eprintln!(
        "ever-now: a sale became an engagement {:?} after the purchase",
        bought_at.elapsed()
    );
    let engagement: uuid::Uuid = s["engagement_id"]
        .as_str()
        .context("engagement id")?
        .parse()?;
    ensure!(
        s["minutes"] == 120 && s["seller_handle"] == "jigsaw-squad" && s["sale_type"] == "buy_now",
        "{s}"
    );
    ensure!(
        !s.to_string().contains("17800") && s.get("gross_minor").is_none(),
        "a sale read carries no price: {s}"
    );
    let row = sqlx::query(
        "SELECT e.state::text AS state, e.kind::text AS kind, e.channel::text AS channel, e.external_ref, \
                e.external_buyer_ref, e.team_billing_mode::text AS mode, o.status, o.created_via, o.ever_now_buyer_ref, \
                p.minutes_total, p.minutes_remaining, p.status::text AS pool_status, p.gross_minor, p.channel_fee_minor, \
                p.net_minor, p.ever_now_slot_id, p.first_purchase \
         FROM engagements e JOIN organizations o ON o.id = e.org_id JOIN entitlement_pools p ON p.engagement_id = e.id \
         WHERE e.id = $1",
    )
    .bind(engagement)
    .fetch_one(&api.sys)
    .await?;
    ensure!(
        row.try_get::<String, _>("state")? == "draft"
            && row.try_get::<String, _>("kind")? == "team"
            && row.try_get::<String, _>("channel")? == "ever_now"
            && row.try_get::<Option<String>, _>("mode")?.as_deref() == Some("team_rate")
            && row.try_get::<Option<String>, _>("external_ref")?.as_deref() == Some(first.as_str())
            && row
                .try_get::<Option<String>, _>("external_buyer_ref")?
                .as_deref()
                == Some("01BUYERACME"),
        "the engagement of a first purchase"
    );
    ensure!(
        row.try_get::<String, _>("status")? == "pending_claim"
            && row
                .try_get::<Option<String>, _>("ever_now_buyer_ref")?
                .as_deref()
                == Some("01BUYERACME"),
        "the buyer's placeholder organization"
    );
    ensure!(
        row.try_get::<Option<i32>, _>("minutes_total")? == Some(120)
            && row.try_get::<Option<i32>, _>("minutes_remaining")? == Some(120)
            && row.try_get::<String, _>("pool_status")? == "active"
            && row
                .try_get::<Option<String>, _>("ever_now_slot_id")?
                .as_deref()
                == Some(first.as_str())
            && row.try_get::<Option<bool>, _>("first_purchase")? == Some(true),
        "the purchased hours, keyed by the slot"
    );
    ensure!(
        row.try_get::<Option<i64>, _>("gross_minor")? == Some(17_800)
            && row
                .try_get::<Option<i64>, _>("channel_fee_minor")?
                .is_none()
            && row.try_get::<Option<i64>, _>("net_minor")?.is_none(),
        "the pool mirrors what Ever Now reported: the gross, and no invented fee"
    );
    // not captured yet: nobody is mailed, and staff cannot hand out more than the sale allows
    tokio::time::sleep(Duration::from_millis(600)).await;
    ensure!(
        mails_to(&activation_mail, BUYER) == 0,
        "no activation mail before the payment is captured"
    );

    // ── the payment is captured: the buyer is named, the activation e-mail goes out ──────────────
    console.step(&first, "capture", None).await?;
    within("the activation e-mail", || async {
        Ok(activation_token(&activation_mail, BUYER).is_some())
    })
    .await?;
    let token = activation_token(&activation_mail, BUYER).context("token")?;
    ensure!(token.starts_with("ops_act_"), "{token}");
    {
        let mails = activation_mail
            .0
            .lock()
            .map_err(|e| anyhow::anyhow!("{e}"))?;
        let mail = mails.last().context("mail")?;
        ensure!(
            mail.subject.contains("Jigsaw Squad") && mail.subject.contains("Sample Agency"),
            "{}",
            mail.subject
        );
        ensure!(
            mail.text
                .contains("http://localhost:3000/activate/ops_act_")
                && !mail.text.contains("178")
                && !mail.text.contains('$'),
            "the mail carries the link and no price: {}",
            mail.text
        );
    }
    let stored: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM handoff_tokens WHERE kind = 'ever_now_activation' AND external_ref = $1",
    )
    .bind(&first)
    .fetch_one(&api.sys)
    .await?;
    ensure!(stored == 1, "one token per sale: {stored}");
    let name: String = sqlx::query_scalar(
        "SELECT name FROM organizations WHERE ever_now_buyer_ref = '01BUYERACME'",
    )
    .fetch_one(&api.sys)
    .await?;
    ensure!(
        name == "acme",
        "the placeholder takes the buyer's handle: {name}"
    );

    // ── the activation page: a public preview, then the redemption ───────────────────────────────
    let preview = api
        .get(&format!("/v1/activate/{token}"), Req::anonymous())
        .await?;
    expect(&preview, StatusCode::OK, "preview")?;
    ensure!(
        preview.json["state"] == "ready"
            && preview.json["provider"]["name"] == "Sample Agency"
            && preview.json["profile"] == "Jigsaw Squad"
            && preview.json["kind"] == "team"
            && preview.json["minutes"] == 120
            && preview.json["email_hint"] == "b***@acme.example.test",
        "{}",
        preview.json
    );
    ensure!(
        !preview.json.to_string().contains("17800") && !preview.json.to_string().contains(BUYER),
        "the preview names no price and no address: {}",
        preview.json
    );
    expect_code(
        &api.get("/v1/activate/ops_act_nope", Req::anonymous())
            .await?,
        StatusCode::NOT_FOUND,
        "handoff_invalid",
        "an unknown token",
    )?;
    expect(
        &api.post(&format!("/v1/activate/{token}/redeem"), Req::anonymous())
            .await?,
        StatusCode::UNAUTHORIZED,
        "redeem without a session",
    )?;
    let buyer = api.sign_in(BUYER, "web").await?;
    // before the redemption the buyer reads nothing
    expect(
        &api.get(
            &format!("/v1/client/engagements/{engagement}"),
            Req::as_(&buyer),
        )
        .await?,
        StatusCode::NOT_FOUND,
        "the engagement before activation",
    )?;
    let redeemed = api
        .post(&format!("/v1/activate/{token}/redeem"), Req::as_(&buyer))
        .await?;
    expect(&redeemed, StatusCode::OK, "redeem")?;
    ensure!(
        redeemed.json["engagement_id"] == engagement.to_string()
            && redeemed.json["next"] == format!("/engagements/{engagement}/overview")
            && redeemed.json["first_time"] == true,
        "{}",
        redeemed.json
    );
    let org = redeemed.json["org_id"]
        .as_str()
        .context("org id")?
        .to_owned();
    let again = api
        .post(&format!("/v1/activate/{token}/redeem"), Req::as_(&buyer))
        .await?;
    expect(&again, StatusCode::OK, "the same person again")?;
    ensure!(again.json["first_time"] == false, "{}", again.json);
    let thief = api.sign_in("thief@elsewhere.example", "web").await?;
    let stolen = api
        .post(&format!("/v1/activate/{token}/redeem"), Req::as_(&thief))
        .await?;
    expect_code(
        &stolen,
        StatusCode::CONFLICT,
        "invalid_state",
        "somebody else",
    )?;
    ensure!(stolen.json["state"] == "redeemed", "{}", stolen.json);
    let after = api
        .get(&format!("/v1/activate/{token}"), Req::anonymous())
        .await?;
    ensure!(after.json["state"] == "redeemed", "{}", after.json);

    // ── the client reads its engagement and its hours ────────────────────────────────────────────
    let orgs = api.get("/v1/client/orgs", Req::as_(&buyer)).await?;
    ensure!(
        orgs.json["items"]
            .as_array()
            .is_some_and(|a| a.iter().any(|o| o["id"] == org.as_str())),
        "the organization is the buyer's: {}",
        orgs.json
    );
    let read = api
        .get(
            &format!("/v1/client/engagements/{engagement}"),
            Req::as_(&buyer),
        )
        .await?;
    expect(&read, StatusCode::OK, "the client reads the engagement")?;
    ensure!(
        read.json["state"] == "draft"
            && read.json["channel"] == "ever_now"
            && read.json["kind"] == "team"
            && read.json["provider"]["name"] == "Sample Agency"
            && read.json["team"]["slug"] == "jigsaw-squad"
            && read.json["ever_now"]["handle"] == "jigsaw-squad",
        "{}",
        read.json
    );
    let balance = api
        .get(
            &format!("/v1/client/engagements/{engagement}/balance"),
            Req::as_(&buyer),
        )
        .await?;
    expect(&balance, StatusCode::OK, "the client reads the hours")?;
    ensure!(
        balance.json["purchased_min"] == 120
            && balance.json["remaining_min"] == 120
            && balance.json["used_min"] == 0
            && balance.json["buy_more_url"]
                .as_str()
                .is_some_and(|u| u.ends_with("/@jigsaw-squad")),
        "{}",
        balance.json
    );
    // a thief's session reads none of it; a customer reads no sale
    expect(
        &api.get(
            &format!("/v1/client/engagements/{engagement}"),
            Req::as_(&thief),
        )
        .await?,
        StatusCode::NOT_FOUND,
        "another person",
    )?;
    expect_code(
        &api.get(&format!("{p}/ever-now/sales"), Req::as_(&buyer))
            .await?,
        StatusCode::FORBIDDEN,
        "not_provider_member",
        "a customer reads no sale",
    )?;

    // ── the slot starts; a second purchase tops the engagement up ────────────────────────────────
    console.step(&first, "start", None).await?;
    within("the engagement runs", || async {
        let e = api
            .get(
                &format!("/v1/client/engagements/{engagement}"),
                Req::as_(&buyer),
            )
            .await?;
        Ok(e.json["state"] == "active")
    })
    .await?;
    let more = console
        .buy(json!({ "handle": "jigsaw-squad", "hours": 3, "buyer": "01BUYERACME", "buyer_handle": "acme",
            "buyer_email": BUYER, "engagement_ref": engagement.to_string() }))
        .await?;
    let topped = imported(&api, &owner, &more).await?;
    ensure!(
        topped["engagement_id"] == engagement.to_string(),
        "more hours go to the same engagement: {topped}"
    );
    let balance = api
        .get(
            &format!("/v1/client/engagements/{engagement}/balance"),
            Req::as_(&buyer),
        )
        .await?;
    ensure!(
        balance.json["purchased_min"] == 300
            && balance.json["pools"].as_array().map(Vec::len) == Some(2),
        "{}",
        balance.json
    );
    console.step(&first, "end", None).await?;
    within("the window closed", || async {
        Ok(sale(&api, &owner, &first)
            .await?
            .is_some_and(|s| s["ended_at"].is_string()))
    })
    .await?;
    let still: Value = api
        .get(
            &format!("/v1/client/engagements/{engagement}/balance"),
            Req::as_(&buyer),
        )
        .await?
        .json;
    ensure!(
        still["remaining_min"] == 300,
        "Ever Now's window closing takes no hours away: {still}"
    );
    tokio::time::sleep(Duration::from_millis(500)).await;
    ensure!(
        mails_to(&activation_mail, BUYER) == 1,
        "an activated buyer gets no second activation mail"
    );
    let orgs: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM organizations WHERE ever_now_buyer_ref IS NOT NULL",
    )
    .fetch_one(&api.sys)
    .await?;
    ensure!(orgs == 1, "one organization per buyer: {orgs}");

    // ── a second buyer's team slot starts while the team is at capacity ──────────────────────────
    let second = console
        .buy(json!({ "handle": "jigsaw-squad", "hours": 1, "buyer": "01BUYERGLOBEX", "buyer_email": "cto@globex.example.test" }))
        .await?;
    let other = imported(&api, &owner, &second).await?;
    ensure!(
        other["engagement_id"] != engagement.to_string(),
        "another buyer, another engagement: {other}"
    );
    console.step(&second, "start", None).await?;
    let queue_has = |kind: &'static str| {
        let (api, owner) = (&api, &owner);
        async move {
            let q = api
                .get(&format!("{p}/console/queue"), Req::as_(owner))
                .await?;
            expect(&q, StatusCode::OK, "queue")?;
            Ok::<bool, anyhow::Error>(
                q.json["items"]
                    .as_array()
                    .is_some_and(|a| a.iter().any(|i| i["kind"] == kind)),
            )
        }
    };
    within("the provider is told the team is at capacity", || {
        queue_has("ever-now-team-at-capacity")
    })
    .await?;
    let state: String =
        sqlx::query_scalar("SELECT state::text FROM engagements WHERE external_ref = $1")
            .bind(&second)
            .fetch_one(&api.sys)
            .await?;
    ensure!(
        state == "draft",
        "a team at capacity does not start: {state}"
    );
    ensure!(
        queue_has("ever-now-new-buyer").await? && queue_has("ever-now-not-activated").await?,
        "the provider's queue names the new purchase and the buyer who has not activated"
    );

    // ── a stranger names somebody else's engagement in the checkout's `ref` ──────────────────────
    // Globex has bought and not activated: its organization is a placeholder anybody with its claim link owns.
    // `ref` is a checkout parameter the buyer chooses, so a purchase that names Globex's engagement must not
    // land on Globex's organization — the stranger would be mailed its claim link.
    let globex_engagement = other["engagement_id"]
        .as_str()
        .context("the second buyer's engagement")?
        .to_owned();
    let sneaky = console
        .buy(json!({ "handle": "jigsaw-squad", "hours": 1, "buyer": "01STRANGER",
            "buyer_email": "stranger@elsewhere.example.test", "engagement_ref": globex_engagement }))
        .await?;
    let landed = imported(&api, &owner, &sneaky).await?;
    ensure!(
        landed["engagement_id"] != globex_engagement.as_str()
            && landed["engagement_id"] != engagement.to_string().as_str(),
        "a stranger's purchase lands on an engagement of its own: {landed}"
    );
    let (same_org, globex_pools, globex_claims): (bool, i64, i64) = sqlx::query_as(
        "SELECT (SELECT org_id FROM ever_now_sales WHERE slot_id = $1) = (SELECT org_id FROM engagements WHERE id = $2::uuid), \
                (SELECT count(*) FROM entitlement_pools WHERE engagement_id = $2::uuid), \
                (SELECT count(*) FROM handoff_tokens t JOIN engagements e ON e.org_id = t.org_id \
                  WHERE e.id = $2::uuid AND t.external_ref = $1)",
    )
    .bind(&sneaky)
    .bind(&globex_engagement)
    .fetch_one(&api.sys)
    .await?;
    ensure!(
        !same_org && globex_pools == 1 && globex_claims == 0,
        "the named engagement and its organization are untouched: same org {same_org}, {globex_pools} pool(s), \
         {globex_claims} claim link(s) of that sale"
    );
    within("the stranger's own activation mail", || async {
        Ok(mails_to(&activation_mail, "stranger@elsewhere.example.test") == 1)
    })
    .await?;

    // ── from here deliveries are missed: the endpoint is disabled on Ever Now ────────────────────
    let client = EverNowHttp::new(&now_url, &credential).map_err(|e| anyhow::anyhow!("{e}"))?;
    let hook: String =
        sqlx::query_scalar("SELECT ever_now_webhook_id FROM providers WHERE id = $1")
            .bind(provider)
            .fetch_one(&api.sys)
            .await?;
    client
        .disable_webhook(&hook)
        .await
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    // the catch-up first: everything so far was delivered, so nothing is new and the cursor is at the end
    let (read, new) = ever_ops_worker::jobs::catch_up_ever_now(&api.sys, &jobs).await;
    ensure!(
        read > 0 && new == 0,
        "the first catch-up reads what was delivered and stores nothing twice: {read} read, {new} new"
    );
    let cursor: Option<String> = sqlx::query_scalar(
        "SELECT settings->>'events_after' FROM provider_integrations WHERE provider_id = $1 AND kind = 'ever_now'",
    )
    .bind(provider)
    .fetch_one(&api.sys)
    .await?;
    let cursor = cursor.context("the replay cursor")?;

    // out of order: `started` and `contact_exchange_ready` reach Ever Ops before `slot_won`
    let late = console
        .buy(json!({ "handle": "jolt-crane", "hours": 4, "buyer": "01BUYERLATE", "buyer_handle": "late-co", "buyer_email": "late@late.example.test" }))
        .await?;
    console.step(&late, "start", None).await?;
    let mut events = client
        .events(Some(&cursor), 200)
        .await
        .map_err(|e| anyhow::anyhow!("{e}"))?
        .events;
    ensure!(
        events.iter().map(|e| e.kind.as_str()).collect::<Vec<_>>()
            == [
                "time.slot_won",
                "slot.contact_exchange_ready",
                "time.slot_started"
            ],
        "{events:?}"
    );
    events.reverse();
    for e in &events {
        deliver_raw(&api.sys, provider, &ws, &serde_json::to_value(e)?).await?;
    }
    let s = imported(&api, &owner, &late).await?;
    ensure!(
        s["started_at"].is_string() && s["captured_at"].is_string(),
        "{s}"
    );
    let late_engagement = s["engagement_id"].as_str().context("id")?.to_owned();
    let late_name: String = sqlx::query_scalar(
        "SELECT name FROM organizations WHERE ever_now_buyer_ref = '01BUYERLATE'",
    )
    .fetch_one(&api.sys)
    .await?;
    ensure!(
        late_name == "late-co",
        "a buyer named before the sale was heard of still names the placeholder: {late_name}"
    );
    within(
        "facts that arrived early are applied with the sale",
        || async {
            let state: String =
                sqlx::query_scalar("SELECT state::text FROM engagements WHERE id = $1::uuid")
                    .bind(&late_engagement)
                    .fetch_one(&api.sys)
                    .await?;
            Ok(state == "active"
                && activation_token(&activation_mail, "late@late.example.test").is_some())
        },
    )
    .await?;

    // out of order: `cancelled` before `slot_won` (the capture was declined)
    let after_late = client
        .events(Some(&cursor), 200)
        .await
        .map_err(|e| anyhow::anyhow!("{e}"))?
        .next_after
        .context("cursor")?;
    let declined = console
        .buy(json!({ "handle": "jolt-crane", "hours": 1, "buyer": "01BUYERDECLINED", "capture": false }))
        .await?;
    console
        .step(
            &declined,
            "cancel",
            Some(json!({ "why": "capture_declined" })),
        )
        .await?;
    let mut events = client
        .events(Some(&after_late), 200)
        .await
        .map_err(|e| anyhow::anyhow!("{e}"))?
        .events;
    events.reverse();
    ensure!(events[0].kind == "time.slot_cancelled", "{events:?}");
    for e in &events {
        deliver_raw(&api.sys, provider, &ws, &serde_json::to_value(e)?).await?;
    }
    let s = imported(&api, &owner, &declined).await?;
    ensure!(
        s["cancel_reason"] == "capture_declined" && s["cancelled_at"].is_string(),
        "{s}"
    );
    let row = sqlx::query(
        "SELECT e.state::text AS state, p.status::text AS pool_status, p.minutes_remaining, p.minutes_revoked \
         FROM engagements e JOIN entitlement_pools p ON p.engagement_id = e.id WHERE e.external_ref = $1",
    )
    .bind(&declined)
    .fetch_one(&api.sys)
    .await?;
    ensure!(
        row.try_get::<String, _>("state")? == "ended"
            && row.try_get::<String, _>("pool_status")? == "revoked"
            && row.try_get::<Option<i32>, _>("minutes_remaining")? == Some(0)
            && row.try_get::<i32, _>("minutes_revoked")? == 60,
        "a sale cancelled before it was heard of: the pool revoked, the engagement ended"
    );

    // a missed delivery: the catch-up brings the sale in, and its cancellation after
    let missed = console
        .buy(json!({ "handle": "jolt-crane", "hours": 2, "buyer": "01BUYERMISSED", "buyer_email": "missed@missed.example.test" }))
        .await?;
    ensure!(
        sale(&api, &owner, &missed).await?.is_none(),
        "nothing was delivered"
    );
    let (_, new) = ever_ops_worker::jobs::catch_up_ever_now(&api.sys, &jobs).await;
    ensure!(
        new == 2,
        "the catch-up stores the missed sale and its capture: {new}"
    );
    let s = imported(&api, &owner, &missed).await?;
    let missed_engagement = s["engagement_id"].as_str().context("id")?.to_owned();
    within("the missed sale's activation e-mail", || async {
        Ok(activation_token(&activation_mail, "missed@missed.example.test").is_some())
    })
    .await?;
    let missed_token =
        activation_token(&activation_mail, "missed@missed.example.test").context("token")?;
    console.step(&missed, "cancel", None).await?;
    ever_ops_worker::jobs::catch_up_ever_now(&api.sys, &jobs).await;
    within("the cancellation is caught up", || async {
        let state: String =
            sqlx::query_scalar("SELECT state::text FROM engagements WHERE id = $1::uuid")
                .bind(&missed_engagement)
                .fetch_one(&api.sys)
                .await?;
        Ok(state == "ended")
    })
    .await?;
    let gone = api
        .get(&format!("/v1/activate/{missed_token}"), Req::anonymous())
        .await?;
    ensure!(gone.json["state"] == "cancelled", "{}", gone.json);
    let missed_buyer = api.sign_in("missed@missed.example.test", "web").await?;
    let refused = api
        .post(
            &format!("/v1/activate/{missed_token}/redeem"),
            Req::as_(&missed_buyer),
        )
        .await?;
    expect_code(
        &refused,
        StatusCode::CONFLICT,
        "invalid_state",
        "a cancelled purchase is not activated",
    )?;
    ensure!(refused.json["state"] == "cancelled", "{}", refused.json);

    // ── sales Ever Ops cannot place are kept and shown, never dropped ────────────────────────────
    let ghost = client
        .create_account(&ever_ops_evernow_api::NewAccount {
            handle: "ghost-team".to_owned(),
            kind: "team".to_owned(),
            display_name: "Ghost Team".to_owned(),
            idempotency_key: "ghost".to_owned(),
        })
        .await
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    client
        .put_profile(
            &ghost.id,
            &ever_ops_evernow_api::Profile {
                display_name: "Ghost Team".to_owned(),
                managed_by: Some("ever-ops".to_owned()),
                ever_ops_link: Some(ever_ops_evernow_api::EverOpsLink {
                    instance_url: "http://localhost:3000".to_owned(),
                    kind: "team".to_owned(),
                    reference: uuid::Uuid::now_v7().to_string(),
                    provider_ref: provider.to_string(),
                }),
                ..Default::default()
            },
        )
        .await
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    client
        .create_account(&ever_ops_evernow_api::NewAccount {
            handle: "side-gig".to_owned(),
            kind: "human".to_owned(),
            display_name: "Somebody's own time".to_owned(),
            idempotency_key: "side".to_owned(),
        })
        .await
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    console.price("ghost-team", 5000).await?;
    console.price("side-gig", 5000).await?;
    let unmatched = console
        .buy(json!({ "handle": "ghost-team", "buyer": "01BUYERGHOST" }))
        .await?;
    let ignored = console
        .buy(json!({ "handle": "side-gig", "buyer": "01BUYERSIDE" }))
        .await?;
    ever_ops_worker::jobs::catch_up_ever_now(&api.sys, &jobs).await;
    within("sales that match no profile are kept", || async {
        let a = sale(&api, &owner, &unmatched).await?;
        let b = sale(&api, &owner, &ignored).await?;
        Ok(a.is_some_and(|s| {
            s["state"] == "unmatched" && s["problem"].as_str().is_some_and(|p| !p.is_empty())
        }) && b.is_some_and(|s| s["state"] == "ignored"))
    })
    .await?;
    ensure!(
        queue_has("ever-now-sale-unmatched").await?,
        "an unmatched sale is on the provider's queue"
    );
    let only = api
        .get(
            &format!("{p}/ever-now/sales?state=unmatched"),
            Req::as_(&owner),
        )
        .await?;
    ensure!(
        only.json["items"].as_array().map(Vec::len) == Some(1),
        "{}",
        only.json
    );
    expect_code(
        &api.get(&format!("{p}/ever-now/sales?state=sold"), Req::as_(&owner))
            .await?,
        StatusCode::UNPROCESSABLE_ENTITY,
        "validation",
        "an unknown state",
    )?;

    // ── replays change nothing ───────────────────────────────────────────────────────────────────
    let counts = || async {
        let row = sqlx::query(
            "SELECT (SELECT count(*) FROM engagements WHERE channel = 'ever_now' AND provider_id = $1) AS engagements, \
                    (SELECT count(*) FROM entitlement_pools WHERE kind = 'ever_now_slot' AND provider_id = $1) AS pools, \
                    (SELECT coalesce(sum(minutes_remaining), 0) FROM entitlement_pools \
                      WHERE kind = 'ever_now_slot' AND provider_id = $1) AS minutes, \
                    (SELECT count(*) FROM organizations WHERE ever_now_buyer_ref IS NOT NULL) AS orgs, \
                    (SELECT count(*) FROM ever_now_sales WHERE provider_id = $1) AS sales, \
                    (SELECT count(*) FROM handoff_tokens WHERE kind = 'ever_now_activation' AND provider_id = $1) AS tokens",
        )
        .bind(provider)
        .fetch_one(&api.sys)
        .await?;
        Ok::<_, anyhow::Error>((
            row.try_get::<i64, _>("engagements")?,
            row.try_get::<i64, _>("pools")?,
            row.try_get::<i64, _>("minutes")?,
            row.try_get::<i64, _>("orgs")?,
            row.try_get::<i64, _>("sales")?,
            row.try_get::<i64, _>("tokens")?,
        ))
    };
    let before = counts().await?;
    ensure!(
        before.0 == 6 && before.1 == 7 && before.4 == 9,
        "6 engagements, 7 pools, 9 sales: {before:?}"
    );
    // the whole stream again, from the beginning
    sqlx::query(
        "UPDATE provider_integrations SET settings = settings - 'events_after' WHERE provider_id = $1 AND kind = 'ever_now'",
    )
    .bind(provider)
    .execute(&api.sys)
    .await?;
    let (read, new) = ever_ops_worker::jobs::catch_up_ever_now(&api.sys, &jobs).await;
    ensure!(
        read >= 20 && new == 0,
        "a full replay: {read} read, {new} new"
    );
    // the same sale under a new event id (not a redelivery: another event)
    let raw: Value = sqlx::query_scalar(
        "SELECT raw FROM webhook_inbox WHERE event_type = 'time.slot_won' AND raw->'data'->>'slot_id' = $1",
    )
    .bind(&first)
    .fetch_one(&api.sys)
    .await?;
    let mut twin = raw.clone();
    twin["id"] = json!("evt_twin_of_the_first_sale");
    deliver_raw(&api.sys, provider, &ws, &twin).await?;
    within("the twin is handled", || async {
        let left: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM webhook_inbox WHERE source = 'ever_now' AND acknowledged_at IS NULL",
        )
        .fetch_one(&api.sys)
        .await?;
        Ok(left == 0)
    })
    .await?;
    let outcome: Option<String> = sqlx::query_scalar(
        "SELECT last_error FROM webhook_inbox WHERE source_event LIKE '%evt_twin_of_the_first_sale'",
    )
    .fetch_one(&api.sys)
    .await?;
    ensure!(outcome.as_deref() == Some("duplicate"), "{outcome:?}");
    ensure!(
        counts().await? == before,
        "replays and a twin event change nothing: {:?} → {:?}",
        before,
        counts().await?
    );
    {
        // an item of the replay that is no readable envelope (a fractional timestamp) never wedges it: it is
        // raised once on the provider's queue, the cursor passes it, and the events after it still arrive
        let cursor = || async {
            let c: Option<String> = sqlx::query_scalar(
                "SELECT settings->>'events_after' FROM provider_integrations WHERE provider_id = $1 AND kind = 'ever_now'",
            )
            .bind(provider)
            .fetch_one(&api.sys)
            .await?;
            Ok::<_, anyhow::Error>(c)
        };
        let stray = fake
            .stray_event(
                &ws,
                json!({ "type": "time.slot_won", "timestamp": 1.5, "data": {} }),
            )
            .context("the stray event")?;
        for _ in 0..2 {
            let (read, new) = ever_ops_worker::jobs::catch_up_ever_now(&api.sys, &jobs).await;
            ensure!(
                new == 0,
                "an unreadable item stores nothing: {read} read, {new} new"
            );
        }
        ensure!(
            cursor().await?.as_deref() == Some(stray.as_str()),
            "the cursor passed the item it could not read"
        );
        let raised: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM needs_a_look_items WHERE provider_id = $1 AND kind = 'ever-now-event-unreadable' \
               AND dedupe_key = 'ever-now-event-unreadable:' || $2",
        )
        .bind(provider)
        .bind(&stray)
        .fetch_one(&api.sys)
        .await?;
        ensure!(raised == 1, "the provider is told once: {raised}");

        // the stored cursor trails events younger than the hold (Ever Now can commit an older id late): they
        // are read, and read again by the next pass, and stored once
        let base = now_url.clone();
        let connect = move |credential: &str| -> Result<
            Box<dyn SellerWorkspaceApi>,
            ever_ops_evernow_api::EverNowError,
        > { Ok(Box::new(EverNowHttp::new(&base, credential)?)) };
        let settings = ever_ops_domain_catalog::evernow::EverNowSettings {
            kek: ever_ops_auth::sealed::SealKey::parse(KEK)?,
            instance_url: "http://localhost:3000".to_owned(),
        };
        // (deliveries are off since the endpoint was disabled above: only the replay brings this sale in)
        let held = console
            .buy(
                json!({ "handle": "jolt-crane", "hours": 1, "buyer": "01BUYERHELD",
                "buyer_email": "held@held.example.test" }),
            )
            .await?;
        let before = cursor().await?;
        for pass in 0..2 {
            let done = ever_ops_domain_engagements::purchases::catch_up(
                &api.sys,
                &settings,
                &connect,
                provider,
                5,
                Duration::from_mins(1),
            )
            .await
            .map_err(|e| anyhow::anyhow!("{e:?}"))?;
            ensure!(
                done.read > 0 && (done.stored > 0) == (pass == 0),
                "pass {pass}: young events are read by every pass and stored by the first: {done:?}"
            );
        }
        ensure!(
            cursor().await? == before,
            "the stored cursor waits behind events younger than the hold"
        );
        imported(&api, &owner, &held).await?;
        let (_, new) = ever_ops_worker::jobs::catch_up_ever_now(&api.sys, &jobs).await;
        ensure!(
            new == 0 && cursor().await? != before,
            "without a hold the cursor follows at once"
        );
    }
    let parked: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM ops_job WHERE kind LIKE 'ever_now.%' AND parked_at IS NOT NULL",
    )
    .fetch_one(&api.sys)
    .await?;
    ensure!(parked == 0, "no Ever Now job was parked: {parked}");

    // ── an expired link; staff issue a fresh one ─────────────────────────────────────────────────
    let late_org: uuid::Uuid =
        sqlx::query_scalar("SELECT org_id FROM engagements WHERE id = $1::uuid")
            .bind(&late_engagement)
            .fetch_one(&api.sys)
            .await?;
    let old = ever_ops_auth::tokens::Token::new("ops_act_");
    sqlx::query(
        "INSERT INTO handoff_tokens (token_sha256, kind, provider_id, intent, org_id, engagement_id, external_ref, \
           created_at, expires_at) \
         VALUES ($1, 'ever_now_activation', $2, 'activate', $3, $4::uuid, $5, now() - interval '15 days', now() - interval '1 day')",
    )
    .bind(old.sha256.as_slice())
    .bind(provider)
    .bind(late_org)
    .bind(&late_engagement)
    .bind(&late)
    .execute(&api.sys)
    .await?;
    let expired = api
        .get(&format!("/v1/activate/{}", old.raw), Req::anonymous())
        .await?;
    ensure!(expired.json["state"] == "expired", "{}", expired.json);
    let late_buyer = api.sign_in("late@late.example.test", "web").await?;
    expect_code(
        &api.post(
            &format!("/v1/activate/{}/redeem", old.raw),
            Req::as_(&late_buyer),
        )
        .await?,
        StatusCode::GONE,
        "expired",
        "an expired link",
    )?;
    ensure!(
        queue_has("ever-now-activation-expired").await?,
        "the provider is told a buyer opened an expired link"
    );
    api.make_staff("ops@ever.example.test", &["platform.sync.run"])
        .await?;
    let staff = api.sign_in("ops@ever.example.test", "admin").await?;
    api.second_factor(&staff, "/v1/staff/2fa").await?;
    let all = api
        .get("/v1/staff/ever-now/sales?state=unmatched", Req::as_(&staff))
        .await?;
    expect(&all, StatusCode::OK, "staff read the unmatched sales")?;
    ensure!(
        all.json["items"]
            .as_array()
            .is_some_and(|a| a.iter().any(|s| s["slot_id"] == unmatched.as_str())
                && a.iter().all(|s| s["state"] == "unmatched")),
        "staff see every provider's unmatched sales, this one among them: {}",
        all.json
    );
    let issued = api
        .post(
            &format!("/v1/staff/ever-now/sales/{late}/activation-link"),
            Req::as_(&staff),
        )
        .await?;
    expect(&issued, StatusCode::OK, "staff issue a fresh link")?;
    let fresh = issued.json["activation_url"]
        .as_str()
        .and_then(|u| u.split("/activate/").nth(1))
        .context("the fresh token")?
        .to_owned();
    let done = api
        .post(
            &format!("/v1/activate/{fresh}/redeem"),
            Req::as_(&late_buyer),
        )
        .await?;
    expect(&done, StatusCode::OK, "the fresh link is redeemed")?;
    ensure!(
        done.json["engagement_id"] == late_engagement.as_str(),
        "{}",
        done.json
    );
    // the first mailed link of that sale died with the redemption of another: one claim per organization
    let first_mail =
        activation_token(&activation_mail, "late@late.example.test").context("token")?;
    let mate = api
        .post(
            &format!("/v1/activate/{first_mail}/redeem"),
            Req::as_(&thief),
        )
        .await?;
    expect_code(
        &mate,
        StatusCode::CONFLICT,
        "invalid_state",
        "a sibling link after the claim",
    )?;
    // …and for the owner it lands on the same engagement
    let same = api
        .post(
            &format!("/v1/activate/{first_mail}/redeem"),
            Req::as_(&late_buyer),
        )
        .await?;
    expect(&same, StatusCode::OK, "the owner's other link")?;
    ensure!(same.json["first_time"] == false, "{}", same.json);
    expect_code(
        &api.post(
            &format!("/v1/staff/ever-now/sales/{late}/activation-link"),
            Req::as_(&staff),
        )
        .await?,
        StatusCode::CONFLICT,
        "invalid_state",
        "nothing left to activate",
    )?;
    expect_code(
        &api.post(
            &format!("/v1/staff/ever-now/sales/{declined}/activation-link"),
            Req::as_(&staff),
        )
        .await?,
        StatusCode::CONFLICT,
        "invalid_state",
        "a cancelled sale gets no link",
    )?;

    // ── Ever Ops wrote no listing and no price anywhere ──────────────────────────────────────────
    ensure!(
        fake.write_log()
            .iter()
            .all(|w| w.source != "workspace_api" || !w.route.contains("listing")),
        "Ever Ops never writes a listing"
    );

    // ── coverage: the sales and the activation door were called and answered per contract ────────
    let uncovered = api.contract.uncovered_where(|o| {
        o.template.contains("/ever-now/sales") || o.template.starts_with("/v1/activate/")
    });
    ensure!(
        uncovered.is_empty(),
        "purchase operations never exercised: {uncovered:?}"
    );
    api.world.db.drop_database().await?;
    Ok(())
}

/// A workspace whose accounts Ever Now manages itself (its own roster import, the console): the accounts are
/// **adopted** — linked by handle = slug (a person by the handle of its Ever Now URL) without a write to Ever Now
/// — and a sale of one becomes an engagement. With the push off the worker claims no push job, so nothing is
/// written to Ever Now at all.
#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn accounts_ever_now_already_holds_are_adopted_and_their_sales_imported() -> Result<()> {
    use ever_ops_domain_catalog::evernow as link;
    let probe = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let now_url = format!("http://{}", probe.local_addr()?);
    let fake = FakeEverNow::new(&now_url);
    let now_router = fake.router();
    tokio::spawn(async move {
        let _ = axum::serve(probe, now_router).await;
    });
    let hooks_probe = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let hooks_url = format!("http://{}", hooks_probe.local_addr()?);
    let api = Api::with_env(&[
        ("EVER_OPS_FLAGS", "ever_now.seller_workspace"),
        ("EVER_OPS_EVER_NOW_URL", &now_url),
        ("EVER_OPS_CONNECTORS_KEK", KEK),
        ("EVER_OPS_HOOKS_URL", &hooks_url),
    ])
    .await?;
    let hooks_router = api.hooks.clone();
    tokio::spawn(async move {
        let _ = axum::serve(hooks_probe, hooks_router).await;
    });
    ever_ops_db::seeds::apply(
        &api.sys,
        ever_ops_db::seeds::SeedSet::Platform,
        &ever_ops_db::seeds::SeedOptions::default(),
    )
    .await?;
    let sample_agency = roster::parse(include_str!("../../cli/rosters/sample-agency.toml"))?;
    roster::import(
        &api.sys,
        &sample_agency,
        &ImportOptions {
            owner_email: Some(OWNER.to_owned()),
            releases: Vec::new(),
        },
        false,
    )
    .await?;
    let provider: uuid::Uuid =
        sqlx::query_scalar("SELECT id FROM providers WHERE slug = 'sample-agency'")
            .fetch_one(&api.sys)
            .await?;

    // Ever Now holds the accounts already: a team, an agent, a person whose handle is its slug, a person whose
    // handle is not (found by the short form of its Ever Now URL), one found by the old form of its URL (no
    // `@`, as older rows hold it) and one that is nobody's here
    sqlx::query("UPDATE people SET ever_now_url = 'https://ever.co/@yuna/' WHERE slug = 'yuna-v'")
        .execute(&api.sys)
        .await?;
    sqlx::query(
        "UPDATE people SET ever_now_url = 'https://now.ever.co/aino' WHERE slug = 'aino-t'",
    )
    .execute(&api.sys)
    .await?;
    let (ws, credential) = fake.open_workspace("Sample Agency", "own", &SCOPES);
    let client = EverNowHttp::new(&now_url, &credential).map_err(|e| anyhow::anyhow!("{e}"))?;
    for (handle, kind) in [
        ("lattice-pod", "team"),
        ("keel-vireo", "agent"),
        ("rhea-s", "human"),
        ("yuna", "human"),
        ("aino", "human"),
        ("somebody-else", "team"),
    ] {
        client
            .create_account(&ever_ops_evernow_api::NewAccount {
                handle: handle.to_owned(),
                kind: kind.to_owned(),
                display_name: handle.to_owned(),
                idempotency_key: format!("ever-now-roster-{handle}"),
            })
            .await
            .map_err(|e| anyhow::anyhow!("{e}"))?;
    }

    // the workspace is linked as `ever-ops-admin ever-now link-workspace` links it (no signed-in person)
    let settings = link::EverNowSettings {
        kek: ever_ops_auth::sealed::SealKey::parse(KEK)?,
        instance_url: "http://localhost:3000".to_owned(),
    };
    let input: link::LinkWorkspace =
        serde_json::from_value(json!({ "workspace_ref": ws, "credential": credential }))?;
    let scope = ever_ops_core::principal::TenantScope {
        org_ids: Vec::new(),
        provider_ids: vec![provider],
    };
    let link_it = || async {
        let plan = {
            let mut conn = api.sys.acquire().await?;
            link::link_plan(&mut conn, provider, &ws, None)
                .await
                .map_err(|e| anyhow::anyhow!("{e}"))?
        };
        let remote = link::link_remote(&client, plan, &hooks_url, &input)
            .await
            .map_err(|e| anyhow::anyhow!("{e}"))?;
        let mut tx = ever_ops_db::tenant_tx(&api.sys, &scope).await?;
        let (linked, _) = link::link_store(&mut tx, provider, None, &settings.kek, &input, remote)
            .await
            .map_err(|e| anyhow::anyhow!("{e}"))?;
        tx.commit().await?;
        Ok::<_, anyhow::Error>(linked)
    };
    let endpoint_url = format!("{hooks_url}/v1/webhooks/ever-now/{ws}");
    let live = || async {
        let all = client
            .webhooks()
            .await
            .map_err(|e| anyhow::anyhow!("{e}"))?;
        Ok::<_, anyhow::Error>(
            all.into_iter()
                .filter(|w| w.url == endpoint_url && w.live())
                .map(|w| w.id)
                .collect::<Vec<_>>(),
        )
    };
    let stored = || async {
        let id: Option<String> = sqlx::query_scalar(
            "SELECT settings->>'webhook_id' FROM provider_integrations WHERE provider_id = $1 AND kind = 'ever_now'",
        )
        .bind(provider)
        .fetch_one(&api.sys)
        .await?;
        id.context("the stored endpoint id")
    };
    // An earlier link registered the endpoint and never got the answer: Ever Now holds a live endpoint whose
    // signing secret Ever Ops does not have, and answers `endpoint_exists` to a new one. The link replaces it.
    let orphan = client
        .register_webhook(&ever_ops_evernow_api::NewWebhook::for_ever_ops(
            endpoint_url.clone(),
        ))
        .await
        .map_err(|e| anyhow::anyhow!("{e}"))?
        .id;
    let linked = link_it().await?;
    ensure!(
        linked.linked && linked.payee == "workspace_owner",
        "{linked:?}"
    );
    let first_endpoint = stored().await?;
    ensure!(
        first_endpoint != orphan && live().await? == [first_endpoint.clone()],
        "the orphan is disabled and one live endpoint is the stored one: {:?}",
        live().await?
    );
    // linking again while the endpoint is live reuses it
    link_it().await?;
    ensure!(
        stored().await? == first_endpoint && live().await? == [first_endpoint.clone()],
        "a second link registers nothing"
    );
    // Ever Now turned the endpoint off by itself (deliveries kept failing): a re-link is how that is repaired
    client
        .disable_webhook(&first_endpoint)
        .await
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    ensure!(live().await?.is_empty(), "the endpoint is off");
    link_it().await?;
    let repaired = stored().await?;
    ensure!(
        repaired != first_endpoint && live().await? == [repaired.clone()],
        "the re-link registered a live endpoint again"
    );
    let writes_before = fake.write_log().len();

    // adopt: by handle = slug, a person by its Ever Now URL; the stranger is left alone; twice changes nothing
    let base = now_url.clone();
    let connect = move |credential: &str| -> Result<
        Box<dyn SellerWorkspaceApi>,
        ever_ops_evernow_api::EverNowError,
    > { Ok(Box::new(EverNowHttp::new(&base, credential)?)) };
    let mut done = link::adopt(&api.sys, &settings, &connect, provider, &now_url)
        .await
        .map_err(|e| anyhow::anyhow!("{e:?}"))?;
    done.linked.sort();
    ensure!(
        done.linked == ["aino", "keel-vireo", "lattice-pod", "rhea-s", "yuna"]
            && done.unmatched == ["somebody-else"]
            && done.already.is_empty(),
        "{done:?}"
    );
    let again = link::adopt(&api.sys, &settings, &connect, provider, &now_url)
        .await
        .map_err(|e| anyhow::anyhow!("{e:?}"))?;
    ensure!(
        again.linked.is_empty() && again.already.len() == 5,
        "{again:?}"
    );
    let rows: Vec<(String, String, String, Option<String>)> = sqlx::query_as(
        "SELECT handle::text, subject_kind, sync_state, profile_url FROM ever_now_profile_links \
         WHERE provider_id = $1 ORDER BY handle",
    )
    .bind(provider)
    .fetch_all(&api.sys)
    .await?;
    ensure!(
        rows.iter()
            .map(|r| (r.0.as_str(), r.1.as_str()))
            .collect::<Vec<_>>()
            == [
                ("aino", "person"),
                ("keel-vireo", "agent"),
                ("lattice-pod", "team"),
                ("rhea-s", "person"),
                ("yuna", "person")
            ]
            && rows.iter().all(|r| r.2 == "active")
            && rows[2].3.as_deref() == Some(format!("{now_url}/@lattice-pod").as_str()),
        "{rows:?}"
    );
    let yuna: String = sqlx::query_scalar(
        "SELECT p.slug::text FROM ever_now_profile_links l JOIN people p ON p.id = l.subject_id \
         WHERE l.provider_id = $1 AND l.handle = 'yuna'",
    )
    .bind(provider)
    .fetch_one(&api.sys)
    .await?;
    ensure!(
        yuna == "yuna-v",
        "a person is found by its Ever Now URL: {yuna}"
    );
    let aino: String = sqlx::query_scalar(
        "SELECT p.slug::text FROM ever_now_profile_links l JOIN people p ON p.id = l.subject_id \
         WHERE l.provider_id = $1 AND l.handle = 'aino'",
    )
    .bind(provider)
    .fetch_one(&api.sys)
    .await?;
    ensure!(
        aino == "aino-t",
        "a person is found by the old form of its Ever Now URL: {aino}"
    );
    ensure!(
        fake.write_log().len() == writes_before,
        "adopting writes nothing to Ever Now"
    );

    // the worker with the push off: no push job is its to claim, the sale events are
    let activation_mail = Arc::new(Outbox::default());
    let jobs = ever_ops_worker::Jobs {
        evernow: Some(ever_ops_worker::jobs::EverNowJobs {
            mail: activation_mail.clone(),
            push: false,
            cursor_hold: Duration::ZERO,
            ..ever_ops_worker::jobs::EverNowJobs::new(now_url.clone(), settings.clone())
        }),
        ..Default::default()
    };
    ensure!(
        !jobs.kinds().contains(&link::JOB_SYNC) && jobs.kinds().contains(&link::JOB_EVENT),
        "{:?}",
        jobs.kinds()
    );

    // a sale of the adopted team becomes an engagement
    let console = Console {
        http: reqwest::Client::new(),
        base: now_url.clone(),
    };
    console.price("lattice-pod", 6900).await?;
    let slot = console
        .buy(json!({ "handle": "lattice-pod", "hours": 10, "buyer": "01ADOPTEDBUYER", "buyer_email": "cto@adopted.example.test" }))
        .await?;
    within("the adopted team's sale is imported and mailed", || async {
        ever_ops_worker::jobs::run_due(&api.sys, &jobs, 50).await?;
        let state: Option<String> =
            sqlx::query_scalar("SELECT state FROM ever_now_sales WHERE slot_id = $1")
                .bind(&slot)
                .fetch_optional(&api.sys)
                .await?;
        Ok(state.as_deref() == Some("imported")
            && activation_token(&activation_mail, "cto@adopted.example.test").is_some())
    })
    .await?;
    let row = sqlx::query(
        "SELECT e.kind::text AS kind, t.slug::text AS team, p.minutes_total FROM ever_now_sales s \
         JOIN engagements e ON e.id = s.engagement_id JOIN teams t ON t.id = e.team_id \
         JOIN entitlement_pools p ON p.id = s.pool_id WHERE s.slot_id = $1",
    )
    .bind(&slot)
    .fetch_one(&api.sys)
    .await?;
    ensure!(
        row.try_get::<String, _>("kind")? == "team"
            && row.try_get::<String, _>("team")? == "lattice-pod"
            && row.try_get::<Option<i32>, _>("minutes_total")? == Some(600),
        "ten hours of Lattice Pod"
    );
    // ── every price Ever Ops shows is read from Ever Now: the read-back ──────────────────────────
    // the provider prices the team in Ever Now's console; the read-back mirrors rate, hour blocks and state
    let listed = console
        .http
        .put(format!("{now_url}/_console/accounts/lattice-pod/listing"))
        .json(
            &json!({ "team_rate_minor": 6900, "billing_mode": "team_rate", "currency": "USD",
            "block_discounts": [{ "hours": 20, "discount_bps": 500 }] }),
        )
        .send()
        .await?;
    ensure!(
        listed.status().is_success(),
        "console listing: {}",
        listed.status()
    );
    let read = link::read_back(&api.sys, &settings, &connect, provider)
        .await
        .map_err(|e| anyhow::anyhow!("{e:?}"))?;
    ensure!(read.read == 5 && read.failed.is_empty(), "{read:?}");
    let team = sqlx::query(
        "SELECT m.team_hourly_minor, m.team_billing_mode::text AS mode, m.hourly_minor, m.block_offers, \
                m.currency::text AS currency, m.source \
         FROM ever_now_listing_current m JOIN teams t ON t.id = m.subject_ref \
         WHERE m.subject_kind = 'team' AND t.slug = 'lattice-pod'",
    )
    .fetch_one(&api.sys)
    .await?;
    ensure!(
        team.try_get::<Option<i64>, _>("team_hourly_minor")? == Some(6900)
            && team.try_get::<Option<String>, _>("mode")?.as_deref() == Some("team_rate")
            && team.try_get::<Option<i64>, _>("hourly_minor")?.is_none()
            && team.try_get::<Value, _>("block_offers")?
                == json!([{ "hours": 20, "discount_bps": 500 }])
            && team.try_get::<String, _>("currency")?.trim() == "USD"
            && team.try_get::<String, _>("source")? == "ever_now",
        "the team's rate, billing mode and hour block as Ever Now lists them"
    );
    let again = link::read_back(&api.sys, &settings, &connect, provider)
        .await
        .map_err(|e| anyhow::anyhow!("{e:?}"))?;
    ensure!(
        again.read == 5 && again.changed == 0,
        "a second read of unchanged listings writes nothing: {again:?}"
    );

    // Ever Now's real `listing.updated` (a digest for a version, the seller by its handle) is mirrored from the
    // event: a price, hour blocks, paused — and a version Ever Now comes back to shows again
    let updated = |event: &str, digest: &str, price: i64, paused: bool| {
        json!({ "id": event, "type": "listing.updated", "timestamp": unix_now() + 60, "data": {
            "schema_version": 1, "seller": "keel-vireo", "seller_handle": "keel-vireo", "workspace_id": ws,
            "listing": { "block_nanos": "3600000000000", "floor_minor": 2000, "currency": "USD",
                "pending_floor_minor": null, "lead_offset_nanos": "0", "escrow": false, "paused": paused,
                "start_rule": "queue", "mode": "fixed_price", "list_price_minor": price,
                "offers": [{ "hours": 10, "discount_bps": 1000 }], "billing_mode": null },
            "changed": ["list_price_minor"], "source": "console", "version": digest,
            "updated_at": "2026-12-08T06:00:00Z" } })
    };
    let keel = || async {
        let row = sqlx::query(
            "SELECT m.hourly_minor, m.block_offers, l.sync_state, \
                    (SELECT count(*) FROM ever_now_price_mirror x WHERE x.profile_link_id = l.id) AS versions \
             FROM ever_now_profile_links l LEFT JOIN ever_now_listing_current m ON m.profile_link_id = l.id \
             WHERE l.handle = 'keel-vireo'",
        )
        .fetch_one(&api.sys)
        .await?;
        Ok::<_, anyhow::Error>((
            row.try_get::<Option<i64>, _>("hourly_minor")?,
            row.try_get::<String, _>("sync_state")?,
            row.try_get::<i64, _>("versions")?,
            row.try_get::<Option<Value>, _>("block_offers")?,
        ))
    };
    let before = keel().await?.2;
    for (event, digest, price, paused, state) in [
        ("evt_real_1", "aaa111", 3100, false, "active"),
        ("evt_real_2", "bbb222", 3300, true, "paused"),
        ("evt_real_3", "aaa111", 3100, false, "active"),
    ] {
        deliver_raw(
            &api.sys,
            provider,
            &ws,
            &updated(event, digest, price, paused),
        )
        .await?;
        within(&format!("{event} is mirrored"), || async {
            ever_ops_worker::jobs::run_due(&api.sys, &jobs, 50).await?;
            let (hourly, sync_state, _, _) = keel().await?;
            Ok(hourly == Some(price) && sync_state == state)
        })
        .await?;
    }
    let (_, _, versions, blocks) = keel().await?;
    ensure!(
        versions == before + 3 && blocks == Some(json!([{ "hours": 10, "discount_bps": 1000 }])),
        "one mirror row per listing version, a version come back to included: {versions} (was {before}), {blocks:?}"
    );
    // An older event arriving late (Ever Now retries a delivery for hours; the replay re-reads) is acknowledged
    // and changes nothing: the mirror never goes back in time.
    let mut stale = updated("evt_real_stale", "ccc333", 9900, true);
    stale["timestamp"] = json!(unix_now() - 3600);
    deliver_raw(&api.sys, provider, &ws, &stale).await?;
    within("the stale event is acknowledged", || async {
        ever_ops_worker::jobs::run_due(&api.sys, &jobs, 50).await?;
        let open: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM webhook_inbox WHERE event_type = 'listing.updated' AND acknowledged_at IS NULL",
        )
        .fetch_one(&api.sys)
        .await?;
        Ok(open == 0)
    })
    .await?;
    let (hourly, sync_state, after_stale, _) = keel().await?;
    ensure!(
        hourly == Some(3100) && sync_state == "active" && after_stale == versions,
        "an older listing event does not overwrite newer facts: {hourly:?} {sync_state} {after_stale}"
    );
    let unacknowledged: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM webhook_inbox WHERE event_type = 'listing.updated' AND acknowledged_at IS NULL",
    )
    .fetch_one(&api.sys)
    .await?;
    ensure!(unacknowledged == 0, "every listing event was applied");

    // a link that is closed keeps its handle: adopting again cannot link it and says so (it is not "linked
    // before")
    sqlx::query(
        "UPDATE ever_now_profile_links SET sync_state = 'closed' WHERE provider_id = $1 AND handle = 'lattice-pod'",
    )
    .bind(provider)
    .execute(&api.sys)
    .await?;
    let conflicted = link::adopt(&api.sys, &settings, &connect, provider, &now_url)
        .await
        .map_err(|e| anyhow::anyhow!("{e:?}"))?;
    ensure!(
        conflicted.conflicts == ["lattice-pod"]
            && conflicted.already.len() == 4
            && conflicted.linked.is_empty(),
        "{conflicted:?}"
    );

    ensure!(
        fake.write_log()
            .iter()
            .all(|w| w.source != "workspace_api" || w.route.starts_with("POST ")),
        "with the push off nothing but the registrations above was written to Ever Now: {:?}",
        fake.write_log()
    );
    api.world.db.drop_database().await?;
    Ok(())
}
