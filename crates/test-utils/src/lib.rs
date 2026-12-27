// SPDX-License-Identifier: Apache-2.0
//! Throwaway Postgres databases for integration tests (testing-strategy rule 2: real Postgres,
//! never a mock, never SQLite).
//!
//! `EVER_OPS_TEST_DATABASE_URL` points at a Postgres 17 server as a superuser (the CI service
//! container, or `just db` locally). It is **required**: a test that cannot reach Postgres fails —
//! it never skips (rule 5, "green by absence is red").

use anyhow::{Context, Result, bail};
use sqlx::{Connection, Executor, PgConnection};
use url::Url;

/// The variable naming the superuser URL of the test Postgres server.
pub const TEST_DATABASE_URL: &str = "EVER_OPS_TEST_DATABASE_URL";

/// The password every Ever Ops role gets on a **test** server (never used anywhere else).
const TEST_ROLE_PASSWORD: &str = "ever_ops_test_only";

/// The test server URL from `get` (the process environment): [`TEST_DATABASE_URL`]; empty counts as unset.
pub fn test_database_url(get: impl Fn(&str) -> Option<String>) -> Option<String> {
    get(TEST_DATABASE_URL).filter(|v| !v.trim().is_empty())
}

/// The four database roles of data-model §1.
pub const ROLES: [&str; 4] = [
    "ever_ops_owner",
    "ever_ops_app",
    "ever_ops_worker",
    "ever_ops_ro",
];

/// A freshly created, empty database and the URL of each role on it.
#[derive(Debug, Clone)]
pub struct TestDb {
    /// The database name (`ops_t_<uuid>`).
    pub name: String,
    /// Superuser URL of the database.
    pub admin_url: String,
    /// `ever_ops_owner` (owns objects, runs migrations).
    pub owner_url: String,
    /// `ever_ops_app` (the API roles; row-level security applies).
    pub app_url: String,
    /// `ever_ops_worker` (worker, CLI, auth lookups; `BYPASSRLS`).
    pub worker_url: String,
    /// `ever_ops_ro` (reporting; read-only, `BYPASSRLS`).
    pub ro_url: String,
    server_admin_url: String,
}

fn with_credentials(base: &str, user: &str, password: &str, db: &str) -> Result<String> {
    let mut url = Url::parse(base).context("EVER_OPS_TEST_DATABASE_URL is not a URL")?;
    url.set_username(user)
        .map_err(|()| anyhow::anyhow!("cannot set user"))?;
    url.set_password(Some(password))
        .map_err(|()| anyhow::anyhow!("cannot set password"))?;
    url.set_path(&format!("/{db}"));
    Ok(url.to_string())
}

/// Creates the four Ever Ops roles on the server if they are missing (idempotent).
async fn ensure_roles(conn: &mut PgConnection) -> Result<()> {
    for role in ROLES {
        let attrs = match role {
            "ever_ops_worker" | "ever_ops_ro" => "LOGIN BYPASSRLS",
            _ => "LOGIN",
        };
        // Role names and the password are compile-time constants, never input.
        let sql = format!(
            "DO $$ BEGIN \
               IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = '{role}') THEN \
                 CREATE ROLE {role} {attrs} PASSWORD '{TEST_ROLE_PASSWORD}'; \
               END IF; \
             EXCEPTION WHEN duplicate_object OR unique_violation THEN NULL; END $$"
        );
        conn.execute(sqlx::AssertSqlSafe(sql))
            .await
            .with_context(|| format!("create {role}"))?;
    }
    Ok(())
}

impl TestDb {
    /// Creates an empty database owned by `ever_ops_owner`, with the extensions a database
    /// admin provides (`citext`, `btree_gist`; data-model D2).
    pub async fn create() -> Result<Self> {
        let Some(server_admin_url) = test_database_url(|n| std::env::var(n).ok()) else {
            bail!(
                "{TEST_DATABASE_URL} is not set: integration tests need a real Postgres 17 \
                 (run `just db`, then export {TEST_DATABASE_URL}=postgres://postgres:postgres@127.0.0.1:55432/postgres)"
            );
        };
        let mut admin = PgConnection::connect(&server_admin_url)
            .await
            .with_context(|| {
                format!("cannot reach the test Postgres named by {TEST_DATABASE_URL}")
            })?;
        ensure_roles(&mut admin).await?;
        let name = format!("ops_t_{}", uuid::Uuid::now_v7().simple());
        admin
            .execute(sqlx::AssertSqlSafe(format!(
                "CREATE DATABASE {name} OWNER ever_ops_owner"
            )))
            .await?;
        for role in ["ever_ops_app", "ever_ops_worker", "ever_ops_ro"] {
            admin
                .execute(sqlx::AssertSqlSafe(format!(
                    "GRANT CONNECT ON DATABASE {name} TO {role}"
                )))
                .await?;
        }
        admin.close().await.ok();

        let base = Url::parse(&server_admin_url)?;
        let admin_user = base.username().to_owned();
        let admin_password = base.password().unwrap_or_default().to_owned();
        let admin_url = with_credentials(&server_admin_url, &admin_user, &admin_password, &name)?;
        let mut db_admin = PgConnection::connect(&admin_url).await?;
        db_admin
            .execute("CREATE EXTENSION IF NOT EXISTS citext")
            .await?;
        db_admin
            .execute("CREATE EXTENSION IF NOT EXISTS btree_gist")
            .await?;
        db_admin.close().await.ok();

        let url_for =
            |role: &str| with_credentials(&server_admin_url, role, TEST_ROLE_PASSWORD, &name);
        Ok(Self {
            owner_url: url_for("ever_ops_owner")?,
            app_url: url_for("ever_ops_app")?,
            worker_url: url_for("ever_ops_worker")?,
            ro_url: url_for("ever_ops_ro")?,
            admin_url,
            name,
            server_admin_url,
        })
    }

    /// Drops the database (test databases are throwaway; nothing else is ever dropped).
    pub async fn drop_database(self) -> Result<()> {
        let mut admin = PgConnection::connect(&self.server_admin_url).await?;
        admin
            .execute(sqlx::AssertSqlSafe(format!(
                "DROP DATABASE IF EXISTS {} WITH (FORCE)",
                self.name
            )))
            .await?;
        Ok(())
    }
}
