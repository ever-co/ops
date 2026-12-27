// SPDX-License-Identifier: Apache-2.0
//! Linking the real seller workspace on a database whose provider is already listed on another one
//! (`docs/specs/now-sync-spec.md` §6.3): `ever-ops-admin ever-now link-workspace --replace <old id>`.
//!
//! The case that found it: Ever Ops dev carries the demo seed, which puts Sample Agency on a placeholder workspace
//! `ws-sample-agency` and lists two of its profiles there. The first link of the real workspace was refused —
//! "unlist them before linking another one" — and nothing in the product unlists.
//!
//! - without `--replace` the link is refused, and says how; `--replace` of a workspace the provider is not
//!   linked to, or of the one being linked, is refused too;
//! - `--replace` is refused while the old workspace still has open sales (a sale imported from it whose
//!   engagement runs, a sale still pending, an event from it not applied yet) — also when one arrives between
//!   the plan and the store; a sale that is over (cancelled, unmatched) does not hold it;
//! - with it the listings **move** in the link's transaction: the same rows (and the engagement bought on one),
//!   now on the new workspace, without the placeholder's accounts, waiting for theirs; the move is audited;
//! - running the same command again moves nothing and audits nothing (before and after `adopt`);
//! - `adopt` attaches the accounts the real workspace holds to those very rows (a person by its slug, whatever
//!   handle the placeholder had), links the rest as before, and a second run changes nothing;
//! - the read-back then mirrors the real listings; another provider's listings are never touched.
//!
//! And the control: a database without the demo seed (the `sample-agency` seed and the builtin roster import) lists
//! nothing, so its first link needs no `--replace`.

use anyhow::{Context, Result, ensure};
use ever_ops_db::BackupAck;
use ever_ops_db::seeds::{self, SeedOptions, SeedSet};
use ever_ops_domain_catalog::evernow as link;
use ever_ops_domain_catalog::roster::{self, ImportOptions};
use ever_ops_evernow_api::SellerWorkspaceApi;
use ever_ops_plugin_evernow::EverNowHttp;
use ever_ops_plugin_evernow_fake::server::{FakeEverNow, SCOPES};
use ever_ops_test_utils::TestDb;
use sqlx::Row as _;
use uuid::Uuid;

const KEK: &str = "4b454b4b454b4b454b4b454b4b454b4b454b4b454b4b454b4b454b4b454b4b45";
const OWNER: &str = "owner@sample-agency.example.test";

/// A provider's link as the test reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Listing {
    id: Uuid,
    handle: String,
    account: Option<String>,
    workspace: String,
    state: String,
    made_by: Option<String>,
    payout_to: String,
}

async fn listings(sys: &sqlx::PgPool, provider: Uuid) -> Result<Vec<Listing>> {
    let rows = sqlx::query(
        "SELECT id, handle::text AS handle, ever_now_account_ref, workspace_ref, sync_state, created_by_job, \
           payout_destination FROM ever_now_profile_links WHERE provider_id = $1 ORDER BY handle",
    )
    .bind(provider)
    .fetch_all(sys)
    .await?;
    rows.iter()
        .map(|r| {
            Ok(Listing {
                id: r.try_get("id")?,
                handle: r.try_get("handle")?,
                account: r.try_get("ever_now_account_ref")?,
                workspace: r.try_get("workspace_ref")?,
                state: r.try_get("sync_state")?,
                made_by: r.try_get("created_by_job")?,
                payout_to: r.try_get("payout_destination")?,
            })
        })
        .collect()
}

/// The `ever_now.workspace_replaced` audit rows of a provider: `(actor kind, actor, before, after)`.
async fn replace_audits(
    sys: &sqlx::PgPool,
    provider: Uuid,
) -> Result<Vec<(String, String, serde_json::Value, serde_json::Value)>> {
    Ok(sqlx::query_as(
        "SELECT actor_kind::text, actor_id, before, after FROM audit_events \
         WHERE provider_id = $1 AND action = 'ever_now.workspace_replaced' ORDER BY at, id",
    )
    .bind(provider)
    .fetch_all(sys)
    .await?)
}

async fn migrated() -> Result<(TestDb, sqlx::PgPool)> {
    let db = TestDb::create().await?;
    let owner = ever_ops_db::connect(&db.owner_url, 1, "test:migrate").await?;
    ever_ops_db::migrate(&owner, BackupAck::None).await?;
    owner.close().await;
    let sys = ever_ops_db::connect(&db.worker_url, 4, "test:link-replace").await?;
    Ok((db, sys))
}

