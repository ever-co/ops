// SPDX-License-Identifier: Apache-2.0
//! Seeds (data-model §9; testing-strategy §3.5, §9): the SQL seed sets of `ever_ops_db::seeds`.
//! - `demo_seed_is_idempotent_and_deterministic` — a second run changes NOTHING (every column of every table compared,
//!   timestamps included); two fresh databases seeded on the same build end identical apart from the timestamps the
//!   database assigns itself (columns whose default is `now()`); the demo money reconciles: the ledger chain verifies
//!   (R7), every unit balances (R1), pool minutes in the ledger equal the pools' remaining + provisional minutes (R2),
//!   the pass-through clearing accounts are zero (R8), Sample Agency's payable equals its draft payout statement, and
//!   the per-member team and Jigsaw Squad are publishable.
//! - `sample_agency_seed_matches_the_roster` — 8 humans, 25 agents (all operated, `0.0.0` releases blocked), 5 teams
//!   with 13 agent seats, no price anywhere; refused without the owner's e-mail.
//! - `scale_seed_is_deterministic_at_a_small_factor` — the load-test corpus at factor 0.0004, run twice.

use std::collections::BTreeMap;

use ever_ops_db::BackupAck;
use ever_ops_db::seeds::{self, SeedOptions, SeedSet};
use ever_ops_test_utils::TestDb;
use sqlx::{Connection, PgConnection, Row};

async fn migrated() -> anyhow::Result<TestDb> {
    let db = TestDb::create().await?;
    let owner = ever_ops_db::connect(&db.owner_url, 1, "test:migrate").await?;
    ever_ops_db::migrate(&owner, BackupAck::None).await?;
    owner.close().await;
    Ok(db)
}

async fn seed(db: &TestDb, set: SeedSet, options: &SeedOptions) -> anyhow::Result<()> {
    let pool = ever_ops_db::connect(&db.worker_url, 1, "test:seed").await?;
    seeds::apply(&pool, set, options).await?;
    pool.close().await;
    Ok(())
}

/// One md5 per table over its rows (sorted). `stable` leaves out the columns the database fills with `now()`.
async fn fingerprint(url: &str, stable: bool) -> anyhow::Result<BTreeMap<String, String>> {
    let mut conn = PgConnection::connect(url).await?;
    let cols = sqlx::query(
        "SELECT c.table_name::text AS t, \
                string_agg(quote_ident(c.column_name), ', ' ORDER BY c.ordinal_position) \
                  FILTER (WHERE NOT $1 OR coalesce(c.column_default, '') NOT ILIKE '%now()%') AS cols \
         FROM information_schema.columns c JOIN information_schema.tables t \
           ON t.table_schema = c.table_schema AND t.table_name = c.table_name AND t.table_type = 'BASE TABLE' \
         WHERE c.table_schema = 'public' AND c.table_name <> '_sqlx_migrations' GROUP BY 1 ORDER BY 1",
    )
    .bind(stable)
    .fetch_all(&mut conn)
    .await?;
    let mut out = BTreeMap::new();
    for r in cols {
        let table: String = r.try_get("t")?;
        let list: Option<String> = r.try_get("cols")?;
        let Some(list) = list else { continue };
        let sql = format!(
            "SELECT count(*)::text || ':' || md5(coalesce(string_agg(x::text, E'\\n' ORDER BY x::text), '')) \
             FROM (SELECT {list} FROM \"{table}\") x"
        );
        let fp: String = sqlx::query_scalar(sqlx::AssertSqlSafe(sql))
            .fetch_one(&mut conn)
            .await?;
        out.insert(table, fp);
    }
    conn.close().await?;
    Ok(out)
}

