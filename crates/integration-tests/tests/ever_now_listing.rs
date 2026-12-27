// SPDX-License-Identifier: Apache-2.0
#![allow(
    clippy::print_stderr,
    reason = "the suite prints its evidence: the propagation times"
)]
//! "List on Ever Now" against `ever-now-fake` (Ever Now's seller-workspace API) over real
//! HTTP both ways — Ever Ops's client calls the fake, the fake delivers signed `listing.updated`
//! webhooks to Ever Ops's `hooks` role, the worker runs the jobs:
//!
//! - Sample Agency's roster imported; three more releases registered from `agent.lock.json` so Jigsaw Squad is
//!   listable;
//! - the seller workspace linked (credential checked with Ever Now, sealed; a credential of another workspace and a
//!   bad one refused);
//! - an agent (its handle taken → `<slug>-<provider>`), a human (`rhea-s`, the handle of its Ever Now URL) and a team listed:
//!   accounts created once, operational facts pushed (the "Ops" label, the Ever Ops link, members with Operated, "operated
//!   by", the disclosure); a team that fails its composition guard and an agent without a release are refused;
//! - **an operational edit shows on every target within 60 s** — the public API, the provider's feed and the
//!   Ever Now profile (timed);
//! - a price and a billing mode set in Ever Now's console reach Ever Ops's read-only mirror within one delivery
//!   (`source: ever_now`, `read_at`; the team's billing mode follows) — and **Ever Ops never wrote a listing**;
//! - unpublishing pauses the Ever Now account (never closes it); a forged delivery is refused; Ever Works is a
//!   recorded intent.

use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, ensure};
use axum::http::StatusCode;
use ever_ops_domain_catalog::roster::{self, ImportOptions};
use ever_ops_evernow_api::{
    Account, AccountPatch, AccountRef, EverNowError, Listing, NewAccount, NewWebhook, Profile,
    SellerWorkspaceApi, StoredProfile, Webhook, WebhookEndpoint, Workspace, events, listed,
};
use ever_ops_integration_tests::api::{Answer, Api, Req};
use ever_ops_plugin_evernow_fake::server::{FakeEverNow, SCOPES};
use serde_json::{Value, json};

const KEK: &str = "4b454b4b454b4b454b4b454b4b454b4b454b4b454b4b454b4b454b4b454b4b45";
const OWNER: &str = "rhea@sample-agency.example.test";
const DEADLINE: Duration = Duration::from_secs(60);
/// Every commercial field of Ever Now's listing (and of the manifest's pricing proposal)
const COMMERCE: [&str; 11] = [
    "currency",
    "price_minor",
    "block_discounts",
    "billing_mode",
    "team_rate_minor",
    "member_rates",
    "trial",
    "rate_cents",
    "ladder",
    "min_block_hours",
    "pricing",
];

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

