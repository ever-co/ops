// SPDX-License-Identifier: Apache-2.0
#![allow(clippy::print_stderr)]
//! Tenancy (architecture §12 P8, data-model §7 "the RLS suite"):
//! - `rls_isolates_tenants` — T6 / T10 at the database, over **every** tenant table the catalogue
//!   knows: provider A + org A see nothing of provider B / org B, cannot write into them, see all of
//!   their own rows and the public catalogue of provider C; exempt tables are unreadable by the app.
//!   Set `EVER_OPS_TEST_RLS_OFF=1` to watch it go red (row-level security switched off first).
//! - `control_rls_off_is_detected` — the known-bad control: with RLS off the probe MUST report a
//!   leak on **each** probed table; if one stays silent, the gate cannot see that table.
//! - `migrations_refuse_without_backup` — the backup guard and its fresh-DB path.

use ever_ops_db::{BackupAck, DbError};
use ever_ops_integration_tests::{disable_rls, probe, probe_report, world};
use sqlx::Executor;

#[tokio::test]
async fn rls_isolates_tenants() -> anyhow::Result<()> {
    let w = world().await?;
    if ever_ops_core::env::process_var("EVER_OPS_TEST_RLS_OFF").is_some_and(|v| v == "1") {
        let n = disable_rls(&w.db.owner_url).await?;
        eprintln!(
            "EVER_OPS_TEST_RLS_OFF=1: row-level security disabled on {n} tables (expect red)"
        );
    }
    let report = probe_report(&w.db, &w.t).await?;
    eprintln!(
        "probed {} RLS tables, {} app-denied tables",
        report.probed.len(),
        report.denied.len()
    );
    assert!(
        report.findings.is_empty(),
        "tenant isolation broken:\n  {}",
        report.lines().join("\n  ")
    );
    assert!(
        report.probed.len() >= 18,
        "only {} tables probed — the probe lost sight of the tenant tables",
        report.probed.len()
    );
    w.db.drop_database().await?;
    Ok(())
}

#[tokio::test]
async fn control_rls_off_is_detected() -> anyhow::Result<()> {
    let w = world().await?;
    let before = probe_report(&w.db, &w.t).await?;
    let disabled = disable_rls(&w.db.owner_url).await?;
    assert!(
        disabled >= before.probed.len(),
        "expected RLS on every probed table ({}), found {disabled}",
        before.probed.len()
    );
    let after = probe(&w.db, &w.t).await?;
    let silent: Vec<&String> = before
        .probed
        .iter()
        .filter(|t| {
            !after
                .iter()
                .any(|f| f.starts_with(&format!("{t}: ")) && f.contains("visible"))
        })
        .collect();
    assert!(
        silent.is_empty(),
        "with RLS off the probe saw no leak on {silent:?} — it cannot protect those tables"
    );
    assert!(
        after.iter().any(|f| f.starts_with("write:")),
        "with RLS off no cross-tenant write was let through: {after:?}"
    );
    w.db.drop_database().await?;
    Ok(())
}

#[tokio::test]
async fn migrations_refuse_without_backup() -> anyhow::Result<()> {
    let w = world().await?;
    let owner = ever_ops_db::connect(&w.db.owner_url, 1, "test:guard").await?;
    let again = ever_ops_db::migrate(&owner, BackupAck::None).await?;
    assert!(
        again.applied_now.is_empty() && !again.fresh,
        "second run must be a no-op"
    );

    // Pretend the newest migration is pending on a database that holds data.
    let admin = ever_ops_db::connect(&w.db.admin_url, 1, "test:admin").await?;
    admin
        .execute("DELETE FROM _sqlx_migrations WHERE version = (SELECT max(version) FROM _sqlx_migrations)")
        .await?;
    let refused = ever_ops_db::migrate(&owner, BackupAck::None).await;
    assert!(
        matches!(refused, Err(DbError::BackupRequired(ref v)) if v.len() == 1),
        "got {refused:?}"
    );
    let pending = ever_ops_db::ensure_up_to_date(&owner).await;
    assert!(matches!(pending, Err(DbError::Pending(_))));
    owner.close().await;
    admin.close().await;
    w.db.drop_database().await?;
    Ok(())
}
