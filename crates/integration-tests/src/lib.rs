// SPDX-License-Identifier: Apache-2.0
//! Shared fixtures for the cross-crate proofs: a migrated throwaway database with three providers
//! and two customer orgs (`fixtures/tenancy-world.sql` puts rows of A and B into every tenant table),
//! and the isolation probe that T6 / T10 and the `check-tenancy` gate use.
//!
//! The probe discovers every table of the `public` schema from the catalogue — nothing is listed by
//! hand, so a new tenant table is probed the moment its migration lands — and connects as
//! `ever_ops_app` (the only role RLS applies to). With the tenant scope of provider A + org A it lists
//! every row of B that leaks in, every A row that is wrongly hidden, every public catalogue row of
//! provider C that is wrongly hidden, every row visible without any scope, every write into B that
//! is not refused, every policy that does not check a tenant key on write, and every tenant table
//! without RLS (or, when exempt, readable by the app). An empty list is the pass; the control test
//! turns RLS off and asserts that **every** probed table reports a leak — so the gate is known to
//! bite on each table, not just somewhere.

pub mod api;
pub mod contract;
pub mod isolation;

use std::collections::BTreeSet;
use std::fmt;

use anyhow::{Context, Result};
use ever_ops_core::principal::TenantScope;
use ever_ops_db::BackupAck;
use ever_ops_test_utils::TestDb;
use sqlx::{Connection, Executor, PgConnection, PgPool, Row};
use uuid::Uuid;

/// Rows of A and B in every tenant table (runs as `ever_ops_worker` inside `world()`).
const TENANCY_FIXTURE: &str = include_str!("../fixtures/tenancy-world.sql");

/// Ids of the seeded tenants.
#[derive(Debug, Clone)]
pub struct Tenants {
    /// Provider A (active) and its owner.
    pub provider_a: Uuid,
    /// Owner of provider A.
    pub provider_a_owner: (Uuid, String),
    /// Provider B (still onboarding: a draft nobody else may see).
    pub provider_b: Uuid,
    /// Provider C (active, unrelated: its public card and published catalogue are readable by all).
    pub provider_c: Uuid,
    /// Owner of provider B.
    pub provider_b_owner: Uuid,
    /// Owner of provider C.
    pub provider_c_owner: Uuid,
    /// Org A and its owner.
    pub org_a: Uuid,
    /// Owner of org A.
    pub org_a_owner: (Uuid, String),
    /// Org B.
    pub org_b: Uuid,
    /// Owner of org B.
    pub org_b_owner: Uuid,
}

/// A migrated database with the seeded tenants.
pub struct World {
    /// The database.
    pub db: TestDb,
    /// The seeded ids.
    pub t: Tenants,
}

async fn exec(conn: &mut PgConnection, sql: &str, binds: &[Uuid]) -> Result<()> {
    let mut q = sqlx::query(sqlx::AssertSqlSafe(sql.to_owned()));
    for b in binds {
        q = q.bind(*b);
    }
    q.execute(&mut *conn)
        .await
        .with_context(|| sql.to_owned())?;
    Ok(())
}