/// Polls `check` until it holds or `DEADLINE` after `since` passes; returns the time since `since` (the
/// action that set the change off, so a target already in sync is not reported as instantaneous).
async fn within<F, Fut>(what: &str, since: Instant, mut check: F) -> Result<Duration>
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = Result<bool>>,
{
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

/// A person's stored Ever Now address.
async fn person_url(sys: &sqlx::PgPool, slug: &str) -> Result<Option<String>> {
    Ok(
        sqlx::query_scalar("SELECT ever_now_url FROM people WHERE slug = $1::citext")
            .bind(slug)
            .fetch_one(sys)
            .await?,
    )
}

/// Whether no push of `link` waits or runs.
async fn no_push_pending(sys: &sqlx::PgPool, link: uuid::Uuid) -> Result<bool> {
    Ok(sqlx::query_scalar(
        "SELECT NOT EXISTS (SELECT 1 FROM ops_job WHERE kind = 'catalog.sync_ever_now' \
           AND payload->>'link' = $1::text AND completed_at IS NULL AND parked_at IS NULL)",
    )
    .bind(link)
    .fetch_one(sys)
    .await?)
}

/// What a push records for a link, as JSON: the link's row, its subject's Ever Now sync row and the count of its
/// price mirror rows.
async fn recorded(sys: &sqlx::PgPool, link: uuid::Uuid) -> Result<Value> {
    Ok(sqlx::query_scalar(
        "SELECT jsonb_build_object( \
           'link', (SELECT to_jsonb(l) FROM ever_now_profile_links l WHERE l.id = $1), \
           'sync', (SELECT to_jsonb(c) FROM catalog_sync c JOIN ever_now_profile_links l \
                      ON c.subject_kind = l.subject_kind AND c.subject_id = l.subject_id \
                    WHERE l.id = $1 AND c.target = 'ever_now'), \
           'mirror', (SELECT count(*) FROM ever_now_price_mirror m WHERE m.profile_link_id = $1))",
    )
    .bind(link)
    .fetch_one(sys)
    .await?)
}

/// What `move_listings` writes when the seller workspace is replaced (the workspace itself aside): the link waits for
/// its account on the new workspace.
const REPLACED: &str = "UPDATE ever_now_profile_links SET ever_now_account_ref = NULL, profile_url = NULL, \
    sync_state = 'requested', last_error = NULL, last_pushed_at = NULL, listing_mirror = '{}'::jsonb, \
    created_by_job = 'ever_now.replace_workspace' WHERE id = $1";

/// What `adopt` writes when the waiting link takes another account of the new workspace.
const READOPTED: &str = "UPDATE ever_now_profile_links SET ever_now_account_ref = 'acct-readopted', \
    profile_url = 'https://now.ever.co/@rhea-sky', sync_state = 'active', last_error = NULL, \
    created_by_job = 'ever_now.adopt' WHERE id = $1";

/// Ever Now's client for one push, during which the link moves off the account the push uses: `meanwhile` runs
/// while Ever Now answers the listing (a push holds no row lock during its calls), and what is recorded for the
/// link right after it is kept in `left`. Every call goes to Ever Now as is.
struct MovedMeanwhile {
    inner: Box<dyn SellerWorkspaceApi>,
    sys: sqlx::PgPool,
    link: uuid::Uuid,
    meanwhile: &'static str,
    left: Arc<std::sync::Mutex<Option<Value>>>,
}

/// One push of `link` (from Ever Now at `now_url`) during which `meanwhile` moves it off its account: the push's
/// outcome, what was recorded for the link right after `meanwhile`, and what is recorded after the push.
async fn push_while_moved(
    sys: &sqlx::PgPool,
    now_url: &str,
    link: uuid::Uuid,
    meanwhile: &'static str,
) -> Result<(&'static str, Value, Value)> {
    let settings = ever_ops_domain_catalog::evernow::EverNowSettings {
        kek: ever_ops_auth::sealed::SealKey::parse(KEK)?,
        instance_url: "http://localhost:3000".to_owned(),
    };
    let left = Arc::new(std::sync::Mutex::new(None));
    let (base, pool, kept) = (now_url.to_owned(), sys.clone(), left.clone());
    let connect = move |credential: &str| -> Result<Box<dyn SellerWorkspaceApi>, EverNowError> {
        Ok(Box::new(MovedMeanwhile {
            inner: Box::new(ever_ops_plugin_evernow::EverNowHttp::new(
                &base, credential,
            )?),
            sys: pool.clone(),
            link,
            meanwhile,
            left: kept.clone(),
        }))
    };
    let outcome =
        ever_ops_domain_catalog::evernow::sync_link(sys, &settings, &connect, link, false)
            .await
            .map_err(|e| anyhow::anyhow!("the push while the link moves: {e:?}"))?;
    let left = left
        .lock()
        .map_err(|_| anyhow::anyhow!("poisoned"))?
        .take()
        .context("the link never moved: Ever Now's listing was not read")?;
    Ok((outcome, left, recorded(sys, link).await?))
}

#[async_trait::async_trait]
impl SellerWorkspaceApi for MovedMeanwhile {
    async fn workspace(&self) -> Result<Workspace, EverNowError> {
        self.inner.workspace().await
    }
    async fn create_account(&self, account: &NewAccount) -> Result<Account, EverNowError> {
        self.inner.create_account(account).await
    }
    async fn account(&self, id: &str) -> Result<Account, EverNowError> {
        self.inner.account(id).await
    }
    async fn accounts(&self) -> Result<Vec<AccountRef>, EverNowError> {
        self.inner.accounts().await
    }
    async fn put_profile(
        &self,
        id: &str,
        profile: &Profile,
    ) -> Result<StoredProfile, EverNowError> {
        self.inner.put_profile(id, profile).await
    }
    async fn patch_account(&self, id: &str, patch: &AccountPatch) -> Result<Account, EverNowError> {
        self.inner.patch_account(id, patch).await
    }
    async fn listing(&self, id: &str) -> Result<Listing, EverNowError> {
        let moved = sqlx::query(self.meanwhile)
            .bind(self.link)
            .execute(&self.sys)
            .await
            .map_err(|e| EverNowError::Unavailable(e.to_string()))?;
        if moved.rows_affected() != 1 {
            return Err(EverNowError::Unavailable(
                "the link did not move".to_owned(),
            ));
        }
        let left = recorded(&self.sys, self.link)
            .await
            .map_err(|e| EverNowError::Unavailable(e.to_string()))?;
        *self
            .left
            .lock()
            .map_err(|_| EverNowError::Unavailable("poisoned".to_owned()))? = Some(left);
        self.inner.listing(id).await
    }
    async fn listed(&self, id: &str) -> Result<listed::ListedFacts, EverNowError> {
        self.inner.listed(id).await
    }
    async fn register_webhook(&self, webhook: &NewWebhook) -> Result<Webhook, EverNowError> {
        self.inner.register_webhook(webhook).await
    }
    async fn disable_webhook(&self, id: &str) -> Result<(), EverNowError> {
        self.inner.disable_webhook(id).await
    }
    async fn webhooks(&self) -> Result<Vec<WebhookEndpoint>, EverNowError> {
        self.inner.webhooks().await
    }
    async fn events(
        &self,
        after: Option<&str>,
        limit: u32,
    ) -> Result<events::EventPage, EverNowError> {
        self.inner.events(after, limit).await
    }
    async fn slot(&self, id: &str) -> Result<events::SoldSlot, EverNowError> {
        self.inner.slot(id).await
    }
}

/// The `agent.lock.json` file's text for `slug` (the registry fixture's lock, re-targeted).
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

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn list_on_ever_now_end_to_end_within_60_s() -> Result<()> {
    // Ever Now (the fake) and Ever Ops's hooks role, both on real sockets
    let probe = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let now_addr = probe.local_addr()?;
    let fake = FakeEverNow::new(&format!("http://{now_addr}"));
    let now_router = fake.router();
    tokio::spawn(async move {
        let _ = axum::serve(probe, now_router).await;
    });
    let now_url = format!("http://{now_addr}");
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
    // the worker, as `ever-ops-server --roles worker` runs it (a short tick)
    let jobs = Arc::new(ever_ops_worker::Jobs {
        provisioner: None,
        provision: ever_ops_worker::jobs::ProvisionConfig::default(),
        evernow: Some(ever_ops_worker::jobs::EverNowJobs::new(
            now_url.clone(),
            ever_ops_domain_catalog::evernow::EverNowSettings {
                kek: ever_ops_auth::sealed::SealKey::parse(KEK)?,
                instance_url: "http://localhost:3000".to_owned(),
            },
        )),
        webhooks: None,
        ..Default::default()
    });
    let worker_sys = api.sys.clone();
    let worker_jobs = jobs.clone();
    tokio::spawn(async move {
        loop {
            let _ = ever_ops_worker::jobs::run_due(&worker_sys, &worker_jobs, 50).await;
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    });

    // ── Sample Agency: the roster, three more releases (Jigsaw Squad listable) ─────────────────────────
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

    // ── the seller workspace ───────────────────────────────────────────────────────────────────
    let workspace = api
        .get(&format!("{p}/ever-now/workspace"), Req::as_(&owner))
        .await?;
    ensure!(workspace.json["linked"] == false, "{}", workspace.json);
    // somebody who is not a Sample Agency member reaches none of it
    let stranger = api.sign_in("stranger@elsewhere.example", "web").await?;
    for (method, path) in [
        (axum::http::Method::GET, format!("{p}/ever-now/workspace")),
        (
            axum::http::Method::POST,
            format!("{p}/ever-now/listings/agents/jolt-crane"),
        ),
        (
            axum::http::Method::GET,
            format!("{p}/ever-now/listings/agents/jolt-crane"),
        ),
    ] {
        expect_code(
            &api.send(method, &path, Req::as_(&stranger).idem()).await?,
            StatusCode::FORBIDDEN,
            "not_provider_member",
            &path,
        )?;
    }
    let (ws, credential) = fake.open_workspace("Sample Agency", "seller_of_record", &SCOPES);
    let (other_ws, other_credential) = fake.open_workspace("Someone else", "own", &SCOPES);
    expect_code(
        &api.put(
            &format!("{p}/ever-now/workspace"),
            Req::as_(&owner).json(json!({ "workspace_ref": ws, "credential": other_credential })),
        )
        .await?,
        StatusCode::UNPROCESSABLE_ENTITY,
        "validation",
        "a credential of another workspace",
    )?;
    expect_code(
        &api.put(
            &format!("{p}/ever-now/workspace"),
            Req::as_(&owner).json(json!({ "workspace_ref": ws, "credential": "ever_now_ws_nope" })),
        )
        .await?,
        StatusCode::UNPROCESSABLE_ENTITY,
        "validation",
        "a credential Ever Now refuses",
    )?;
    let linked = api
        .put(
            &format!("{p}/ever-now/workspace"),
            Req::as_(&owner).json(json!({ "workspace_ref": ws, "credential": credential })),
        )
        .await?;
    expect(&linked, StatusCode::OK, "link the workspace")?;
    ensure!(
        linked.json["linked"] == true
            && linked.json["payee"] == "ever_ops"
            && !linked.json.to_string().contains(&credential),
        "{}",
        linked.json
    );
    let sealed: Value =
        sqlx::query_scalar("SELECT settings FROM provider_integrations WHERE kind = 'ever_now'")
            .fetch_one(&api.sys)
            .await?;
    ensure!(
        !sealed.to_string().contains(&credential),
        "the credential is stored sealed, never in clear"
    );

    // ── list: an agent whose handle is taken, a human, a team; refusals ─────────────────────────
    fake.hold_handle("jolt-crane");
    // an Ever Now that still answers the address without the `@` (the older form): stored in the `@` form
    fake.answer_bare_profile_urls(true);
    let list_at = Instant::now();
    let jolt = api
        .post(
            &format!("{p}/ever-now/listings/agents/jolt-crane"),
            Req::as_(&owner).idem(),
        )
        .await?;
    expect(&jolt, StatusCode::ACCEPTED, "list jolt")?;
    let rhea = api
        .post(
            &format!("{p}/catalog/humans/rhea-s/publish?channel=ever_now"),
            Req::as_(&owner),
        )
        .await?;
    expect(&rhea, StatusCode::OK, "publish?channel=ever_now a human")?;
    ensure!(rhea.json["ever_now"]["handle"] == "rhea-s", "{}", rhea.json);
    let team = api
        .post(
            &format!("{p}/ever-now/listings/teams/jigsaw-squad"),
            Req::as_(&owner).idem(),
        )
        .await?;
    expect(&team, StatusCode::ACCEPTED, "list jigsaw-squad")?;
    expect_code(
        &api.post(
            &format!("{p}/ever-now/listings/teams/lattice-pod"),
            Req::as_(&owner).idem(),
        )
        .await?,
        StatusCode::CONFLICT,
        "team_incomplete",
        "a team whose agents have no release",
    )?;
    expect_code(
        &api.post(
            &format!("{p}/ever-now/listings/agents/talon-rook"),
            Req::as_(&owner).idem(),
        )
        .await?,
        StatusCode::CONFLICT,
        "invalid_state",
        "an agent without a release",
    )?;
    // pushed, not just created: an account exists (profile_version 0) before its profile is written
    let pushed = |handle: &str| {
        fake.public_profile(handle)
            .is_some_and(|p| p["profile_version"].as_u64().is_some_and(|v| v > 0))
    };
    let took = within("accounts created and facts pushed", list_at, || async {
        Ok(pushed("jolt-crane-sample-agency") && pushed("rhea-s") && pushed("jigsaw-squad"))
    })
    .await?;
    eprintln!(
        "ever-now: 3 accounts created + operational facts pushed {took:?} after the first listing request"
    );
    let jolt_profile = fake
        .public_profile("jolt-crane-sample-agency")
        .context("jolt")?;
    ensure!(
        jolt_profile["badges"] == json!(["agent", "m"]),
        "the Operated badge (wire key m, label \"Ops\"): {jolt_profile}"
    );
    ensure!(
        jolt_profile["operated_by"]["name"] == "Sample Agency",
        "{jolt_profile}"
    );
    ensure!(
        jolt_profile["bio"]
            .as_str()
            .is_some_and(|b| b.contains("operated by Sample Agency via Ever")),
        "disclosure: {jolt_profile}"
    );
    ensure!(
        jolt_profile["skills"]
            .as_array()
            .is_some_and(|s| !s.is_empty()),
        "skills: {jolt_profile}"
    );
    let team_profile = fake.public_profile("jigsaw-squad").context("team")?;
    ensure!(
        team_profile["badges"] == json!(["team", "m"]),
        "{team_profile}"
    );
    let members = team_profile["members"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    ensure!(members.len() == 4, "{team_profile}");
    ensure!(
        members
            .iter()
            .any(|m| m["member_handle"] == "rhea-s" && m["is_lead"] == true),
        "the lead by its handle: {team_profile}"
    );
    ensure!(
        members.iter().filter(|m| m["operated"] == true).count() == 3,
        "{team_profile}"
    );
    let listing = api
        .get(
            &format!("{p}/ever-now/listings/agents/jolt-crane"),
            Req::as_(&owner),
        )
        .await?;
    ensure!(
        listing.json["link"]["handle"] == "jolt-crane-sample-agency"
            && listing.json["link"]["sync_state"] == "active",
        "{}",
        listing.json
    );
    let links = api
        .get(&format!("{p}/catalog/ever-now-links"), Req::as_(&owner))
        .await?;
    ensure!(
        links.json["items"].as_array().is_some_and(|l| l.len() == 3),
        "{}",
        links.json
    );
    ensure!(
        links.json["items"]
            .as_array()
            .is_some_and(|l| l.iter().all(|i| {
                i["profile_url"].as_str()
                    == Some(&format!(
                        "{now_url}/@{}",
                        i["handle"].as_str().unwrap_or("?")
                    ))
            })),
        "Ever Now answered `<origin>/<handle>`: every link is stored as `<origin>/@<handle>`: {}",
        links.json
    );
    // a link stored in the old form before this release: the next push heals it
    let old = sqlx::query(
        "UPDATE ever_now_profile_links SET profile_url = $1 WHERE handle = 'jolt-crane-sample-agency'",
    )
    .bind(format!("{now_url}/jolt-crane-sample-agency"))
    .execute(&api.sys)
    .await?;
    ensure!(old.rows_affected() == 1, "the old form written");

    // ── an operational edit on every target within 60 s ─────────────────────────────────────────
    let marker = format!(
        "Edited for the 60-second check {}.",
        uuid::Uuid::now_v7().simple()
    );
    let current = api
        .get(&format!("{p}/catalog/agents/jolt-crane"), Req::as_(&owner))
        .await?;
    let rev = current.json["rev"].as_str().context("rev")?.to_owned();
    let feed_before = api
        .get(
            "/v1/public/providers/sample-agency/catalog",
            Req::anonymous(),
        )
        .await?;
    let etag_before = feed_before
        .headers
        .get("etag")
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .to_owned();
    let edit_at = Instant::now();
    expect(
        &api.patch(
            &format!("{p}/catalog/agents/jolt-crane"),
            Req::as_(&owner)
                .header("if-match", &rev)
                .json(json!({ "bio": marker })),
        )
        .await?,
        StatusCode::OK,
        "edit the bio",
    )?;
    let public = within("public API", edit_at, || async {
        let a = api
            .get("/v1/public/agents/jolt-crane", Req::anonymous())
            .await?;
        Ok(a.json["bio"] == json!(marker))
    })
    .await?;
    let feed = within("provider feed", edit_at, || async {
        let f = api
            .get(
                "/v1/public/providers/sample-agency/catalog",
                Req::anonymous(),
            )
            .await?;
        Ok(f.headers
            .get("etag")
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default()
            != etag_before)
    })
    .await?;
    let on_now = within("Ever Now profile", edit_at, || async {
        Ok(fake
            .public_profile("jolt-crane-sample-agency")
            .is_some_and(|p| p["bio"].as_str().is_some_and(|b| b.contains(&marker))))
    })
    .await?;
    let total = edit_at.elapsed();
    ensure!(total < DEADLINE, "all targets within 60 s: {total:?}");
    eprintln!(
        "60-second check (from the edit): public API {public:?}, provider feed {feed:?}, Ever Now {on_now:?} (all < 60 s)"
    );
    let healed = format!("{now_url}/@jolt-crane-sample-agency");
    within("the old link healed by the push", Instant::now(), || async {
        let url: Option<String> = sqlx::query_scalar(
            "SELECT profile_url FROM ever_now_profile_links WHERE handle = 'jolt-crane-sample-agency'",
        )
        .fetch_one(&api.sys)
        .await?;
        Ok(url.as_deref() == Some(healed.as_str()))
    })
    .await?;
    fake.answer_bare_profile_urls(false);

    // ── prices are entered in Ever Now's console and only read back ─────────────────────────────
    let client = reqwest::Client::new();
    let priced_at = Instant::now();
    let r = client
        .put(format!("{now_url}/_console/accounts/jolt-crane-sample-agency/listing"))
        .json(&json!({ "price_minor": 2900, "currency": "USD", "trial": { "offered": true, "minutes": 240, "fee_minor": 900 } }))
        .send()
        .await?;
    ensure!(r.status().is_success(), "console price: {}", r.status());
    let mirrored = within("price mirrored", priced_at, || async {
        let m = api
            .get(
                &format!("{p}/catalog/agents/jolt-crane/price-mirror"),
                Req::as_(&owner),
            )
            .await?;
        Ok(m.json["listing"]["hourly"]["amount_minor"] == 2900)
    })
    .await?;
    let m = api
        .get(
            &format!("{p}/catalog/agents/jolt-crane/price-mirror"),
            Req::as_(&owner),
        )
        .await?;
    ensure!(
        m.json["listing"]["source"] == "ever_now" && m.json["listing"]["read_at"].is_string(),
        "{}",
        m.json
    );
    // "Edit in Ever Now": the seller console's page of this account (the portal links it; no price
    // is edited in Ever Ops)
    ensure!(
        m.json["console_url"]
            == format!("{now_url}/console/accounts/jolt-crane-sample-agency").as_str(),
        "console_url: {}",
        m.json
    );
    let page = client
        .get(format!(
            "{now_url}/console/accounts/jolt-crane-sample-agency"
        ))
        .send()
        .await?
        .text()
        .await?;
    ensure!(
        page.contains("2900"),
        "the console stand-in shows the listing: {page}"
    );
    eprintln!("console price → Ever Ops mirror in {mirrored:?}");
    let eider_handle = "eider-dune";
    let r = client
        .put(format!("{now_url}/_console/accounts/jigsaw-squad/listing"))
        .json(&json!({ "billing_mode": "per_member", "team_rate_minor": 8500,
                       "member_rates": { eider_handle: 3900, "lantern-quail": 3900, "dapple-otter": 1900, "rhea-s": 4900 } }))
        .send()
        .await?;
    ensure!(r.status().is_success(), "console team: {}", r.status());
    within("team billing mode mirrored", Instant::now(), || async {
        let t = api
            .get(&format!("{p}/catalog/teams/jigsaw-squad"), Req::as_(&owner))
            .await?;
        Ok(t.json["billing_mode"] == "per_member")
    })
    .await?;
    let view = api
        .get(
            &format!("{p}/ever-now/listings/teams/jigsaw-squad"),
            Req::as_(&owner),
        )
        .await?;
    ensure!(
        view.json["listing"]["member_rates"]
            .as_array()
            .is_some_and(|r| r.len() == 4),
        "{}",
        view.json
    );
    // Ever Ops never wrote a listing: no price left Ever Ops
    let log = fake.write_log();
    ensure!(
        !log.iter()
            .any(|entry| entry.source == "workspace_api" && entry.route.contains("/listing")),
        "Ever Ops wrote a listing: {log:?}"
    );
    ensure!(
        !log.iter().any(|entry| entry.source == "workspace_api"
            && entry.fields.iter().any(|f| COMMERCE.contains(&f.as_str()))),
        "a price field left Ever Ops: {log:?}"
    );
    // the control: the console's writes are seen by the same check
    ensure!(
        log.iter().any(|entry| entry.source == "console"
            && entry.fields.iter().any(|f| COMMERCE.contains(&f.as_str()))),
        "the check sees commercial fields: {log:?}"
    );

    // ── re-linking, replays, a listing rule that stops holding ───────────────────────────────────
    // re-linking the same workspace (a rotated credential) keeps the one registered webhook
    expect(
        &api.put(
            &format!("{p}/ever-now/workspace"),
            Req::as_(&owner).json(json!({ "workspace_ref": ws, "credential": credential })),
        )
        .await?,
        StatusCode::OK,
        "re-link the same workspace",
    )?;
    let hooks: Value = client
        .get(format!("{now_url}/v1/seller-workspace/webhooks"))
        .bearer_auth(&credential)
        .send()
        .await?
        .json()
        .await?;
    ensure!(
        hooks["endpoints"].as_array().is_some_and(|h| h.len() == 1),
        "one webhook after re-linking: {hooks}"
    );
    // another workspace is refused while profiles are listed on this one
    expect_code(
        &api.put(
            &format!("{p}/ever-now/workspace"),
            Req::as_(&owner)
                .json(json!({ "workspace_ref": other_ws, "credential": other_credential })),
        )
        .await?,
        StatusCode::CONFLICT,
        "invalid_state",
        "another workspace while profiles are listed",
    )?;
    // an unknown workspace is answered like a bad signature (which workspaces are linked does not leak)
    expect_code(
        &api.send(
            axum::http::Method::POST,
            "/v1/webhooks/ever-now/ws_unknown",
            Req::anonymous().json(json!({})),
        )
        .await?,
        StatusCode::UNAUTHORIZED,
        "signature_invalid",
        "an unknown workspace",
    )?;
    // a replayed delivery is stored once
    let secret = {
        let mut sys = api.sys.acquire().await?;
        ever_ops_domain_catalog::evernow::webhook_secret(
            &mut sys,
            &ws,
            &ever_ops_auth::sealed::SealKey::parse(KEK)?,
        )
        .await?
        .context("the workspace's webhook secret")?
        .1
    };
    let event = json!({ "id": "evt_replayed", "type": "account.updated",
                        "timestamp": "2026-10-25T00:00:00Z", "data": {} });
    let body = serde_json::to_vec(&event)?;
    for attempt in 0..2 {
        let ts = time::OffsetDateTime::now_utc().unix_timestamp();
        let sig = ever_ops_evernow_api::webhook::sign(&secret, "msg_replayed", ts, &body)
            .map_err(|e| anyhow::anyhow!("{e}"))?;
        expect(
            &api.send(
                axum::http::Method::POST,
                &format!("/v1/webhooks/ever-now/{ws}"),
                Req::anonymous()
                    .header("webhook-id", "msg_replayed")
                    .header("webhook-timestamp", &ts.to_string())
                    .header("webhook-signature", &sig)
                    .json(event.clone()),
            )
            .await?,
            StatusCode::ACCEPTED,
            &format!("delivery #{}", attempt + 1),
        )?;
    }
    let stored: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM webhook_inbox WHERE source_event = 'ever_now:' || $1 || ':evt_replayed'",
    )
    .bind(&ws)
    .fetch_one(&api.sys)
    .await?;
    ensure!(stored == 1, "a replayed delivery is stored once: {stored}");
    // a release blocked after listing (staff or SQL — no catalogue edit) pauses the account at the next push
    sqlx::query(
        "UPDATE agent_releases SET status = 'blocked' WHERE id = \
           (SELECT current_release_id FROM agent_profiles WHERE slug = 'jolt-crane')",
    )
    .execute(&api.sys)
    .await?;
    expect(
        &api.post(
            &format!("{p}/ever-now/listings/agents/jolt-crane/pull"),
            Req::as_(&owner),
        )
        .await?,
        StatusCode::ACCEPTED,
        "pull after the release is blocked",
    )?;
    within("paused: no available release", Instant::now(), || async {
        Ok(fake
            .public_profile("jolt-crane-sample-agency")
            .is_some_and(|p| p["paused"] == true))
    })
    .await?;
    // the push pauses the account on Ever Now first and records the state after the call returns, so
    // the record is awaited too (it raced the read above on a busy machine)
    within("the reason is recorded", Instant::now(), || async {
        let held = api
            .get(
                &format!("{p}/ever-now/listings/agents/jolt-crane"),
                Req::as_(&owner),
            )
            .await?;
        Ok(held.json["link"]["sync_state"] == "paused"
            && held.json["link"]["last_error"]
                .as_str()
                .is_some_and(|e| e.contains("no available release")))
    })
    .await?;
    sqlx::query(
        "UPDATE agent_releases SET status = 'available' WHERE id = \
           (SELECT current_release_id FROM agent_profiles WHERE slug = 'jolt-crane')",
    )
    .execute(&api.sys)
    .await?;
    expect(
        &api.post(
            &format!("{p}/ever-now/listings/agents/jolt-crane/pull"),
            Req::as_(&owner),
        )
        .await?,
        StatusCode::ACCEPTED,
        "pull after the release is available again",
    )?;
    within("resumed", Instant::now(), || async {
        Ok(fake
            .public_profile("jolt-crane-sample-agency")
            .is_some_and(|p| p["paused"] == false))
    })
    .await?;

    // ── pause, pull, a forged delivery, Ever Works ──────────────────────────────────────────────
    expect(
        &api.post(
            &format!("{p}/catalog/agents/jolt-crane/unpublish?channel=ever_now"),
            Req::as_(&owner),
        )
        .await?,
        StatusCode::OK,
        "unpublish",
    )?;
    within("paused on Ever Now", Instant::now(), || async {
        Ok(fake
            .public_profile("jolt-crane-sample-agency")
            .is_some_and(|p| p["paused"] == true))
    })
    .await?;
    expect(
        &api.post(
            &format!("{p}/ever-now/listings/agents/jolt-crane/pull"),
            Req::as_(&owner),
        )
        .await?,
        StatusCode::ACCEPTED,
        "pull",
    )?;
    expect_code(
        &api.send(
            axum::http::Method::POST,
            &format!("/v1/webhooks/ever-now/{ws}"),
            Req::anonymous()
                .header("webhook-id", "msg_forged")
                .header("webhook-timestamp", &time::OffsetDateTime::now_utc().unix_timestamp().to_string())
                .header("webhook-signature", "v1,AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=")
                .json(json!({ "id": "evt_x", "type": "listing.updated", "timestamp": "2026-10-25T00:00:00Z", "data": {} })),
        )
        .await?,
        StatusCode::UNAUTHORIZED,
        "signature_invalid",
        "a forged delivery",
    )?;
    let ew = api
        .post(
            &format!("{p}/catalog/agents/jolt-crane/publish?channel=ever_works"),
            Req::as_(&owner),
        )
        .await?;
    expect(&ew, StatusCode::OK, "ever works")?;
    ensure!(
        ew.json["note"]
            .as_str()
            .is_some_and(|n| n.contains("Ever Works marketplace bridge")),
        "{}",
        ew.json
    );

    // ── a seller renamed on Ever Now: the same account answers another handle ───────────────────────
    let rhea_listing = format!("{p}/ever-now/listings/humans/rhea-s");
    let pull_rhea = || async {
        let pulled = api
            .post(&format!("{rhea_listing}/pull"), Req::as_(&owner))
            .await?;
        expect(&pulled, StatusCode::ACCEPTED, "pull the person")
    };
    let rhea_link = || async {
        Ok::<_, anyhow::Error>(api.get(&rhea_listing, Req::as_(&owner)).await?.json["link"].clone())
    };
    // the person's address names the handle on Ever Now's production origin, not the fake's: left alone
    let rhea_before = person_url(&api.sys, "rhea-s").await?;
    ensure!(
        rhea_before.as_deref() == Some("https://now.ever.co/@rhea-s"),
        "{rhea_before:?}"
    );
    ensure!(
        fake.rename_handle("rhea-s", "rhea-sol"),
        "renamed in Ever Now's console"
    );
    pull_rhea().await?;
    within("the listing follows the rename", Instant::now(), || async {
        let l = rhea_link().await?;
        Ok(l["handle"] == "rhea-sol"
            && l["profile_url"] == json!(format!("{now_url}/@rhea-sol"))
            && l["last_error"].is_null())
    })
    .await?;
    ensure!(
        person_url(&api.sys, "rhea-s").await? == rhea_before,
        "an address on another origin is left alone"
    );
    within(
        "the team shows the new member handle",
        Instant::now(),
        || async {
            Ok(fake.public_profile("jigsaw-squad").is_some_and(|t| {
                t["members"].as_array().is_some_and(|m| {
                    m.iter().any(|m| m["member_handle"] == "rhea-sol")
                        && !m.iter().any(|m| m["member_handle"] == "rhea-s")
                })
            }))
        },
    )
    .await?;
    // the next push changes nothing
    let pushed_at = rhea_link().await?["last_pushed_at"].clone();
    pull_rhea().await?;
    within("the next push", Instant::now(), || async {
        Ok(rhea_link().await?["last_pushed_at"] != pushed_at)
    })
    .await?;
    let again = rhea_link().await?;
    ensure!(
        again["handle"] == "rhea-sol"
            && again["profile_url"] == json!(format!("{now_url}/@rhea-sol"))
            && again["last_error"].is_null()
            && person_url(&api.sys, "rhea-s").await? == rhea_before,
        "a second push is a no-op: {again}"
    );
    // an address that names the old handle on the origin Ever Now answers from follows the rename (the fake's
    // origin stands in for Ever Now's own here; a stored row holds `https://now.ever.co/@…`)
    sqlx::query("UPDATE people SET ever_now_url = $1 WHERE slug = 'rhea-s'")
        .bind(format!("{now_url}/@rhea-sol"))
        .execute(&api.sys)
        .await?;
    ensure!(fake.rename_handle("rhea-sol", "rhea-sun"), "renamed again");
    pull_rhea().await?;
    within("the address follows the rename", Instant::now(), || async {
        Ok(rhea_link().await?["handle"] == "rhea-sun"
            && person_url(&api.sys, "rhea-s").await? == Some(format!("{now_url}/@rhea-sun")))
    })
    .await?;
    // a handle another listing holds in Ever Ops (a closed listing of another person) is never taken
    let closed = sqlx::query(
        "INSERT INTO ever_now_profile_links (provider_id, subject_kind, subject_id, workspace_ref, \
           ever_now_account_ref, handle, kind, badges, sync_state) \
         SELECT provider_id, 'person', id, $1, 'acct-closed-yuna', 'rhea-taken', 'human', '{human}', 'closed' \
         FROM people WHERE slug = 'yuna-v'",
    )
    .bind(&ws)
    .execute(&api.sys)
    .await?;
    ensure!(closed.rows_affected() == 1, "the closed listing");
    ensure!(
        fake.rename_handle("rhea-sun", "rhea-taken"),
        "renamed to a handle Ever Ops holds"
    );
    pull_rhea().await?;
    within("the clash is recorded", Instant::now(), || async {
        let l = rhea_link().await?;
        Ok(l["handle"] == "rhea-sun"
            && l["last_error"]
                .as_str()
                .is_some_and(|e| e.contains("`rhea-taken`")))
    })
    .await?;
    let pushed_at = rhea_link().await?["last_pushed_at"].clone();
    pull_rhea().await?;
    within("the next push after the clash", Instant::now(), || async {
        Ok(rhea_link().await?["last_pushed_at"] != pushed_at)
    })
    .await?;
    let kept = rhea_link().await?;
    ensure!(
        kept["handle"] == "rhea-sun"
            && kept["last_error"]
                .as_str()
                .is_some_and(|e| e.contains("`rhea-taken`"))
            && person_url(&api.sys, "rhea-s").await? == Some(format!("{now_url}/@rhea-sun")),
        "the clash stays recorded and nothing moves: {kept}"
    );
    let holder: String = sqlx::query_scalar(
        "SELECT handle::text FROM ever_now_profile_links WHERE ever_now_account_ref = 'acct-closed-yuna'",
    )
    .fetch_one(&api.sys)
    .await?;
    ensure!(holder == "rhea-taken", "the other listing keeps its handle");
    // the short address `https://ever.co/@<old>` follows in its own short form, whatever origin Ever Now answers from
    sqlx::query(
        "UPDATE people SET ever_now_url = 'https://ever.co/@rhea-sun' WHERE slug = 'rhea-s'",
    )
    .execute(&api.sys)
    .await?;
    ensure!(
        fake.rename_handle("rhea-taken", "rhea-sky"),
        "renamed to a free handle"
    );
    pull_rhea().await?;
    within(
        "the short address follows the rename",
        Instant::now(),
        || async {
            let l = rhea_link().await?;
            Ok(l["handle"] == "rhea-sky"
                && l["last_error"].is_null()
                && person_url(&api.sys, "rhea-s").await?.as_deref()
                    == Some("https://ever.co/@rhea-sky"))
        },
    )
    .await?;
    // the seller workspace is replaced while a push calls Ever Now, and then the link is re-adopted to another
    // account: Ever Now answers (a rename included) for the account the link no longer holds, and nothing of that
    // answer is recorded on the link (no mirror, sync row, address, state or rename)
    let rhea_link_id: uuid::Uuid =
        sqlx::query_scalar("SELECT id FROM ever_now_profile_links WHERE handle = 'rhea-sky'")
            .fetch_one(&api.sys)
            .await?;
    let (rhea_account, rhea_provider): (String, uuid::Uuid) = sqlx::query_as(
        "SELECT ever_now_account_ref, provider_id FROM ever_now_profile_links WHERE id = $1",
    )
    .bind(rhea_link_id)
    .fetch_one(&api.sys)
    .await?;
    within("no push of the person runs", Instant::now(), || {
        no_push_pending(&api.sys, rhea_link_id)
    })
    .await?;
    let before = recorded(&api.sys, rhea_link_id).await?;
    ensure!(
        before["sync"]["external_id"] == json!(rhea_account),
        "the person has a sync row to keep: {before}"
    );
    ensure!(
        fake.rename_handle("rhea-sky", "rhea-sea"),
        "renamed while the workspace is replaced"
    );
    let back_on_its_account = || async {
        sqlx::query(
            "UPDATE ever_now_profile_links SET ever_now_account_ref = $2, profile_url = $3, sync_state = 'active' \
             WHERE id = $1",
        )
        .bind(rhea_link_id)
        .bind(&rhea_account)
        .bind(format!("{now_url}/@rhea-sky"))
        .execute(&api.sys)
        .await
    };
    for (meanwhile, what) in [
        (REPLACED, "replaced, waiting for its account"),
        (READOPTED, "re-adopted to another account"),
    ] {
        let (outcome, left, after) =
            push_while_moved(&api.sys, &now_url, rhea_link_id, meanwhile).await?;
        ensure!(
            outcome == "moved" && after == left,
            "a link {what} during the push keeps what the move left ({outcome}):\n  left  {left}\n  after {after}"
        );
        ensure!(
            after["sync"] == before["sync"] && after["mirror"] == before["mirror"],
            "{what}: the sync row and the price mirror are untouched: {after}"
        );
        ensure!(
            after["link"]["handle"] == "rhea-sky"
                && person_url(&api.sys, "rhea-s").await?.as_deref()
                    == Some("https://ever.co/@rhea-sky"),
            "{what}: no rename: {after}"
        );
        if meanwhile == REPLACED {
            let mut c = api.sys.acquire().await?;
            let waiting =
                ever_ops_domain_catalog::evernow::awaiting_account(&mut c, rhea_provider).await?;
            ensure!(
                after["link"]["sync_state"] == "requested"
                    && after["link"]["profile_url"].is_null()
                    && waiting.iter().any(|h| h == "rhea-sky"),
                "the replaced link still waits for its account: {waiting:?} {after}"
            );
        }
        back_on_its_account().await?;
    }
    // the link back on the account it held: the next push follows the rename
    pull_rhea().await?;
    within(
        "the rename follows on the account the link holds",
        Instant::now(),
        || async {
            Ok(rhea_link().await?["handle"] == "rhea-sea"
                && person_url(&api.sys, "rhea-s").await?.as_deref()
                    == Some("https://ever.co/@rhea-sea"))
        },
    )
    .await?;

    // ── coverage of the Ever Now operations ─────────────────────────────────────────────────────
    // (the sales of purchases in prove their coverage in `ever_now_sales`)
    let uncovered = api.contract.uncovered_where(|o| {
        o.template.contains("/ever-now") && !o.template.contains("/ever-now/sales")
    });
    ensure!(
        uncovered.is_empty(),
        "Ever Now operations never exercised: {uncovered:?}"
    );
    api.world.db.drop_database().await?;
    Ok(())
}