/// Ever Now (the fake) on a free port: its base URL and the handle to it.
async fn ever_now() -> Result<(String, FakeEverNow)> {
    let probe = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let now_url = format!("http://{}", probe.local_addr()?);
    let fake = FakeEverNow::new(&now_url);
    let router = fake.router();
    tokio::spawn(async move {
        let _ = axum::serve(probe, router).await;
    });
    Ok((now_url, fake))
}

fn settings() -> Result<link::EverNowSettings> {
    Ok(link::EverNowSettings {
        kek: ever_ops_auth::sealed::SealKey::parse(KEK)?,
        instance_url: "http://localhost:3000".to_owned(),
    })
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn a_provider_listed_on_a_placeholder_workspace_links_the_real_one() -> Result<()> {
    // the dev database: migrated, with the demo seed
    let (db, sys) = migrated().await?;
    seeds::apply(&sys, SeedSet::Demo, &SeedOptions::default()).await?;
    let provider: Uuid =
        sqlx::query_scalar("SELECT id FROM providers WHERE slug = 'sample-agency'")
            .fetch_one(&sys)
            .await?;
    let before = listings(&sys, provider).await?;
    ensure!(
        before
            .iter()
            .map(|l| (
                l.handle.as_str(),
                l.account.as_deref(),
                l.workspace.as_str(),
                l.state.as_str()
            ))
            .collect::<Vec<_>>()
            == [
                (
                    "agency-lead",
                    Some("acct-agency-lead"),
                    "ws-sample-agency",
                    "active"
                ),
                (
                    "jigsaw-squad",
                    Some("acct-jigsaw-squad"),
                    "ws-sample-agency",
                    "active"
                ),
            ],
        "the demo seed lists two Sample Agency profiles on the placeholder workspace: {before:?}"
    );
    let (rhea_link, squad_link) = (before[0].id, before[1].id);
    let demo_agency: Uuid =
        sqlx::query_scalar("SELECT id FROM providers WHERE slug = 'demo-agency'")
            .fetch_one(&sys)
            .await?;
    let others_before = listings(&sys, demo_agency).await?;
    let globex: (Uuid, Uuid, Option<Uuid>) = sqlx::query_as(
        "SELECT id, org_id, ever_now_profile_link_id FROM engagements WHERE code = 'GLOBEX-01' AND provider_id = $1",
    )
    .bind(provider)
    .fetch_one(&sys)
    .await?;
    ensure!(
        globex.2 == Some(squad_link),
        "an engagement was bought on the team's listing"
    );
    let globex_pool: Uuid = sqlx::query_scalar(
        "SELECT id FROM entitlement_pools WHERE engagement_id = $1 AND kind = 'ever_now_slot'",
    )
    .bind(globex.0)
    .fetch_one(&sys)
    .await?;

    // Ever Now: the real workspace, holding the accounts its own roster import made (handles = slugs)
    let (now_url, fake) = ever_now().await?;
    let (ws, credential) = fake.open_workspace("Sample Agency", "own", &SCOPES);
    let client = EverNowHttp::new(&now_url, &credential).map_err(|e| anyhow::anyhow!("{e}"))?;
    for (handle, kind) in [
        ("jigsaw-squad", "team"),
        ("rhea-s", "human"),
        ("keel-vireo", "agent"),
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
    let settings = settings()?;
    let input: link::LinkWorkspace = serde_json::from_value(
        serde_json::json!({ "workspace_ref": ws, "credential": credential }),
    )?;
    let plan = |replace: Option<&'static str>| {
        let (sys, ws) = (sys.clone(), ws.clone());
        async move {
            let mut conn = sys.acquire().await?;
            Ok::<_, anyhow::Error>(link::link_plan(&mut conn, provider, &ws, replace).await)
        }
    };
    let refused = |replace: Option<&'static str>| {
        let plan = plan(replace);
        async move {
            Ok::<_, anyhow::Error>(
                plan.await?
                    .err()
                    .with_context(|| {
                        format!("the plan with --replace {replace:?} must be refused")
                    })?
                    .to_string(),
            )
        }
    };

    // ── without --replace: refused, and the refusal says what to do ──────────────────────────────
    let why = refused(None).await?;
    ensure!(
        why.contains("2 profile(s) are listed on seller workspace `ws-sample-agency`")
            && why.contains("--replace ws-sample-agency"),
        "{why}"
    );
    // a workspace the provider is not linked to is nothing to replace; neither is the new one itself
    for wrong in ["ws-demo-agency", "ws-nowhere"] {
        let why = refused(Some(wrong)).await?;
        ensure!(
            why.contains("is linked to seller workspace `ws-sample-agency`, not to"),
            "{why}"
        );
    }
    let why = {
        let mut conn = sys.acquire().await?;
        link::link_plan(&mut conn, provider, &ws, Some(&ws))
            .await
            .err()
            .context("--replace of the workspace being linked must be refused")?
            .to_string()
    };
    ensure!(why.contains("is the workspace being linked"), "{why}");

    // ── open sales of the old workspace hold it: what is left of them arrives only from there ───────
    sqlx::query(
        "INSERT INTO ever_now_sales (slot_id, provider_id, workspace_ref, state, profile_link_id, org_id, engagement_id, \
           pool_id, minutes) VALUES ('slot-running', $1, 'ws-sample-agency', 'imported', $2, $3, $4, $5, 1200)",
    )
    .bind(provider)
    .bind(squad_link)
    .bind(globex.1)
    .bind(globex.0)
    .bind(globex_pool)
    .execute(&sys)
    .await?;
    sqlx::query(
        "INSERT INTO ever_now_sales (slot_id, provider_id, workspace_ref, state) \
         VALUES ('slot-waiting', $1, 'ws-sample-agency', 'pending')",
    )
    .bind(provider)
    .execute(&sys)
    .await?;
    // sales that are over hold nothing: unmatched, and another workspace's
    sqlx::query(
        "INSERT INTO ever_now_sales (slot_id, provider_id, workspace_ref, state, problem) \
         VALUES ('slot-nobody', $1, 'ws-sample-agency', 'unmatched', 'no such profile'), \
                ('slot-elsewhere', $1, 'ws-older', 'pending', NULL)",
    )
    .bind(provider)
    .execute(&sys)
    .await?;
    let inbox: i64 = sqlx::query_scalar(
        "INSERT INTO webhook_inbox (source, provider_id, source_event, event_type, signature_ok, raw) \
         VALUES ('ever_now', $1, 'ever_now:ws-sample-agency:evt-late', 'time.slot_started', true, '{}') RETURNING id",
    )
    .bind(provider)
    .fetch_one(&sys)
    .await?;
    let why = refused(Some("ws-sample-agency")).await?;
    ensure!(
        why.contains("seller workspace `ws-sample-agency` cannot be replaced yet")
            && why.contains("sale `slot-running` (engagement GLOBEX-01, active)")
            && why.contains("sale `slot-waiting` (pending")
            && why.contains("1 event(s) from it the worker has not applied yet")
            && !why.contains("slot-nobody")
            && !why.contains("slot-elsewhere"),
        "{why}"
    );
    sqlx::query(
        "UPDATE ever_now_sales SET cancelled_at = now(), cancel_reason = 'buyer_cancelled' \
         WHERE slot_id IN ('slot-running', 'slot-waiting')",
    )
    .execute(&sys)
    .await?;
    sqlx::query("UPDATE webhook_inbox SET acknowledged_at = now() WHERE id = $1")
        .bind(inbox)
        .execute(&sys)
        .await?;
    ensure!(
        listings(&sys, provider).await? == before
            && replace_audits(&sys, provider).await?.is_empty(),
        "a refused link changes nothing"
    );
    ensure!(
        client
            .webhooks()
            .await
            .map_err(|e| anyhow::anyhow!("{e}"))?
            .is_empty(),
        "a refused plan registers nothing on Ever Now"
    );

    let scope = ever_ops_core::principal::TenantScope {
        org_ids: Vec::new(),
        provider_ids: vec![provider],
    };
    // the CLI's three steps: the plan, Ever Now, the store (one transaction)
    let store = |plan: link::LinkPlan| {
        let (sys, input, settings, scope, client) = (
            sys.clone(),
            input.clone(),
            settings.clone(),
            scope.clone(),
            &client,
        );
        async move {
            let remote = link::link_remote(client, plan, "http://127.0.0.1:9", &input)
                .await
                .map_err(|e| anyhow::anyhow!("{e}"))?;
            let mut tx = ever_ops_db::tenant_tx(&sys, &scope).await?;
            let done = link::link_store(&mut tx, provider, None, &settings.kek, &input, remote)
                .await
                .map_err(|e| anyhow::anyhow!("{e}"))?;
            tx.commit().await?;
            Ok::<_, anyhow::Error>(done)
        }
    };
    let link_it = |replace: Option<&'static str>| {
        let (plan, store) = (plan(replace), &store);
        async move {
            let plan = plan.await?.map_err(|e| anyhow::anyhow!("{e}"))?;
            store(plan).await
        }
    };

    // ── a sale that arrives between the plan and the store is seen in the store's transaction ──────
    let early = plan(Some("ws-sample-agency"))
        .await?
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    sqlx::query(
        "INSERT INTO ever_now_sales (slot_id, provider_id, workspace_ref, state) \
         VALUES ('slot-racing', $1, 'ws-sample-agency', 'pending')",
    )
    .bind(provider)
    .execute(&sys)
    .await?;
    let why = store(early)
        .await
        .err()
        .context("a sale that arrived after the plan must stop the store")?
        .to_string();
    ensure!(
        why.contains("cannot be replaced yet") && why.contains("sale `slot-racing`"),
        "{why}"
    );
    let still_old: Option<String> =
        sqlx::query_scalar("SELECT ever_now_workspace_ref FROM providers WHERE id = $1")
            .bind(provider)
            .fetch_one(&sys)
            .await?;
    ensure!(
        still_old.as_deref() == Some("ws-sample-agency")
            && listings(&sys, provider).await? == before
            && replace_audits(&sys, provider).await?.is_empty(),
        "the refused store rolled back: the provider, its listings, no audit"
    );
    sqlx::query(
        "UPDATE ever_now_sales SET cancelled_at = now(), cancel_reason = 'capture_declined' \
         WHERE slot_id = 'slot-racing'",
    )
    .execute(&sys)
    .await?;

    // ── with --replace: the listings move with the link, in its transaction ──────────────────────
    let (linked, replaced) = link_it(Some("ws-sample-agency")).await?;
    ensure!(
        linked.linked && linked.workspace_ref.as_deref() == Some(ws.as_str()),
        "{linked:?}"
    );
    let replaced = replaced.context("the link replaced ws-sample-agency")?;
    ensure!(
        replaced.workspace_ref == "ws-sample-agency"
            && replaced
                .moved
                .iter()
                .map(|m| (
                    m.handle.as_str(),
                    m.account_on_replaced_workspace.as_deref()
                ))
                .collect::<Vec<_>>()
                == [
                    ("agency-lead", Some("acct-agency-lead")),
                    ("jigsaw-squad", Some("acct-jigsaw-squad"))
                ],
        "what moved is answered: {replaced:?}"
    );
    let payee: String = sqlx::query_scalar("SELECT ever_now_payee FROM providers WHERE id = $1")
        .bind(provider)
        .fetch_one(&sys)
        .await?;
    ensure!(
        payee == "workspace_owner",
        "the new workspace pays its owner: {payee}"
    );
    let moved = listings(&sys, provider).await?;
    ensure!(
        moved.len() == 2
            && moved
                .iter()
                .zip(&before)
                .all(|(now, was)| now.id == was.id && now.handle == was.handle)
            && moved.iter().all(|l| l.workspace == ws
                && l.account.is_none()
                && l.state == "requested"
                && l.made_by.as_deref() == Some("ever_now.replace_workspace")
                && l.payout_to == payee),
        "the same rows, on the new workspace, waiting for their accounts: {moved:?}"
    );
    let audits = replace_audits(&sys, provider).await?;
    ensure!(audits.len() == 1, "one audit row: {audits:?}");
    let (actor_kind, actor, was, now) = &audits[0];
    ensure!(
        actor_kind == "system"
            && actor == "cli:ever-now link-workspace"
            && was["workspace_ref"] == "ws-sample-agency"
            && was["listings"]
                == serde_json::json!([
                    { "handle": "agency-lead", "account_on_replaced_workspace": "acct-agency-lead" },
                    { "handle": "jigsaw-squad", "account_on_replaced_workspace": "acct-jigsaw-squad" },
                ])
            && now["workspace_ref"] == ws.as_str()
            && now["listings"] == serde_json::json!(["agency-lead", "jigsaw-squad"]),
        "the audit names from where, what moved and the accounts it had: {audits:?}"
    );
    {
        let mut conn = sys.acquire().await?;
        ensure!(
            link::awaiting_account(&mut conn, provider).await? == ["agency-lead", "jigsaw-squad"],
            "both wait for an account"
        );
    }
    let still: Option<Uuid> =
        sqlx::query_scalar("SELECT ever_now_profile_link_id FROM engagements WHERE id = $1")
            .bind(globex.0)
            .fetch_one(&sys)
            .await?;
    ensure!(
        still == Some(squad_link),
        "the engagement bought on the listing keeps it"
    );
    let kept: Vec<(String, String)> = sqlx::query_as(
        "SELECT slot_id, workspace_ref FROM ever_now_sales WHERE provider_id = $1 ORDER BY slot_id",
    )
    .bind(provider)
    .fetch_all(&sys)
    .await?;
    ensure!(
        kept.iter().all(|(slot, w)| w
            == if slot == "slot-elsewhere" {
                "ws-older"
            } else {
                "ws-sample-agency"
            })
            && kept.len() == 5,
        "the sales stay what they were, on their workspace: {kept:?}"
    );
    ensure!(
        listings(&sys, demo_agency).await? == others_before && others_before.len() == 4,
        "another provider's listings are not touched: {others_before:?}"
    );

    // ── the same command again: nothing to replace, nothing moves, nothing is audited ───────────────
    let (_, again) = link_it(Some("ws-sample-agency")).await?;
    ensure!(
        again.is_none()
            && listings(&sys, provider).await? == moved
            && replace_audits(&sys, provider).await?.len() == 1,
        "a second run is a no-op: {again:?}"
    );

    // ── adopt: the real accounts are attached to those very rows ─────────────────────────────────
    let base = now_url.clone();
    let connect = move |credential: &str| -> Result<
        Box<dyn SellerWorkspaceApi>,
        ever_ops_evernow_api::EverNowError,
    > { Ok(Box::new(EverNowHttp::new(&base, credential)?)) };
    let mut done = link::adopt(&sys, &settings, &connect, provider, &now_url)
        .await
        .map_err(|e| anyhow::anyhow!("{e:?}"))?;
    done.linked.sort();
    ensure!(
        done.linked == ["jigsaw-squad", "keel-vireo", "rhea-s"]
            && done.conflicts.is_empty()
            && done.already.is_empty()
            && done.unmatched.is_empty(),
        "{done:?}"
    );
    let adopted = listings(&sys, provider).await?;
    let by_handle = |h: &str| adopted.iter().find(|l| l.handle == h);
    let (squad, rhea, keel) = (
        by_handle("jigsaw-squad").context("jigsaw-squad")?,
        by_handle("rhea-s").context("rhea-s")?,
        by_handle("keel-vireo").context("keel-vireo")?,
    );
    ensure!(
        adopted.len() == 3
            && squad.id == squad_link
            && rhea.id == rhea_link
            && ![squad_link, rhea_link].contains(&keel.id),
        "the team and the person keep their rows (the person under Ever Now's handle, not the placeholder's); \
         the agent gets a new one: {adopted:?}"
    );
    ensure!(
        adopted.iter().all(|l| l.workspace == ws
            && l.account
                .as_deref()
                .is_some_and(|a| !a.starts_with("acct-"))
            && l.state == "active"
            && l.made_by.as_deref() == Some("ever_now.adopt")),
        "every listing names its account on the real workspace: {adopted:?}"
    );
    let again = link::adopt(&sys, &settings, &connect, provider, &now_url)
        .await
        .map_err(|e| anyhow::anyhow!("{e:?}"))?;
    ensure!(
        again.linked.is_empty() && again.already.len() == 3 && again.conflicts.is_empty(),
        "a second adopt changes nothing: {again:?}"
    );
    ensure!(
        listings(&sys, provider).await? == adopted,
        "… in the database either"
    );

    // ── the real listings are mirrored; the placeholder's price is history ───────────────────────
    let read = link::read_back(&sys, &settings, &connect, provider)
        .await
        .map_err(|e| anyhow::anyhow!("{e:?}"))?;
    ensure!(read.read == 3 && read.failed.is_empty(), "{read:?}");
    let newest: String = sqlx::query_scalar(
        "SELECT source_version FROM ever_now_price_mirror WHERE profile_link_id = $1 AND provider_id = $2 \
         ORDER BY read_at DESC, id DESC LIMIT 1",
    )
    .bind(squad_link)
    .bind(provider)
    .fetch_one(&sys)
    .await?;
    ensure!(
        newest != "rev-1",
        "the team's newest mirror row is the real listing"
    );

    // ── the whole command again after adopt (a rotated credential): it moves and audits nothing ──────
    let (_, again) = link_it(Some("ws-sample-agency")).await?;
    ensure!(
        again.is_none()
            && listings(&sys, provider).await? == adopted
            && replace_audits(&sys, provider).await?.len() == 1,
        "a re-run after adopt is a no-op: {again:?}"
    );
    let live: Vec<_> = client
        .webhooks()
        .await
        .map_err(|e| anyhow::anyhow!("{e}"))?
        .into_iter()
        .filter(ever_ops_evernow_api::WebhookEndpoint::live)
        .collect();
    ensure!(live.len() == 1, "one live endpoint: {live:?}");

    sys.close().await;
    db.drop_database().await.context("drop")?;
    Ok(())
}