/// Creates, migrates and seeds a world (owner migrates; worker seeds — `BYPASSRLS`).
#[allow(clippy::too_many_lines)]
pub async fn world() -> Result<World> {
    let db = TestDb::create().await?;
    let owner = ever_ops_db::connect(&db.owner_url, 1, "test:migrate").await?;
    let report = ever_ops_db::migrate(&owner, BackupAck::None).await?;
    anyhow::ensure!(
        report.fresh && !report.applied_now.is_empty(),
        "fresh migrate expected"
    );
    owner.close().await;

    let mut w = PgConnection::connect(&db.worker_url).await?;
    let mut tx = w.begin().await?;
    let pa_owner_email = "owner-a@example.test".to_owned();
    let pa_owner =
        ever_ops_domain_identities::ensure_user(&mut tx, &pa_owner_email, "Owner A").await?;
    let pb_owner =
        ever_ops_domain_identities::ensure_user(&mut tx, "owner-b@example.test", "Owner B").await?;
    let pc_owner =
        ever_ops_domain_identities::ensure_user(&mut tx, "owner-c@example.test", "Owner C").await?;
    let provider = |slug: &'static str, owner: Uuid| ever_ops_domain_providers::NewProvider {
        slug,
        display_name: slug,
        legal_name: slug,
        country: "BG",
        website_url: "https://example.test",
        contact_email: "ops@example.test",
        onboarding_source: "seed",
        integrates_via: "ever_now_and_direct",
        owner_user_id: owner,
    };
    let provider_a =
        ever_ops_domain_providers::upsert_with_owner(&mut tx, &provider("agency-a", pa_owner))
            .await?;
    let provider_b =
        ever_ops_domain_providers::upsert_with_owner(&mut tx, &provider("agency-b", pb_owner))
            .await?;
    let provider_c =
        ever_ops_domain_providers::upsert_with_owner(&mut tx, &provider("agency-c", pc_owner))
            .await?;
    exec(
        &mut tx,
        "UPDATE providers SET status = 'onboarding' WHERE id = $1",
        &[provider_b],
    )
    .await?;

    let oa_owner_email = "buyer-a@example.test".to_owned();
    let oa_owner =
        ever_ops_domain_identities::ensure_user(&mut tx, &oa_owner_email, "Buyer A").await?;
    let ob_owner =
        ever_ops_domain_identities::ensure_user(&mut tx, "buyer-b@example.test", "Buyer B").await?;
    let org_a =
        ever_ops_domain_identities::upsert_org_with_owner(&mut tx, "acme", "Acme", oa_owner)
            .await?;
    let org_b =
        ever_ops_domain_identities::upsert_org_with_owner(&mut tx, "globex", "Globex", ob_owner)
            .await?;

    for (org, owner) in [(org_a, oa_owner), (org_b, ob_owner)] {
        exec(
            &mut tx,
            "INSERT INTO invitations (org_id, email, role, token_sha256, expires_at, invited_by) \
             VALUES ($1, 'invitee-' || $1::text || '@example.test', 'member', decode(md5($1::text), 'hex'), \
                     now() + interval '7 days', $2)",
            &[org, owner],
        )
        .await?;
        exec(
            &mut tx,
            "INSERT INTO billing_profiles (org_id, statement_name) VALUES ($1, 'Statements')",
            &[org],
        )
        .await?;
        exec(
            &mut tx,
            "INSERT INTO api_keys (org_id, created_by, name, prefix, key_sha256, scopes) \
             VALUES ($1, $2, 'ci', 'ops_live_x', decode(md5('org' || $1::text), 'hex'), '{engagements.read}')",
            &[org, owner],
        )
        .await?;
    }
    for (provider, owner) in [(provider_a, pa_owner), (provider_b, pb_owner)] {
        exec(
            &mut tx,
            "INSERT INTO provider_invitations (provider_id, email, role, token_sha256, expires_at, invited_by) \
             VALUES ($1, 'op-' || $1::text || '@example.test', 'operator', decode(md5('p' || $1::text), 'hex'), \
                     now() + interval '7 days', $2)",
            &[provider, owner],
        )
        .await?;
        exec(
            &mut tx,
            "INSERT INTO api_keys (provider_id, created_by, name, prefix, key_sha256, scopes) \
             VALUES ($1, $2, 'release-bot', 'ops_prov_x', decode(md5('prov' || $1::text), 'hex'), '{provider.catalog.write}')",
            &[provider, owner],
        )
        .await?;
    }
    for (key, value) in [
        ("provider_a", provider_a),
        ("provider_b", provider_b),
        ("provider_c", provider_c),
        ("owner_a", pa_owner),
        ("owner_b", pb_owner),
        ("owner_c", pc_owner),
        ("org_a", org_a),
        ("org_b", org_b),
        ("buyer_a", oa_owner),
        ("buyer_b", ob_owner),
    ] {
        sqlx::query("SELECT set_config($1, $2, true)")
            .bind(format!("ops_test.{key}"))
            .bind(value.to_string())
            .execute(&mut *tx)
            .await?;
    }
    sqlx::raw_sql(TENANCY_FIXTURE)
        .execute(&mut *tx)
        .await
        .context("fixtures/tenancy-world.sql")?;
    tx.commit().await?;
    w.close().await?;

    Ok(World {
        db,
        t: Tenants {
            provider_a,
            provider_a_owner: (pa_owner, pa_owner_email),
            provider_b,
            provider_c,
            provider_b_owner: pb_owner,
            provider_c_owner: pc_owner,
            org_a,
            org_a_owner: (oa_owner, oa_owner_email),
            org_b,
            org_b_owner: ob_owner,
        },
    })
}