fn diff(a: &BTreeMap<String, String>, b: &BTreeMap<String, String>) -> Vec<String> {
    a.iter()
        .filter(|(k, v)| b.get(*k) != Some(*v))
        .map(|(k, v)| format!("{k}: {v} vs {:?}", b.get(k)))
        .collect()
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn demo_seed_is_idempotent_and_deterministic() -> anyhow::Result<()> {
    let a = migrated().await?;
    seed(&a, SeedSet::Demo, &SeedOptions::default()).await?;
    let first = fingerprint(&a.admin_url, false).await?;
    seed(&a, SeedSet::Demo, &SeedOptions::default()).await?;
    let again = fingerprint(&a.admin_url, false).await?;
    let changed = diff(&first, &again);
    assert!(
        changed.is_empty(),
        "a second demo run changed rows:\n  {}",
        changed.join("\n  ")
    );
    let seeded = first.values().filter(|v| !v.starts_with("0:")).count();
    assert!(seeded >= 94, "the demo set fills too few tables ({seeded})");

    let b = migrated().await?;
    seed(&b, SeedSet::Demo, &SeedOptions::default()).await?;
    let stable_a = fingerprint(&a.admin_url, true).await?;
    let stable_b = fingerprint(&b.admin_url, true).await?;
    let differs = diff(&stable_a, &stable_b);
    assert!(
        differs.is_empty(),
        "two fresh databases differ after the demo seed:\n  {}",
        differs.join("\n  ")
    );

    // the demo money reconciles (billing spec §6.7)
    let mut conn = PgConnection::connect(&a.worker_url).await?;
    let broken: i64 = sqlx::query_scalar("SELECT count(*) FROM ledger_verify_chain()")
        .fetch_one(&mut conn)
        .await?;
    assert_eq!(broken, 0, "R7: the ledger chain verifies");
    let unbalanced: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM (SELECT currency FROM ledger_posting GROUP BY currency HAVING sum(amount_minor) <> 0) x",
    )
    .fetch_one(&mut conn)
    .await?;
    assert_eq!(unbalanced, 0, "R1: every unit sums to zero");
    let r2: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM (SELECT ep.id FROM entitlement_pools ep \
           JOIN ledger_account a ON a.key = 'min:pool:' || ep.id JOIN ledger_posting p ON p.account_id = a.id \
           WHERE ep.minutes_total IS NOT NULL GROUP BY ep.id \
           HAVING -sum(p.amount_minor) <> ep.minutes_remaining + coalesce((SELECT sum(minutes) FROM pool_consumptions c \
             WHERE c.pool_id = ep.id AND c.status = 'provisional'), 0)) x",
    )
    .fetch_one(&mut conn)
    .await?;
    assert_eq!(
        r2, 0,
        "R2: pool minutes in the ledger = remaining + provisional"
    );
    let r8: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM (SELECT a.key FROM ledger_posting p JOIN ledger_account a ON a.id = p.account_id \
           WHERE a.key LIKE 'rev:provider_services:%' OR a.key = 'exp:channel_fee:ever' GROUP BY a.key \
           HAVING sum(p.amount_minor) <> 0) x",
    )
    .fetch_one(&mut conn)
    .await?;
    assert_eq!(
        r8, 0,
        "R8 / R9: the pass-through clearing accounts are zero"
    );
    let (payable, statement): (i64, i64) = sqlx::query_as(
        "SELECT (-sum(p.amount_minor))::bigint, \
                (SELECT closing_payable_minor FROM payout_statements s WHERE s.provider_id = a.provider_id) \
         FROM ledger_posting p JOIN ledger_account a ON a.id = p.account_id \
         WHERE a.key = 'provider:payable:' || md5('ever-ops-seed:provider:sample-agency')::uuid GROUP BY a.provider_id",
    )
    .fetch_one(&mut conn)
    .await?;
    assert_eq!(
        payable, statement,
        "Sample Agency's payable equals its payout statement's closing figure"
    );
    let not_publishable: Vec<String> = sqlx::query_scalar(
        "SELECT slug FROM teams WHERE slug IN ('demo-mixed', 'jigsaw-squad') AND cardinality(teams_publishable(id)) > 0",
    )
    .fetch_all(&mut conn)
    .await?;
    assert!(
        not_publishable.is_empty(),
        "demo teams must be publishable: {not_publishable:?}"
    );
    let modes: Vec<String> =
        sqlx::query_scalar("SELECT DISTINCT gate_mode::text FROM engagements ORDER BY 1")
            .fetch_all(&mut conn)
            .await?;
    assert_eq!(
        modes,
        ["buyer_approves", "no_gate", "provider_decides"],
        "one engagement per gate mode"
    );
    conn.close().await?;
    a.drop_database().await?;
    b.drop_database().await?;
    Ok(())
}

