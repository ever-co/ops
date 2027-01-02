// SPDX-License-Identifier: Apache-2.0
//! Migrations (data-model §7 "applies all sets to an empty database and to a database at the previous
//! release's head"):
//! - `fresh_migrate_then_rerun_is_a_no_op` — every embedded migration applies to an empty database; a
//!   second run applies nothing.
//! - `upgrade_from_the_f0_head_matches_a_fresh_migrate` — a database that holds data at the first release's head
//!   (`core_preflight`, `core_enums`, `identity_tenancy`, `rls`) takes the later slots — several of them
//!   numbered *below* `rls` (`…001700`) — only with the backup acknowledgement, and then has exactly the
//!   schema a fresh migrate produces: columns, constraints, indexes, policies, grants, triggers and
//!   functions (one fingerprint, compared as text).
//! - `the_sales_and_offboarding_slots_apply_on_a_seeded_database_at_their_base` — a database at the head
//!   these two slots were written on (`…003300`), holding the demo data (Ever Now pools, an activation
//!   token, engagements), takes `…003400` and `…003500` (and the slots after them), only with the backup
//!   acknowledgement, loses no row and ends with the schema of a fresh migrate.
//! - `the_at_handle_slot_rewrites_old_ever_now_urls_and_nothing_else` — a database at the head before `…003600`,
//!   holding the demo data and Ever Now URLs in every form, takes `…003600`: the old form (no `@`) becomes the
//!   `@` form, every other value is left as it is, and running the slot's text again changes nothing.

use std::borrow::Cow;

use ever_ops_db::{BackupAck, DbError, MIGRATOR};
use ever_ops_test_utils::TestDb;
use sqlx::migrate::Migrator;
use sqlx::{Connection, PgConnection};

/// The last slot before the Ever Now sales (`…003400`) and the offboarding record (`…003500`).
const NOW_SYNC_BASE: i64 = 20_261_101_003_300;
/// The two slots the sales sync and the offboarding record added.
const NOW_SYNC_SLOTS: [i64; 2] = [20_261_101_003_400, 20_261_101_003_500];
/// The slot that moved stored Ever Now URLs to the `@` form.
const AT_HANDLE_SLOT: i64 = 20_261_101_003_600;
const AT_HANDLE_SQL: &str =
    include_str!("../../db/migrations/20261101003600_ever_now_at_handle_urls.sql");

/// The slots of the first release (the previous release's head).
const F0_HEAD: [i64; 4] = [
    20_261_101_000_000,
    20_261_101_000_100,
    20_261_101_000_600,
    20_261_101_001_700,
];

const FINGERPRINT: &str = "
  SELECT 'col ' || table_name || '.' || column_name || ' ' || data_type || ' ' || is_nullable || ' ' ||
         coalesce(column_default, '-')
    FROM information_schema.columns WHERE table_schema = 'public'
  UNION ALL
  SELECT 'con ' || conrelid::regclass::text || ' ' || conname || ' ' || pg_get_constraintdef(oid)
    FROM pg_constraint WHERE connamespace = 'public'::regnamespace
  UNION ALL
  SELECT 'idx ' || indexdef FROM pg_indexes WHERE schemaname = 'public' AND tablename <> '_sqlx_migrations'
  UNION ALL
  SELECT 'pol ' || tablename || ' ' || policyname || ' ' || cmd || ' ' || roles::text || ' ' ||
         coalesce(qual, '') || ' ' || coalesce(with_check, '')
    FROM pg_policies WHERE schemaname = 'public'
  UNION ALL
  SELECT 'rls ' || relname || ' ' || relrowsecurity FROM pg_class
   WHERE relnamespace = 'public'::regnamespace AND relkind IN ('r', 'p')
  UNION ALL
  SELECT 'acl ' || c.relname || ' ' || a.grantee::regrole::text || ' ' || a.privilege_type
    FROM pg_class c, aclexplode(c.relacl) a
   WHERE c.relnamespace = 'public'::regnamespace AND c.relname <> '_sqlx_migrations'
  UNION ALL
  SELECT 'trg ' || tgrelid::regclass::text || ' ' || tgname || ' ' || pg_get_triggerdef(oid)
    FROM pg_trigger WHERE NOT tgisinternal AND tgrelid::regclass::text NOT LIKE 'pg_%'
  UNION ALL
  SELECT 'fn ' || proname || ' ' || md5(prosrc) || ' ' || prosecdef FROM pg_proc
   WHERE pronamespace = 'public'::regnamespace
  UNION ALL
  SELECT 'type ' || t.typname || ' ' || string_agg(e.enumlabel, ',' ORDER BY e.enumsortorder)
    FROM pg_type t JOIN pg_enum e ON e.enumtypid = t.oid
   WHERE t.typnamespace = 'public'::regnamespace GROUP BY t.typname
  ORDER BY 1";