/// Turns row-level security off on every table that has it (the control; owner connection).
pub async fn disable_rls(owner_url: &str) -> Result<usize> {
    let mut conn = PgConnection::connect(owner_url).await?;
    let tables: Vec<String> = sqlx::query_scalar(
        "SELECT c.relname::text FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace \
         WHERE n.nspname = 'public' AND c.relkind = 'r' AND c.relrowsecurity ORDER BY 1",
    )
    .fetch_all(&mut conn)
    .await?;
    for t in &tables {
        conn.execute(sqlx::AssertSqlSafe(format!(
            "ALTER TABLE {t} DISABLE ROW LEVEL SECURITY"
        )))
        .await?;
    }
    Ok(tables.len())
}

/// One isolation problem, attributed to a table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    /// The table (or `policy:<table>`, `write:<table>`).
    pub table: String,
    /// What is wrong.
    pub what: String,
}

impl fmt::Display for Finding {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.table, self.what)
    }
}

/// What the probe found and what it looked at.
#[derive(Debug, Default)]
pub struct ProbeReport {
    /// Every problem (empty = isolated).
    pub findings: Vec<Finding>,
    /// RLS tables the app can read, probed row by row.
    pub probed: Vec<String>,
    /// Tenant tables the app cannot read at all (exempt infrastructure, staff-only).
    pub denied: Vec<String>,
}

impl ProbeReport {
    fn add(&mut self, table: &str, what: impl Into<String>) {
        self.findings.push(Finding {
            table: table.to_owned(),
            what: what.into(),
        });
    }

    /// The findings as lines (`table: what`).
    #[must_use]
    pub fn lines(&self) -> Vec<String> {
        self.findings.iter().map(ToString::to_string).collect()
    }
}

/// Catalogue facts about one table of the `public` schema (flags straight from `pg_catalog`).
#[derive(Debug, Clone)]
#[allow(clippy::struct_excessive_bools)]
struct TableFacts {
    name: String,
    rls: bool,
    app_select: bool,
    app_update: bool,
    /// The tenant key that grants visibility to a customer (by the table's policy shape).
    org_col: Option<&'static str>,
    /// The tenant key that grants visibility to a provider (by the table's policy shape).
    provider_col: Option<&'static str>,
    /// Whether the table has an `org_id` / `provider_id` column at all (or is a tenant root).
    tenant_columns: bool,
    /// Policies exist but none has a §3.4 shape name (customer / provider / shared / key / catalogue).
    unknown_shape: bool,
    catalogue: bool,
}

