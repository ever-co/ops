// SPDX-License-Identifier: Apache-2.0
//! Ever Ops database layer (tier T2).
//!
//! - **Pools per binary role** (deployment-spec §2.1): the app pool (`ever_ops_app`, RLS applies),
//!   the system pool (`ever_ops_worker`, `BYPASSRLS`; worker, CLI and the API's auth lookups) and
//!   the migration connection (`ever_ops_owner`).
//! - **Migrations**: `crates/db/migrations/*.sql`, embedded at compile time, applied in order
//!   under a Postgres advisory lock with checksums (immutable once applied anywhere; the one
//!   exception, comments reworded in place, is pinned in [`REWORDED`]). Applying
//!   to a database that already holds data needs proof of a backup (deployment-spec §2.1): the caller
//!   passes `BackupAck::Confirmed` only after `--i-have-a-backup`.
//! - **Tenant transactions**: [`tenant_tx`] opens a transaction with `app.org_ids` /
//!   `app.provider_ids` set locally, so row-level security sees exactly the caller's tenants.
//! - **Seeds**: [`seeds`] — deterministic, idempotent seed sets (data-model §9).

pub mod events;
mod migrations;
pub mod seeds;

use std::time::Duration;

use ever_ops_core::principal::TenantScope;
use sqlx::migrate::Migrator;
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use sqlx::{ConnectOptions, PgPool, Postgres, Transaction};

pub use migrations::{MIGRATOR, REWORDED, Reworded};

/// Errors of the database layer.
#[derive(Debug, thiserror::Error)]
pub enum DbError {
    /// Connection, query or pool failure.
    #[error(transparent)]
    Sqlx(#[from] sqlx::Error),
    /// Migration failure (checksum mismatch, lock, SQL error).
    #[error(transparent)]
    Migrate(#[from] sqlx::migrate::MigrateError),
    /// A migration file applied earlier has changed (migrations are immutable).
    #[error("migration {0} was changed after it was applied (migrations are immutable)")]
    ChecksumMismatch(i64),
    /// The database is behind the binary.
    #[error(
        "database schema is behind this binary: pending migrations {0:?} (run `ever-ops-admin migrate`)"
    )]
    Pending(Vec<i64>),
    /// Pending migrations on a database that already holds data, without proof of a backup.
    #[error(
        "refusing to migrate a database that already holds data without a backup: take one, then \
         pass --i-have-a-backup (deployment-spec §2.1); pending {0:?}"
    )]
    BackupRequired(Vec<i64>),
}

/// Opens a pool. `app_name` shows up in `pg_stat_activity` (e.g. `ever-ops:api`).
pub async fn connect(url: &str, max_connections: u32, app_name: &str) -> Result<PgPool, DbError> {
    let options: PgConnectOptions = url.parse::<PgConnectOptions>()?.application_name(app_name);
    let options = options.disable_statement_logging();
    let pool = PgPoolOptions::new()
        .max_connections(max_connections.max(1))
        .acquire_timeout(Duration::from_secs(10))
        .connect_with(options)
        .await?;
    Ok(pool)
}

/// Where the schema stands relative to this binary.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SchemaStatus {
    /// Versions applied successfully.
    pub applied: Vec<i64>,
    /// Versions embedded in this binary and not yet applied.
    pub pending: Vec<i64>,
}

/// Reads the migration state (needs a role that can read `_sqlx_migrations`: owner or worker).
/// Applied checksums are compared as [`migrate`] compares them, with the [`REWORDED`] pins.
pub async fn schema_status(pool: &PgPool) -> Result<SchemaStatus, DbError> {
    let recorded = migrations::recorded(pool).await?;
    status_of(&migrations::for_database(&MIGRATOR, &recorded), &recorded)
}

/// `migrator`'s migrations against what the database recorded.
fn status_of(
    migrator: &Migrator,
    recorded: &migrations::Recorded,
) -> Result<SchemaStatus, DbError> {
    let mut applied: Vec<i64> = recorded
        .iter()
        .filter(|(_, (_, success))| *success)
        .map(|(version, _)| *version)
        .collect();
    applied.sort_unstable();
    let mut pending = Vec::new();
    for m in migrator
        .iter()
        .filter(|m| m.migration_type.is_up_migration())
    {
        match recorded.get(&m.version) {
            Some((checksum, true)) if checksum.as_slice() != m.checksum.as_ref() => {
                return Err(DbError::ChecksumMismatch(m.version));
            }
            Some((_, true)) => {}
            _ => pending.push(m.version),
        }
    }
    Ok(SchemaStatus { applied, pending })
}

/// Fails unless the database is exactly at this binary's head (server boot check).
pub async fn ensure_up_to_date(pool: &PgPool) -> Result<SchemaStatus, DbError> {
    let status = schema_status(pool).await?;
    if status.pending.is_empty() {
        Ok(status)
    } else {
        Err(DbError::Pending(status.pending))
    }
}

/// Whether the operator confirmed a restorable backup exists.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackupAck {
    /// No confirmation given.
    None,
    /// `--i-have-a-backup` was passed.
    Confirmed,
}

/// What a migration run did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MigrateReport {
    /// Versions applied by this run.
    pub applied_now: Vec<i64>,
    /// Whether the database was empty (no migration applied) before this run.
    pub fresh: bool,
}

/// Applies pending migrations (owner role). A fresh database needs nothing; a database that
/// already holds applied migrations needs [`BackupAck::Confirmed`] when anything is pending.
///
/// This is the one way migrations run: server boot checks, the CLI and the test helpers all come
/// here or to [`schema_status`]. The recorded checksums are only read, never rewritten.
pub async fn migrate(pool: &PgPool, backup: BackupAck) -> Result<MigrateReport, DbError> {
    let recorded = migrations::recorded(pool).await?;
    let migrator = migrations::for_database(&MIGRATOR, &recorded);
    let before = status_of(&migrator, &recorded)?;
    let fresh = before.applied.is_empty();
    if before.pending.is_empty() {
        return Ok(MigrateReport {
            applied_now: Vec::new(),
            fresh,
        });
    }
    if !fresh && backup != BackupAck::Confirmed {
        return Err(DbError::BackupRequired(before.pending));
    }
    migrator.run(pool).await?;
    let after = schema_status(pool).await?;
    if !after.pending.is_empty() {
        return Err(DbError::Pending(after.pending));
    }
    Ok(MigrateReport {
        applied_now: before.pending,
        fresh,
    })
}

/// Opens a transaction scoped to the caller's tenants (row-level security, data-model §3.4).
///
/// Use it with the **app** pool (`ever_ops_app`); on the system pool RLS is bypassed by design.
pub async fn tenant_tx(
    pool: &PgPool,
    scope: &TenantScope,
) -> Result<Transaction<'static, Postgres>, DbError> {
    let mut tx = pool.begin().await?;
    sqlx::query(
        "SELECT set_config('app.org_ids', $1, true), set_config('app.provider_ids', $2, true)",
    )
    .bind(TenantScope::pg_array(&scope.org_ids))
    .bind(TenantScope::pg_array(&scope.provider_ids))
    .execute(&mut *tx)
    .await?;
    Ok(tx)
}

/// A cheap liveness probe (`SELECT 1`).
pub async fn ping(pool: &PgPool) -> Result<(), DbError> {
    sqlx::query("SELECT 1").execute(pool).await?;
    Ok(())
}