/// The control: what a fresh hosted database holds (the `sample-agency` seed, then the builtin roster import) lists
/// nothing on any workspace, so the first link of the real one needs no `--replace` — and has nothing to replace.
#[tokio::test]
async fn a_database_without_the_demo_seed_links_its_first_workspace_without_replace() -> Result<()>
{
    let (db, sys) = migrated().await?;
    seeds::apply(
        &sys,
        SeedSet::SampleAgency,
        &SeedOptions {
            owner_email: Some(OWNER.to_owned()),
            ..SeedOptions::default()
        },
    )
    .await?;
    let sample_agency = roster::parse(include_str!("../../cli/rosters/sample-agency.toml"))?;
    roster::import(
        &sys,
        &sample_agency,
        &ImportOptions {
            owner_email: Some(OWNER.to_owned()),
            releases: Vec::new(),
        },
        false,
    )
    .await?;
    let (provider, workspace): (Uuid, Option<String>) = sqlx::query_as(
        "SELECT id, ever_now_workspace_ref FROM providers WHERE slug = 'sample-agency'",
    )
    .fetch_one(&sys)
    .await?;
    let listed: i64 = sqlx::query_scalar("SELECT count(*) FROM ever_now_profile_links")
        .fetch_one(&sys)
        .await?;
    ensure!(
        workspace.is_none() && listed == 0,
        "neither the seed nor the roster import links a workspace or lists a profile: {workspace:?}, {listed}"
    );

    let (now_url, fake) = ever_now().await?;
    let (ws, credential) = fake.open_workspace("Sample Agency", "own", &SCOPES);
    let client = EverNowHttp::new(&now_url, &credential).map_err(|e| anyhow::anyhow!("{e}"))?;
    let input: link::LinkWorkspace = serde_json::from_value(
        serde_json::json!({ "workspace_ref": ws, "credential": credential }),
    )?;
    let why = {
        let mut conn = sys.acquire().await?;
        link::link_plan(&mut conn, provider, &ws, Some("ws-sample-agency"))
            .await
            .err()
            .context("nothing to replace on a fresh database")?
            .to_string()
    };
    ensure!(
        why.contains("linked to no seller workspace, not to `ws-sample-agency`"),
        "{why}"
    );
    let plan = {
        let mut conn = sys.acquire().await?;
        link::link_plan(&mut conn, provider, &ws, None)
            .await
            .map_err(|e| anyhow::anyhow!("the first link needs no --replace: {e}"))?
    };
    let remote = link::link_remote(&client, plan, "http://127.0.0.1:9", &input)
        .await
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    let scope = ever_ops_core::principal::TenantScope {
        org_ids: Vec::new(),
        provider_ids: vec![provider],
    };
    let mut tx = ever_ops_db::tenant_tx(&sys, &scope).await?;
    let (linked, replaced) =
        link::link_store(&mut tx, provider, None, &settings()?.kek, &input, remote)
            .await
            .map_err(|e| anyhow::anyhow!("{e}"))?;
    tx.commit().await?;
    ensure!(
        linked.linked && linked.workspace_ref.as_deref() == Some(ws.as_str()) && replaced.is_none(),
        "{linked:?} {replaced:?}"
    );
    ensure!(
        replace_audits(&sys, provider).await?.is_empty(),
        "a first link replaces nothing"
    );

    sys.close().await;
    db.drop_database().await.context("drop")?;
    Ok(())
}