async fn table_facts(conn: &mut PgConnection) -> Result<Vec<TableFacts>> {
    let rows = sqlx::query(
        "SELECT c.relname::text AS name, c.relrowsecurity AS rls,                 has_table_privilege('ever_ops_app', c.oid, 'SELECT') AS app_select,                 has_table_privilege('ever_ops_app', c.oid, 'UPDATE') AS app_update,                 EXISTS (SELECT 1 FROM pg_attribute a WHERE a.attrelid = c.oid AND a.attname = 'org_id'                         AND NOT a.attisdropped) AS has_org,                 EXISTS (SELECT 1 FROM pg_attribute a WHERE a.attrelid = c.oid AND a.attname = 'provider_id'                         AND NOT a.attisdropped) AS has_provider,                 ARRAY(SELECT p.policyname::text FROM pg_policies p                        WHERE p.schemaname = 'public' AND p.tablename = c.relname ORDER BY 1) AS policies          FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace          WHERE n.nspname = 'public' AND c.relkind IN ('r', 'p') AND c.relname <> '_sqlx_migrations'          ORDER BY 1",
    )
    .fetch_all(&mut *conn)
    .await?;
    let mut out = Vec::new();
    for r in rows {
        let name: String = r.try_get("name")?;
        let policies: Vec<String> = r.try_get("policies")?;
        let (org, provider) = match name.as_str() {
            "organizations" => (Some("id"), None),
            "providers" => (None, Some("id")),
            _ => (
                r.try_get::<bool, _>("has_org")?.then_some("org_id"),
                r.try_get::<bool, _>("has_provider")?
                    .then_some("provider_id"),
            ),
        };
        // data-model §3.4 shapes, by policy name: which tenant key grants visibility
        let has = |p: &str| policies.iter().any(|x| x == p);
        let catalogue = policies.iter().any(|p| p.starts_with("catalogue_"));
        let org_shape =
            has("customer_isolation") || has("shared_isolation") || has("key_isolation");
        let provider_shape = has("provider_isolation")
            || has("shared_isolation")
            || has("key_isolation")
            || catalogue;
        let known = org_shape || provider_shape;
        out.push(TableFacts {
            name,
            rls: r.try_get("rls")?,
            app_select: r.try_get("app_select")?,
            app_update: r.try_get("app_update")?,
            org_col: if known {
                org.filter(|_| org_shape)
            } else {
                org
            },
            provider_col: if known {
                provider.filter(|_| provider_shape)
            } else {
                provider
            },
            tenant_columns: org.is_some() || provider.is_some(),
            unknown_shape: !policies.is_empty() && !known,
            catalogue,
        });
    }
    Ok(out)
}

/// The tables tools/tenancy-exempt.txt lists (tenant tables without RLS that the app must not read).
fn exempt_tables() -> Result<BTreeSet<String>> {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../tools/tenancy-exempt.txt"
    );
    let text = std::fs::read_to_string(path).with_context(|| path.to_owned())?;
    Ok(text
        .lines()
        .map(|l| l.split('#').next().unwrap_or("").trim())
        .filter(|l| !l.is_empty())
        .filter_map(|l| l.split_whitespace().next().map(str::to_owned))
        .collect())
}

/// A predicate over the tenant columns with its bind values (`$1 …` in order).
struct Pred {
    sql: String,
    binds: Vec<Uuid>,
}

fn any_of(t: &TableFacts, org: Uuid, provider: Uuid, binds: &mut Vec<Uuid>) -> String {
    let mut terms = Vec::new();
    if let Some(col) = t.org_col {
        binds.push(org);
        terms.push(format!("\"{col}\" = ${}", binds.len()));
    }
    if let Some(col) = t.provider_col {
        binds.push(provider);
        terms.push(format!("\"{col}\" = ${}", binds.len()));
    }
    format!("({})", terms.join(" OR "))
}

/// Rows owned by (org, provider): either key matches.
fn own_pred(t: &TableFacts, org: Uuid, provider: Uuid) -> Pred {
    let mut binds = Vec::new();
    let sql = any_of(t, org, provider, &mut binds);
    Pred { sql, binds }
}

/// Rows of (org B, provider B) that name neither A key.
fn foreign_pred(t: &TableFacts, tn: &Tenants) -> Pred {
    let mut binds = Vec::new();
    let theirs = any_of(t, tn.org_b, tn.provider_b, &mut binds);
    let ours = any_of(t, tn.org_a, tn.provider_a, &mut binds);
    Pred {
        sql: format!("{theirs} AND NOT coalesce({ours}, false)"),
        binds,
    }
}