#[tokio::test]
async fn sample_agency_seed_matches_the_roster() -> anyhow::Result<()> {
    let db = migrated().await?;
    let pool = ever_ops_db::connect(&db.worker_url, 1, "test:seed").await?;
    let refused = seeds::apply(&pool, SeedSet::SampleAgency, &SeedOptions::default()).await;
    assert!(
        refused
            .as_ref()
            .is_err_and(|e| e.to_string().contains("needs the owner")),
        "sample-agency without an owner e-mail must be refused: {refused:?}"
    );
    let options = SeedOptions {
        owner_email: Some("owner@sample-agency.example.test".to_owned()),
        ..SeedOptions::default()
    };
    seeds::apply(&pool, SeedSet::SampleAgency, &options).await?;
    pool.close().await;

    let mut conn = PgConnection::connect(&db.worker_url).await?;
    let row = sqlx::query(
        "SELECT (SELECT count(*) FROM people) AS people, (SELECT count(*) FROM agent_profiles WHERE managed) AS operated, \
                (SELECT count(*) FROM agent_profiles) AS agents, \
                (SELECT count(*) FROM agent_releases WHERE status = 'blocked') AS blocked, \
                (SELECT count(*) FROM teams WHERE billing_mode = 'team_rate' AND concurrency = 1) AS teams, \
                (SELECT count(*) FROM team_members WHERE member_kind = 'agent') AS seats, \
                (SELECT count(*) FROM operator_certifications) AS certs, \
                (SELECT count(*) FROM ever_now_price_mirror) AS prices, \
                (SELECT count(*) FROM provider_members WHERE role IN ('provider_owner', 'operator')) AS members",
    )
    .fetch_one(&mut conn)
    .await?;
    let get = |c: &str| row.try_get::<i64, _>(c);
    assert_eq!(get("people")?, 8, "the 8 humans");
    assert_eq!(
        (get("agents")?, get("operated")?),
        (25, 25),
        "25 agents, all operated"
    );
    assert_eq!(get("blocked")?, 25, "every agent waits for a real release");
    assert_eq!(
        (get("teams")?, get("seats")?),
        (5, 13),
        "5 launch teams, 13 agent seats"
    );
    assert_eq!(
        get("certs")?,
        26,
        "default operators + Yuna V. for Copper Marten"
    );
    assert_eq!(
        get("prices")?,
        0,
        "no price is seeded: prices come from Ever Now"
    );
    assert_eq!(
        get("members")?,
        2,
        "the owner is provider owner and operator"
    );
    conn.close().await?;
    db.drop_database().await?;
    Ok(())
}

#[tokio::test]
async fn scale_seed_is_deterministic_at_a_small_factor() -> anyhow::Result<()> {
    let options = SeedOptions {
        scale_factor: 0.0004,
        ..SeedOptions::default()
    };
    let a = migrated().await?;
    seed(&a, SeedSet::Scale, &options).await?;
    let first = fingerprint(&a.admin_url, false).await?;
    seed(&a, SeedSet::Scale, &options).await?;
    let again = fingerprint(&a.admin_url, false).await?;
    assert!(
        diff(&first, &again).is_empty(),
        "a second scale run changed rows"
    );
    let b = migrated().await?;
    seed(&b, SeedSet::Scale, &options).await?;
    let differs = diff(
        &fingerprint(&a.admin_url, true).await?,
        &fingerprint(&b.admin_url, true).await?,
    );
    assert!(differs.is_empty(), "two scale runs differ: {differs:?}");
    let mut conn = PgConnection::connect(&a.worker_url).await?;
    let counts: (i64, i64, i64, i64, i64) = sqlx::query_as(
        "SELECT (SELECT count(*) FROM providers), (SELECT count(*) FROM teams), (SELECT count(*) FROM organizations), \
                (SELECT count(*) FROM agent_instances), (SELECT count(*) FROM meter_events)",
    )
    .fetch_one(&mut conn)
    .await?;
    assert_eq!(
        counts,
        (1, 1, 4, 20, 4000),
        "factor 0.0004 of 500 / 2k / 10k / 50k / 10M"
    );
    conn.close().await?;
    a.drop_database().await?;
    b.drop_database().await?;
    Ok(())
}