async fn fingerprint(url: &str) -> anyhow::Result<Vec<String>> {
    let mut conn = PgConnection::connect(url).await?;
    let rows: Vec<String> = sqlx::query_scalar(FINGERPRINT).fetch_all(&mut conn).await?;
    conn.close().await?;
    Ok(rows)
}

#[tokio::test]
async fn fresh_migrate_then_rerun_is_a_no_op() -> anyhow::Result<()> {
    let db = TestDb::create().await?;
    let owner = ever_ops_db::connect(&db.owner_url, 1, "test:migrate").await?;
    let first = ever_ops_db::migrate(&owner, BackupAck::None).await?;
    let embedded = MIGRATOR
        .iter()
        .filter(|m| m.migration_type.is_up_migration())
        .count();
    assert!(first.fresh, "a new database is fresh");
    assert_eq!(
        first.applied_now.len(),
        embedded,
        "every embedded migration applies"
    );
    let again = ever_ops_db::migrate(&owner, BackupAck::None).await?;
    assert!(
        again.applied_now.is_empty() && !again.fresh,
        "second run is a no-op"
    );
    ever_ops_db::ensure_up_to_date(&owner).await?;
    owner.close().await;
    db.drop_database().await?;
    Ok(())
}

#[tokio::test]
async fn upgrade_from_the_f0_head_matches_a_fresh_migrate() -> anyhow::Result<()> {
    // the reference: a fresh database at this binary's head
    let fresh = TestDb::create().await?;
    let owner = ever_ops_db::connect(&fresh.owner_url, 1, "test:fresh").await?;
    ever_ops_db::migrate(&owner, BackupAck::None).await?;
    owner.close().await;
    let want = fingerprint(&fresh.admin_url).await?;
    assert!(
        want.len() > 500 && want.iter().any(|l| l.starts_with("pol ")),
        "the fingerprint sees too little ({} lines) to prove anything",
        want.len()
    );

    // a database at the first release's head that already holds a tenant
    let old = TestDb::create().await?;
    let owner = ever_ops_db::connect(&old.owner_url, 1, "test:f0-head").await?;
    let f0 = Migrator {
        migrations: Cow::Owned(
            MIGRATOR
                .iter()
                .filter(|m| F0_HEAD.contains(&m.version))
                .cloned()
                .collect(),
        ),
        ..Migrator::DEFAULT
    };
    assert_eq!(
        f0.iter().count(),
        F0_HEAD.len(),
        "the first release's slots are embedded unchanged"
    );
    f0.run(&owner).await?;
    let mut w = PgConnection::connect(&old.worker_url).await?;
    let mut tx = w.begin().await?;
    let user =
        ever_ops_domain_identities::ensure_user(&mut tx, "owner@example.test", "Owner").await?;
    ever_ops_domain_identities::upsert_org_with_owner(&mut tx, "acme", "Acme", user).await?;
    tx.commit().await?;
    w.close().await?;

    let refused = ever_ops_db::migrate(&owner, BackupAck::None).await;
    assert!(
        matches!(refused, Err(DbError::BackupRequired(ref v)) if !v.is_empty()),
        "pending migrations on a database with data need --i-have-a-backup: {refused:?}"
    );
    let report = ever_ops_db::migrate(&owner, BackupAck::Confirmed).await?;
    assert!(!report.fresh && !report.applied_now.is_empty());
    assert!(
        report.applied_now.iter().any(|v| *v < F0_HEAD[3]),
        "the upgrade applies slots numbered below rls (…001700, out of order) — {:?}",
        report.applied_now
    );
    ever_ops_db::ensure_up_to_date(&owner).await?;
    owner.close().await;

    let got = fingerprint(&old.admin_url).await?;
    let missing: Vec<&String> = want.iter().filter(|l| !got.contains(l)).collect();
    let extra: Vec<&String> = got.iter().filter(|l| !want.contains(l)).collect();
    assert!(
        missing.is_empty() && extra.is_empty(),
        "upgraded schema differs from a fresh migrate:\n  missing {missing:#?}\n  extra {extra:#?}"
    );
    fresh.drop_database().await?;
    old.drop_database().await?;
    Ok(())
}