async fn count_as(
    pool: &PgPool,
    scope: Option<&TenantScope>,
    table: &str,
    pred: &Pred,
) -> Result<i64> {
    let sql = format!("SELECT count(*) FROM \"{table}\" WHERE {}", pred.sql);
    let mut tx = match scope {
        Some(scope) => ever_ops_db::tenant_tx(pool, scope).await?,
        None => pool.begin().await?,
    };
    let mut q = sqlx::query_scalar(sqlx::AssertSqlSafe(sql.clone()));
    for b in &pred.binds {
        q = q.bind(*b);
    }
    let n: i64 = q.fetch_one(&mut *tx).await.with_context(|| sql)?;
    tx.rollback().await?;
    Ok(n)
}

async fn refused(pool: &PgPool, scope: &TenantScope, sql: &str, binds: &[Uuid]) -> Result<bool> {
    let mut tx = ever_ops_db::tenant_tx(pool, scope).await?;
    let mut q = sqlx::query(sqlx::AssertSqlSafe(sql.to_owned()));
    for b in binds {
        q = q.bind(*b);
    }
    let res = q.execute(&mut *tx).await;
    tx.rollback().await?;
    Ok(match res {
        Err(_) => true,
        Ok(done) => done.rows_affected() == 0,
    })
}

/// Policies granted to the app on write must check a tenant key; every policy is for `ever_ops_app`.
async fn policy_findings(conn: &mut PgConnection, report: &mut ProbeReport) -> Result<()> {
    let rows = sqlx::query(
        "SELECT tablename::text AS t, policyname::text AS p, roles::text[] AS roles, cmd::text AS cmd, \
                coalesce(qual, '') AS qual, coalesce(with_check, '') AS with_check \
         FROM pg_policies WHERE schemaname = 'public' ORDER BY 1, 2",
    )
    .fetch_all(&mut *conn)
    .await?;
    let names_key = |e: &str| e.contains("app_org_ids()") || e.contains("app_provider_ids()");
    for r in rows {
        let table: String = r.try_get("t")?;
        let policy: String = r.try_get("p")?;
        let roles: Vec<String> = r.try_get("roles")?;
        let cmd: String = r.try_get("cmd")?;
        let qual: String = r.try_get("qual")?;
        let check: String = r.try_get("with_check")?;
        let key = format!("policy:{table}");
        if roles != ["ever_ops_app"] {
            report.add(
                &key,
                format!("{policy} applies to {roles:?}, not only ever_ops_app"),
            );
        }
        let write_expr = match cmd.as_str() {
            "INSERT" => Some(check.as_str()),
            "UPDATE" | "ALL" => Some(if check.is_empty() {
                qual.as_str()
            } else {
                check.as_str()
            }),
            _ => None,
        };
        if let Some(expr) = write_expr
            && !names_key(expr)
        {
            report.add(
                &key,
                format!("{policy} ({cmd}) lets the app write rows without checking a tenant key"),
            );
        }
        if (cmd == "UPDATE" || cmd == "ALL") && !names_key(&qual) {
            report.add(
                &key,
                format!("{policy} ({cmd}) lets the app reach rows without a tenant key"),
            );
        }
    }
    Ok(())
}

/// Explicit cross-tenant INSERTs (the WITH CHECK side, which the generic UPDATE probe does not reach).
/// `b_op` / `b_team` are provider B's operator person and team (fixture ids, resolved as the worker).
fn insert_probes(
    t: &Tenants,
    b_op: Uuid,
    b_team: Uuid,
) -> Vec<(&'static str, &'static str, Vec<Uuid>)> {
    vec![
        (
            "memberships",
            "INSERT INTO memberships (org_id, user_id, role) \
             SELECT $1, id, 'viewer' FROM users WHERE email = 'owner-c@example.test'",
            vec![t.org_b],
        ),
        (
            "provider_members",
            "INSERT INTO provider_members (provider_id, user_id, role) \
             SELECT $1, id, 'operator' FROM users WHERE email = 'owner-c@example.test'",
            vec![t.provider_b],
        ),
        (
            "people",
            "INSERT INTO people (provider_id, slug, first_name, last_name, display_name, kind, tr) \
             VALUES ($1, 'fx-intruder', 'In', 'Truder', 'In T.', 'contractor', '{\"en\": {}}')",
            vec![t.provider_b],
        ),
        (
            "operator_slots",
            "INSERT INTO operator_slots (provider_id, person_id, slot) \
             SELECT $1, $2, tstzrange('2027-01-04 09:00Z', '2027-01-04 10:00Z')",
            vec![t.provider_b, b_op],
        ),
        (
            "team_members",
            "INSERT INTO team_members (team_id, provider_id, member_kind, person_id, role, instances) \
             VALUES ($2, $1, 'human', $3, 'engineer', 0)",
            vec![t.provider_b, b_team, b_op],
        ),
    ]
}

