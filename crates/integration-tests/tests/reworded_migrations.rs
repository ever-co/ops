// SPDX-License-Identifier: Apache-2.0
//! Applied migrations whose comments were reworded (`ever_ops_db::REWORDED`), on real Postgres:
//! - `a_new_database_records_the_source_text` — a fresh database records the current checksums, and a
//!   second run changes nothing.
//! - `a_database_that_applied_the_earlier_text_migrates_and_keeps_its_rows` — a database that recorded
//!   the earlier text of every pinned migration, one slot behind, takes the last slot and keeps every
//!   recorded row as it was; the boot check accepts it.
//! - `any_other_recorded_checksum_is_refused` — a checksum nobody pinned, or a pinned one on another
//!   version, is still refused by `migrate` and by the boot check.

use std::borrow::Cow;
use std::fmt::Write as _;

use ever_ops_db::{BackupAck, DbError, MIGRATOR, REWORDED};
use ever_ops_test_utils::TestDb;
use sqlx::migrate::Migrator;
use sqlx::{Connection, PgConnection};

async fn recorded(url: &str) -> anyhow::Result<Vec<(i64, String, bool)>> {
    let mut conn = PgConnection::connect(url).await?;
    let rows = sqlx::query_as(
        "SELECT version, encode(checksum, 'hex'), success FROM _sqlx_migrations ORDER BY version",
    )
    .fetch_all(&mut conn)
    .await?;
    conn.close().await?;
    Ok(rows)
}

/// What an image with another text leaves behind (test set-up only; the product never writes here).
async fn record(url: &str, version: i64, checksum_hex: &str) -> anyhow::Result<()> {
    let mut conn = PgConnection::connect(url).await?;
    let done =
        sqlx::query("UPDATE _sqlx_migrations SET checksum = decode($1, 'hex') WHERE version = $2")
            .bind(checksum_hex)
            .bind(version)
            .execute(&mut conn)
            .await?;
    conn.close().await?;
    anyhow::ensure!(
        done.rows_affected() == 1,
        "migration {version} is not recorded"
    );
    Ok(())
}

#[tokio::test]
async fn a_new_database_records_the_source_text() -> anyhow::Result<()> {
    let db = TestDb::create().await?;
    let owner = ever_ops_db::connect(&db.owner_url, 1, "test:reworded-fresh").await?;
    let report = ever_ops_db::migrate(&owner, BackupAck::None).await?;
    assert!(report.fresh);
    let rows = recorded(&db.admin_url).await?;
    for r in REWORDED {
        assert!(
            rows.contains(&(r.version, r.current.to_owned(), true)),
            "{} records the current text",
            r.version
        );
    }
    let again = ever_ops_db::migrate(&owner, BackupAck::None).await?;
    assert!(again.applied_now.is_empty());
    assert_eq!(
        recorded(&db.admin_url).await?,
        rows,
        "a second run changes nothing"
    );
    owner.close().await;
    db.drop_database().await?;
    Ok(())
}

#[tokio::test]
async fn a_database_that_applied_the_earlier_text_migrates_and_keeps_its_rows() -> anyhow::Result<()>
{
    let last = MIGRATOR
        .iter()
        .map(|m| m.version)
        .max()
        .ok_or_else(|| anyhow::anyhow!("no migrations"))?;
    let db = TestDb::create().await?;
    let owner = ever_ops_db::connect(&db.owner_url, 1, "test:reworded-earlier").await?;
    // a database one slot behind this binary, as an image with the earlier text left it
    let behind = Migrator {
        migrations: Cow::Owned(
            MIGRATOR
                .iter()
                .filter(|m| m.version < last)
                .cloned()
                .collect(),
        ),
        ..Migrator::DEFAULT
    };
    behind.run(&owner).await?;
    for r in REWORDED.iter().filter(|r| r.version < last) {
        record(&db.admin_url, r.version, r.earlier).await?;
    }
    let before = recorded(&db.admin_url).await?;
    assert!(
        REWORDED
            .iter()
            .filter(|r| r.version < last)
            .all(|r| before.contains(&(r.version, r.earlier.to_owned(), true))),
        "the set-up holds the earlier checksums"
    );

    let report = ever_ops_db::migrate(&owner, BackupAck::Confirmed).await?;
    assert_eq!(
        report.applied_now,
        vec![last],
        "only the missing slot applies"
    );
    ever_ops_db::ensure_up_to_date(&owner).await?;
    let after = recorded(&db.admin_url).await?;
    assert_eq!(
        after
            .iter()
            .filter(|(v, _, _)| *v < last)
            .collect::<Vec<_>>(),
        before.iter().collect::<Vec<_>>(),
        "the recorded rows stay as the earlier image wrote them"
    );
    let source = MIGRATOR
        .iter()
        .find(|m| m.version == last)
        .map(|m| {
            m.checksum.iter().fold(String::new(), |mut s, b| {
                let _ = write!(s, "{b:02x}");
                s
            })
        })
        .unwrap_or_default();
    assert!(
        after.contains(&(last, source, true)),
        "the new slot records the source text"
    );
    owner.close().await;
    db.drop_database().await?;
    Ok(())
}

#[tokio::test]
async fn any_other_recorded_checksum_is_refused() -> anyhow::Result<()> {
    let db = TestDb::create().await?;
    let owner = ever_ops_db::connect(&db.owner_url, 1, "test:reworded-refused").await?;
    ever_ops_db::migrate(&owner, BackupAck::None).await?;
    let rows = recorded(&db.admin_url).await?;
    let unknown = "00".repeat(48);
    let pinned = REWORDED
        .first()
        .ok_or_else(|| anyhow::anyhow!("nothing is pinned"))?;
    let mut cases: Vec<(i64, String)> = REWORDED
        .iter()
        .map(|r| (r.version, unknown.clone()))
        .collect();
    // a migration nobody pinned, recorded with a pinned earlier checksum
    if let Some((plain, _, _)) = rows
        .iter()
        .find(|(v, _, _)| REWORDED.iter().all(|r| r.version != *v))
    {
        cases.push((*plain, pinned.earlier.to_owned()));
    }
    // a pinned migration, recorded with another migration's earlier checksum
    if let Some(other) = REWORDED.get(1) {
        cases.push((pinned.version, other.earlier.to_owned()));
    }
    for (version, sum) in cases {
        let kept = rows
            .iter()
            .find(|(v, _, _)| *v == version)
            .map(|(_, s, _)| s.clone())
            .ok_or_else(|| anyhow::anyhow!("{version} is not recorded"))?;
        record(&db.admin_url, version, &sum).await?;
        let refused = ever_ops_db::migrate(&owner, BackupAck::Confirmed).await;
        assert!(
            matches!(refused, Err(DbError::ChecksumMismatch(v)) if v == version),
            "{version}: {refused:?}"
        );
        let boot = ever_ops_db::ensure_up_to_date(&owner).await;
        assert!(
            matches!(boot, Err(DbError::ChecksumMismatch(v)) if v == version),
            "{version}: {boot:?}"
        );
        record(&db.admin_url, version, &kept).await?;
    }
    ever_ops_db::ensure_up_to_date(&owner).await?;
    owner.close().await;
    db.drop_database().await?;
    Ok(())
}