/// Rows per table the two new slots touch or hang off: what an upgrade must not lose.
const KEPT: &str = "
  SELECT 'organizations', count(*) FROM organizations UNION ALL
  SELECT 'engagements', count(*) FROM engagements UNION ALL
  SELECT 'entitlement_pools', count(*) FROM entitlement_pools UNION ALL
  SELECT 'ever_now_slot pools', count(*) FROM entitlement_pools WHERE kind = 'ever_now_slot' UNION ALL
  SELECT 'handoff_tokens', count(*) FROM handoff_tokens UNION ALL
  SELECT 'activation tokens', count(*) FROM handoff_tokens WHERE kind = 'ever_now_activation' UNION ALL
  SELECT 'agent_instances', count(*) FROM agent_instances
  ORDER BY 1";

async fn kept(url: &str) -> anyhow::Result<Vec<(String, i64)>> {
    let mut conn = PgConnection::connect(url).await?;
    let rows: Vec<(String, i64)> = sqlx::query_as(KEPT).fetch_all(&mut conn).await?;
    conn.close().await?;
    Ok(rows)
}

#[tokio::test]
async fn the_sales_and_offboarding_slots_apply_on_a_seeded_database_at_their_base()
-> anyhow::Result<()> {
    // the reference: a fresh database at this binary's head
    let fresh = TestDb::create().await?;
    let owner = ever_ops_db::connect(&fresh.owner_url, 1, "test:fresh").await?;
    ever_ops_db::migrate(&owner, BackupAck::None).await?;
    owner.close().await;
    let want = fingerprint(&fresh.admin_url).await?;

    // a database at the slots' base, with the demo data in it
    let old = TestDb::create().await?;
    let owner = ever_ops_db::connect(&old.owner_url, 1, "test:now-sync-base").await?;
    let base = Migrator {
        migrations: Cow::Owned(
            MIGRATOR
                .iter()
                .filter(|m| m.version <= NOW_SYNC_BASE)
                .cloned()
                .collect(),
        ),
        ..Migrator::DEFAULT
    };
    // the two under test come first; a later slot applies here too and has its own upgrade test
    let pending: Vec<i64> = MIGRATOR
        .iter()
        .filter(|m| m.version > NOW_SYNC_BASE)
        .map(|m| m.version)
        .collect();
    assert!(
        pending.starts_with(&NOW_SYNC_SLOTS),
        "the slots after the base start with the two under test: {pending:?}"
    );
    base.run(&owner).await?;
    let worker = ever_ops_db::connect(&old.worker_url, 1, "test:seed").await?;
    ever_ops_db::seeds::apply(
        &worker,
        ever_ops_db::seeds::SeedSet::Demo,
        &ever_ops_db::seeds::SeedOptions::default(),
    )
    .await?;
    worker.close().await;
    let before = kept(&old.admin_url).await?;
    let held = |name: &str| {
        before
            .iter()
            .find(|(n, _)| n == name)
            .map_or(0, |(_, c)| *c)
    };
    assert!(
        held("ever_now_slot pools") > 0 && held("activation tokens") > 0 && held("engagements") > 0,
        "the demo data must hold what the new slots constrain and index: {before:?}"
    );

    let refused = ever_ops_db::migrate(&owner, BackupAck::None).await;
    assert!(
        matches!(refused, Err(DbError::BackupRequired(ref v)) if v == &pending),
        "exactly the slots after the base are pending, and a database with data needs --i-have-a-backup: {refused:?}"
    );
    let report = ever_ops_db::migrate(&owner, BackupAck::Confirmed).await?;
    assert!(!report.fresh, "the database held applied slots");
    assert_eq!(
        report.applied_now, pending,
        "both slots apply, and the later ones"
    );
    ever_ops_db::ensure_up_to_date(&owner).await?;
    owner.close().await;

    assert_eq!(
        kept(&old.admin_url).await?,
        before,
        "the upgrade loses and adds no row"
    );
    let mut conn = PgConnection::connect(&old.admin_url).await?;
    let (sales, steps, named): (i64, i64, i64) = sqlx::query_as(
        "SELECT (SELECT count(*) FROM ever_now_sales), (SELECT count(*) FROM engagement_offboarding_steps),                 (SELECT count(*) FROM organizations WHERE ever_now_buyer_ref IS NOT NULL)",
    )
    .fetch_one(&mut conn)
    .await?;
    conn.close().await?;
    assert_eq!(
        (sales, steps, named),
        (0, 0, 0),
        "the new tables and the new column start empty"
    );
    let got = fingerprint(&old.admin_url).await?;
    let missing: Vec<&String> = want.iter().filter(|l| !got.contains(l)).collect();
    let extra: Vec<&String> = got.iter().filter(|l| !want.contains(l)).collect();
    assert!(
        missing.is_empty() && extra.is_empty(),
        "upgraded schema differs from a fresh migrate:
  missing {missing:#?}
  extra {extra:#?}"
    );
    fresh.drop_database().await?;
    old.drop_database().await?;
    Ok(())
}

/// A row's key (a person's slug, a link's handle), its Ever Now URL before the slot, and after it.
type UrlCase = (&'static str, Option<&'static str>, Option<&'static str>);
/// A row's key and the URL it holds.
type UrlRow = (String, Option<String>);

/// Every stored Ever Now URL the test sets, by row: what is written before the slot, what it must hold after.
const AT_HANDLE_PEOPLE: [UrlCase; 8] = [
    // the older form without the `@`: moved to the `@` form
    (
        "rhea-s",
        Some("https://now.ever.co/rhea-s"),
        Some("https://now.ever.co/@rhea-s"),
    ),
    (
        "yuna-v",
        Some("https://now.ever.co/yuna/"),
        Some("https://now.ever.co/@yuna"),
    ),
    (
        "musa-e",
        Some("https://now-stage.ever.co/musa-e"),
        Some("https://now-stage.ever.co/@musa-e"),
    ),
    // already right, or not an Ever Now page of one handle: left as it is
    (
        "aino-t",
        Some("https://ever.co/@aino-t"),
        Some("https://ever.co/@aino-t"),
    ),
    (
        "otto-w",
        Some("https://now.ever.co/@otto-w"),
        Some("https://now.ever.co/@otto-w"),
    ),
    ("arvid-g", None, None),
    (
        "cleo-h",
        Some("https://now.ever.co/cleo-h/reviews"),
        Some("https://now.ever.co/cleo-h/reviews"),
    ),
    (
        "remy-d",
        Some("https://now.ever.co.evil.example/remy-d"),
        Some("https://now.ever.co.evil.example/remy-d"),
    ),
];
const AT_HANDLE_LINKS: [UrlCase; 6] = [
    (
        "demo-ava",
        Some("https://now.ever.co/demo-ava"),
        Some("https://now.ever.co/@demo-ava"),
    ),
    (
        "demo-bolt",
        Some("https://now-dev.ever.co/demo-bolt"),
        Some("https://now-dev.ever.co/@demo-bolt"),
    ),
    (
        "demo-mixed",
        Some("https://now.ever.co/p/demo-mixed"),
        Some("https://now.ever.co/p/demo-mixed"),
    ),
    (
        "jigsaw-squad",
        Some("https://now.ever.co/@jigsaw-squad"),
        Some("https://now.ever.co/@jigsaw-squad"),
    ),
    (
        "agency-lead",
        Some("http://127.0.0.1:4010/agency-lead"),
        Some("http://127.0.0.1:4010/agency-lead"),
    ),
    ("lee-h", None, None),
];
/// The edges, written on the same rows after the slot and run through its text again: only a one-segment
/// handle of 2 to 63 lower-case characters, on `https`, moves.
const AT_HANDLE_EDGE_PEOPLE: [UrlCase; 10] = [
    (
        "rhea-s",
        Some("https://now.ever.co/rhea-s?ref=ops"),
        Some("https://now.ever.co/rhea-s?ref=ops"),
    ),
    (
        "yuna-v",
        Some("https://now.ever.co/yuna-v/?ref=ops"),
        Some("https://now.ever.co/yuna-v/?ref=ops"),
    ),
    (
        "musa-e",
        Some("http://now.ever.co/musa-e"),
        Some("http://now.ever.co/musa-e"),
    ),
    (
        "aino-t",
        Some("https://now.ever.co/Aino-T"),
        Some("https://now.ever.co/Aino-T"),
    ),
    (
        "otto-w",
        Some("HTTPS://NOW.EVER.CO/otto-w"),
        Some("HTTPS://NOW.EVER.CO/otto-w"),
    ),
    // one character, and 64: no handle
    (
        "arvid-g",
        Some("https://now.ever.co/a"),
        Some("https://now.ever.co/a"),
    ),
    (
        "cleo-h",
        Some(
            "https://now.ever.co/l012345678901234567890123456789012345678901234567890123456789ngx",
        ),
        Some(
            "https://now.ever.co/l012345678901234567890123456789012345678901234567890123456789ngx",
        ),
    ),
    // two characters, and 63: the shortest and the longest handle move
    (
        "remy-d",
        Some("https://now.ever.co/ab"),
        Some("https://now.ever.co/@ab"),
    ),
    (
        "dana-o",
        Some("https://now.ever.co/l012345678901234567890123456789012345678901234567890123456789ng"),
        Some(
            "https://now.ever.co/@l012345678901234567890123456789012345678901234567890123456789ng",
        ),
    ),
    (
        "lee-h",
        Some("https://now.ever.co/lee-h#top"),
        Some("https://now.ever.co/lee-h#top"),
    ),
];
const AT_HANDLE_EDGE_LINKS: [UrlCase; 6] = [
    (
        "demo-ava",
        Some("https://now.ever.co/demo-ava?ref=ops"),
        Some("https://now.ever.co/demo-ava?ref=ops"),
    ),
    (
        "demo-bolt",
        Some("http://now-dev.ever.co/demo-bolt"),
        Some("http://now-dev.ever.co/demo-bolt"),
    ),
    (
        "demo-mixed",
        Some("https://now.ever.co/Demo-Mixed"),
        Some("https://now.ever.co/Demo-Mixed"),
    ),
    (
        "jigsaw-squad",
        Some("https://now.ever.co/j"),
        Some("https://now.ever.co/j"),
    ),
    (
        "agency-lead",
        Some(
            "https://now.ever.co/l012345678901234567890123456789012345678901234567890123456789ngx",
        ),
        Some(
            "https://now.ever.co/l012345678901234567890123456789012345678901234567890123456789ngx",
        ),
    ),
    (
        "lee-h",
        Some(
            "https://now-stage.ever.co/l012345678901234567890123456789012345678901234567890123456789ng/",
        ),
        Some(
            "https://now-stage.ever.co/@l012345678901234567890123456789012345678901234567890123456789ng",
        ),
    ),
];

/// Writes each case's URL `pick` names on its row (a person by slug, a link by handle).
async fn set_at_handle_urls(
    conn: &mut PgConnection,
    (people, links): (&[UrlCase], &[UrlCase]),
    pick: impl Fn(&UrlCase) -> Option<&'static str>,
) -> anyhow::Result<()> {
    for case in people {
        let set = sqlx::query("UPDATE people SET ever_now_url = $2 WHERE slug = $1::citext")
            .bind(case.0)
            .bind(pick(case))
            .execute(&mut *conn)
            .await?;
        assert_eq!(
            set.rows_affected(),
            1,
            "person {} is in the demo data",
            case.0
        );
    }
    for case in links {
        let set = sqlx::query(
            "UPDATE ever_now_profile_links SET profile_url = $2 WHERE handle = $1::citext",
        )
        .bind(case.0)
        .bind(pick(case))
        .execute(&mut *conn)
        .await?;
        assert_eq!(
            set.rows_affected(),
            1,
            "link {} is in the demo data",
            case.0
        );
    }
    Ok(())
}

/// The people's URLs, then the links', each sorted by key.
async fn at_handle_urls(
    conn: &mut PgConnection,
    (people, links): (&[UrlCase], &[UrlCase]),
) -> anyhow::Result<Vec<UrlRow>> {
    let mut people: Vec<UrlRow> =
        sqlx::query_as("SELECT slug::text, ever_now_url FROM people WHERE slug::text = ANY($1)")
            .bind(people.iter().map(|r| r.0).collect::<Vec<_>>())
            .fetch_all(&mut *conn)
            .await?;
    let mut links: Vec<UrlRow> = sqlx::query_as(
        "SELECT handle::text, profile_url FROM ever_now_profile_links WHERE handle::text = ANY($1)",
    )
    .bind(links.iter().map(|r| r.0).collect::<Vec<_>>())
    .fetch_all(&mut *conn)
    .await?;
    people.sort();
    links.sort();
    Ok(people.into_iter().chain(links).collect())
}

/// What [`at_handle_urls`] reads when every row holds the URL `pick` names.
fn at_handle_expected(
    (people, links): (&[UrlCase], &[UrlCase]),
    pick: impl Fn(&UrlCase) -> Option<&'static str>,
) -> Vec<UrlRow> {
    let rows = |cases: &[UrlCase]| {
        let mut rows: Vec<UrlRow> = cases
            .iter()
            .map(|r| (r.0.to_owned(), pick(r).map(ToOwned::to_owned)))
            .collect();
        rows.sort();
        rows
    };
    let mut all = rows(people);
    all.extend(rows(links));
    all
}

#[tokio::test]
async fn the_at_handle_slot_rewrites_old_ever_now_urls_and_nothing_else() -> anyhow::Result<()> {
    // a database at the head before the slot, with the demo data in it
    let old = TestDb::create().await?;
    let owner = ever_ops_db::connect(&old.owner_url, 1, "test:at-handle-base").await?;
    let base = Migrator {
        migrations: Cow::Owned(
            MIGRATOR
                .iter()
                .filter(|m| m.version < AT_HANDLE_SLOT)
                .cloned()
                .collect(),
        ),
        ..Migrator::DEFAULT
    };
    assert!(
        MIGRATOR.iter().any(|m| m.version == AT_HANDLE_SLOT),
        "the slot is embedded"
    );
    base.run(&owner).await?;
    let worker = ever_ops_db::connect(&old.worker_url, 1, "test:seed").await?;
    ever_ops_db::seeds::apply(
        &worker,
        ever_ops_db::seeds::SeedSet::Demo,
        &ever_ops_db::seeds::SeedOptions::default(),
    )
    .await?;
    worker.close().await;

    // the URLs a database written before the change can hold, in every form
    let cases = (&AT_HANDLE_PEOPLE[..], &AT_HANDLE_LINKS[..]);
    let mut conn = PgConnection::connect(&old.admin_url).await?;
    set_at_handle_urls(&mut conn, cases, |r| r.1).await?;
    assert_eq!(
        at_handle_urls(&mut conn, cases).await?,
        at_handle_expected(cases, |r| r.1)
    );

    // the slot, and every slot added after it
    let pending: Vec<i64> = MIGRATOR
        .iter()
        .map(|m| m.version)
        .filter(|v| *v >= AT_HANDLE_SLOT)
        .collect();
    let refused = ever_ops_db::migrate(&owner, BackupAck::None).await;
    assert!(
        matches!(refused, Err(DbError::BackupRequired(ref v)) if *v == pending),
        "the slot is pending, and a database with data needs --i-have-a-backup: {refused:?}"
    );
    let report = ever_ops_db::migrate(&owner, BackupAck::Confirmed).await?;
    assert_eq!(report.applied_now, pending, "the slot applies");
    ever_ops_db::ensure_up_to_date(&owner).await?;
    owner.close().await;
    let after = at_handle_urls(&mut conn, cases).await?;
    assert_eq!(
        after,
        at_handle_expected(cases, |r| r.2),
        "the old form moves to `@`, nothing else changes"
    );

    // idempotent: the slot's text run again changes nothing
    sqlx::raw_sql(AT_HANDLE_SQL).execute(&mut conn).await?;
    assert_eq!(
        at_handle_urls(&mut conn, cases).await?,
        after,
        "a second run is a no-op"
    );

    // the edges: a query, a fragment, `http:`, upper case, a handle of 1 or 64 characters stay as they are
    let edges = (&AT_HANDLE_EDGE_PEOPLE[..], &AT_HANDLE_EDGE_LINKS[..]);
    set_at_handle_urls(&mut conn, edges, |r| r.1).await?;
    sqlx::raw_sql(AT_HANDLE_SQL).execute(&mut conn).await?;
    assert_eq!(
        at_handle_urls(&mut conn, edges).await?,
        at_handle_expected(edges, |r| r.2),
        "only a one-segment handle of 2 to 63 lower-case characters on https moves"
    );
    conn.close().await?;
    old.drop_database().await?;
    Ok(())
}