/// The deterministic id `fixtures/tenancy-world.sql` gives a fixture row (`md5` of its name).
pub async fn fixture_id(conn: &mut PgConnection, name: &str) -> Result<Uuid> {
    Ok(
        sqlx::query_scalar("SELECT md5('ever-ops-tenancy-fixture:' || $1)::uuid")
            .bind(name)
            .fetch_one(conn)
            .await?,
    )
}

/// Probes every table as `ever_ops_app` (see the module doc). `worker_url` reads the truth (BYPASSRLS).
#[allow(clippy::too_many_lines)]
pub async fn probe_report(db: &TestDb, t: &Tenants) -> Result<ProbeReport> {
    let mut report = ProbeReport::default();
    let mut admin = PgConnection::connect(&db.worker_url).await?;
    let facts = table_facts(&mut admin).await?;
    let exempt = exempt_tables()?;
    policy_findings(&mut admin, &mut report).await?;
    let b_op = fixture_id(&mut admin, "b-op").await?;
    let b_team = fixture_id(&mut admin, "b-team").await?;
    admin.close().await?;

    let worker = ever_ops_db::connect(&db.worker_url, 2, "test:probe-truth").await?;
    let app = ever_ops_db::connect(&db.app_url, 2, "test:probe").await?;
    let scope_a = TenantScope {
        org_ids: vec![t.org_a],
        provider_ids: vec![t.provider_a],
    };
    let anonymous = TenantScope {
        org_ids: vec![],
        provider_ids: vec![],
    };
    let everything = Pred {
        sql: "true".to_owned(),
        binds: vec![],
    };

    for f in &facts {
        let tenant = f.tenant_columns;
        if f.unknown_shape {
            report.add(
                &f.name,
                "policies have no data-model §3.4 shape name (customer_ / provider_ / shared_ / key_isolation, catalogue_*)",
            );
        }
        if exempt.contains(&f.name) {
            if f.app_select {
                report.add(
                    &f.name,
                    "exempt from RLS (tools/tenancy-exempt.txt) yet readable by ever_ops_app",
                );
            }
            report.denied.push(f.name.clone());
            continue;
        }
        if !tenant {
            continue;
        }
        if !f.rls {
            // Reported, and still probed below: what leaks is the evidence.
            report.add(&f.name, "tenant table without row-level security");
        }
        if !f.app_select {
            report.denied.push(f.name.clone());
            continue;
        }
        if f.org_col.is_none() && f.provider_col.is_none() {
            report.add(
                &f.name,
                "its policy shape names no tenant column the table has",
            );
            continue;
        }
        report.probed.push(f.name.clone());

        let own = own_pred(f, t.org_a, t.provider_a);
        let foreign = foreign_pred(f, t);
        let own_total = count_as(&worker, None, &f.name, &own).await?;
        let foreign_total = count_as(&worker, None, &f.name, &foreign).await?;
        if own_total == 0 {
            report.add(
                &f.name,
                "fixture has no row of tenant A (green by absence: extend fixtures/tenancy-world.sql)",
            );
        }
        if foreign_total == 0 {
            report.add(
                &f.name,
                "fixture has no row of tenant B (green by absence: extend fixtures/tenancy-world.sql)",
            );
        }

        let leaked = count_as(&app, Some(&scope_a), &f.name, &foreign).await?;
        if leaked != 0 {
            report.add(
                &f.name,
                format!("{leaked} row(s) of the other tenant are visible"),
            );
        }
        let own_seen = count_as(&app, Some(&scope_a), &f.name, &own).await?;
        if own_seen != own_total {
            report.add(
                &f.name,
                format!("only {own_seen} of {own_total} own rows are visible"),
            );
        }
        let anon_foreign = count_as(&app, Some(&anonymous), &f.name, &foreign).await?;
        if anon_foreign != 0 {
            report.add(
                &f.name,
                format!("{anon_foreign} private row(s) of tenant B are visible without any scope"),
            );
        }
        if f.catalogue {
            let public = Pred {
                sql: format!("\"{}\" = $1", f.provider_col.unwrap_or("provider_id")),
                binds: vec![t.provider_c],
            };
            let c_total = count_as(&worker, None, &f.name, &public).await?;
            if c_total == 0 {
                report.add(
                    &f.name,
                    "fixture has no published row of provider C (catalogue visibility untested)",
                );
            } else if count_as(&app, Some(&scope_a), &f.name, &public).await? == 0 {
                report.add(
                    &f.name,
                    "published catalogue rows of an active provider are not visible (over-restricted)",
                );
            }
        } else {
            let anon_all = count_as(&app, Some(&anonymous), &f.name, &everything).await?;
            if anon_all != 0 {
                report.add(
                    &f.name,
                    format!("{anon_all} row(s) are visible without any tenant scope"),
                );
            }
        }
        if f.app_update {
            let col = f.provider_col.or(f.org_col).unwrap_or("id");
            let sql = format!(
                "UPDATE \"{}\" SET \"{col}\" = \"{col}\" WHERE {}",
                f.name, foreign.sql
            );
            if !refused(&app, &scope_a, &sql, &foreign.binds).await? {
                report.add(
                    &format!("write:{}", f.name),
                    "an UPDATE of the other tenant's rows was not refused",
                );
            }
        }
    }

    for (table, sql, binds) in insert_probes(t, b_op, b_team) {
        if !refused(&app, &scope_a, sql, &binds).await? {
            report.add(
                &format!("write:{table}"),
                "an INSERT into the other tenant was not refused",
            );
        }
    }
    app.close().await;
    worker.close().await;
    Ok(report)
}

/// The probe's findings as lines (empty = isolated).
pub async fn probe(db: &TestDb, t: &Tenants) -> Result<Vec<String>> {
    Ok(probe_report(db, t).await?.lines())
}

/// Runs `sql` (one or more statements) as `ever_ops_worker` in one transaction and commits — deferred constraint
/// triggers fire at commit — then asserts it was refused with a message containing `expect`.
pub async fn expect_refused(w: &World, sql: &str, expect: &str) -> Result<()> {
    let mut conn = PgConnection::connect(&w.db.worker_url).await?;
    let mut tx = conn.begin().await?;
    let res = match sqlx::raw_sql(sqlx::AssertSqlSafe(sql.to_owned()))
        .execute(&mut *tx)
        .await
    {
        Ok(_) => tx.commit().await,
        Err(e) => Err(e),
    };
    let err = match res {
        Ok(()) => anyhow::bail!("accepted, expected a refusal containing {expect:?}: {sql}"),
        Err(e) => e.to_string(),
    };
    anyhow::ensure!(
        err.contains(expect),
        "refused for the wrong reason (wanted {expect:?}): {err}\n  {sql}"
    );
    Ok(())
}

/// Runs `sql` as `ever_ops_worker` in one transaction and commits; the positive control of a refusal test.
pub async fn expect_accepted(w: &World, sql: &str) -> Result<()> {
    let mut conn = PgConnection::connect(&w.db.worker_url).await?;
    let mut tx = conn.begin().await?;
    sqlx::raw_sql(sqlx::AssertSqlSafe(sql.to_owned()))
        .execute(&mut *tx)
        .await
        .with_context(|| sql.to_owned())?;
    tx.commit()
        .await
        .with_context(|| format!("commit: {sql}"))?;
    Ok(())
}
