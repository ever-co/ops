// SPDX-License-Identifier: Apache-2.0
//! `import-provider-roster` (docs/catalogue-implementation.md): Sample Agency's roster — 8 humans, 25 agents, 5 teams —
//! and the agents' releases from an agents registry (`agent.lock.json`).
//! - `sample_agency_roster_on_a_fresh_database` — counts, the profile, title and skill facts, the release from the
//!   registry (an rc version on `stage`, no listing proposal stored), and a second run that changes NOTHING (every
//!   column of every table compared).
//! - `sample_agency_roster_on_top_of_the_seed` — the import corrects the `sample-agency` seed (tiers, titles, copy,
//!   Outpost Crew's specialist seat) on the seed's own ids, then is a no-op.
//! - `seats_that_leave_the_roster_are_closed_not_deleted`
//! - `the_importer_refuses_what_the_catalogue_refuses` — controls: title, specialist tier, uncertified team
//!   operator, a price field, another provider's slug, a tampered lock, a lock of another provider.

use std::collections::BTreeMap;
use std::path::PathBuf;

use anyhow::Result;
use ever_ops_db::BackupAck;
use ever_ops_db::seeds::{self, SeedOptions, SeedSet};
use ever_ops_domain_catalog::roster::{self, ImportOptions, RosterError};
use ever_ops_test_utils::TestDb;
use sqlx::{Connection, PgConnection};

const SAMPLE_AGENCY: &str = include_str!("../../cli/rosters/sample-agency.toml");
const OWNER: &str = "rhea@sample-agency.example.test";

fn registry_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("fixtures/agents-registry")
}

async fn migrated() -> Result<TestDb> {
    let db = TestDb::create().await?;
    let owner = ever_ops_db::connect(&db.owner_url, 1, "test:migrate").await?;
    ever_ops_db::migrate(&owner, BackupAck::None).await?;
    owner.close().await;
    Ok(db)
}

async fn seed(db: &TestDb, set: SeedSet) -> Result<()> {
    let pool = ever_ops_db::connect(&db.worker_url, 1, "test:seed").await?;
    let options = SeedOptions {
        owner_email: Some(OWNER.to_owned()),
        ..SeedOptions::default()
    };
    seeds::apply(&pool, set, &options).await?;
    pool.close().await;
    Ok(())
}

async fn import(
    db: &TestDb,
    text: &str,
    registry: bool,
) -> Result<roster::ImportReport, RosterError> {
    let pool = ever_ops_db::connect(&db.worker_url, 1, "test:import")
        .await
        .map_err(|e| RosterError::Conflict(e.to_string()))?;
    let releases = if registry {
        roster::read_registry_dir(&registry_dir())?
    } else {
        Vec::new()
    };
    let r = roster::parse(text)?;
    let report = roster::import(
        &pool,
        &r,
        &ImportOptions {
            owner_email: Some(OWNER.to_owned()),
            releases,
        },
        false,
    )
    .await;
    pool.close().await;
    report
}

/// One md5 per table over every column of every row.
async fn fingerprint(url: &str) -> Result<BTreeMap<String, String>> {
    let mut conn = PgConnection::connect(url).await?;
    let tables: Vec<String> = sqlx::query_scalar(
        "SELECT table_name::text FROM information_schema.tables WHERE table_schema = 'public' \
           AND table_type = 'BASE TABLE' AND table_name <> '_sqlx_migrations' ORDER BY 1",
    )
    .fetch_all(&mut conn)
    .await?;
    let mut out = BTreeMap::new();
    for t in tables {
        let fp: String = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
            "SELECT count(*)::text || ':' || md5(coalesce(string_agg(x::text, E'\\n' ORDER BY x::text), '')) FROM \"{t}\" x"
        )))
        .fetch_one(&mut conn)
        .await?;
        out.insert(t, fp);
    }
    conn.close().await?;
    Ok(out)
}

fn changed(a: &BTreeMap<String, String>, b: &BTreeMap<String, String>) -> Vec<String> {
    a.iter()
        .filter(|(k, v)| b.get(*k) != Some(*v))
        .map(|(k, _)| k.clone())
        .collect()
}

async fn scalar<T>(db: &TestDb, sql: &str) -> Result<T>
where
    T: for<'r> sqlx::Decode<'r, sqlx::Postgres> + sqlx::Type<sqlx::Postgres> + Send + Unpin,
{
    let mut conn = PgConnection::connect(&db.admin_url).await?;
    let v: T = sqlx::query_scalar(sqlx::AssertSqlSafe(sql.to_owned()))
        .fetch_one(&mut conn)
        .await?;
    conn.close().await?;
    Ok(v)
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn sample_agency_roster_on_a_fresh_database() -> Result<()> {
    let db = migrated().await?;
    seed(&db, SeedSet::Platform).await?;
    let rep = import(&db, SAMPLE_AGENCY, true).await?;
    assert_eq!(rep.provider_row.created, 1, "{rep:#?}");
    assert_eq!(rep.humans.created, 8, "{rep:#?}");
    assert_eq!(rep.agents.created, 25, "{rep:#?}");
    assert_eq!(rep.teams.created, 5, "{rep:#?}");
    assert_eq!(
        rep.team_members.created, 18,
        "5 leads + 13 agent seats: {rep:#?}"
    );
    assert_eq!(
        rep.certifications.created, 26,
        "25 default operators + Yuna V. for Copper Marten"
    );
    assert_eq!(rep.releases.created, 1, "jolt-crane from the registry");
    assert_eq!(
        rep.memberships.created, 1,
        "the owner (no other e-mail is invented)"
    );
    assert!(
        rep.notes
            .iter()
            .any(|n| n.contains("24 agent(s) without a release")),
        "{:?}",
        rep.notes
    );

    // humans linked to their Ever Now human profiles, under their slugs
    let rhea: String = scalar(&db, "SELECT ever_now_url FROM people WHERE slug = 'rhea-s'").await?;
    assert_eq!(rhea, "https://now.ever.co/@rhea-s");
    let linked: i64 =
        scalar(&db, "SELECT count(*) FROM people WHERE ever_now_url ~ '^https://now\\.ever\\.co/@[a-z0-9-]+$' AND sold_alone_in_ops").await?;
    assert_eq!(linked, 8);
    // titles, tiers, profile fields: skills from the tech list, nothing invented
    let bad_titles: i64 = scalar(
        &db,
        "SELECT count(*) FROM agent_profiles WHERE NOT (tr->'en'->>'title' LIKE 'Virtual %') \
           OR (tier = 'senior' AND tr->'en'->>'title' NOT LIKE '%Senior%') \
           OR (tier = 'lead' AND tr->'en'->>'title' NOT LIKE '%Lead%') \
           OR (tier = 'engineer' AND tr->'en'->>'title' ~ '(Senior|Lead)') OR tier = 'specialist'",
    )
    .await?;
    assert_eq!(bad_titles, 0);
    let tiers: String = scalar(
        &db,
        "SELECT string_agg(slug || '=' || tier, ',' ORDER BY slug) FROM agent_profiles \
          WHERE slug IN ('keel-vireo','marble-sparrow','inlet-tern','dapple-otter')",
    )
    .await?;
    assert_eq!(
        tiers,
        "dapple-otter=engineer,inlet-tern=senior,keel-vireo=senior,marble-sparrow=senior"
    );
    let no_skills: i64 = scalar(
        &db,
        "SELECT count(*) FROM agent_profiles WHERE cardinality(skills) = 0",
    )
    .await?;
    assert_eq!(no_skills, 0);
    let with_track: i64 = scalar(
        &db,
        "SELECT count(*) FROM agent_profiles WHERE track_record <> '[]'::jsonb",
    )
    .await?;
    assert_eq!(with_track, 0, "track records are never invented");
    let with_summary: i64 = scalar(
        &db,
        "SELECT count(*) FROM agent_profiles WHERE coalesce(tr->'en'->>'experience_summary', '') <> ''",
    )
    .await?;
    assert_eq!(with_summary, 1, "only jolt-crane, from its own manifest");
    let operated: i64 = scalar(&db, "SELECT count(*) FROM agent_profiles WHERE managed AND default_operator_person_id IS NOT NULL").await?;
    assert_eq!(operated, 25);
    // the release: rc version on stage, the lock's hash kept, no listing proposal stored (Now-vs-Ops)
    let rel: String = scalar(
        &db,
        "SELECT r.version || '|' || r.channel || '|' || r.status || '|' || (r.manifest->'pricing' ? 'rate_cents')::text \
                || '|' || length(r.lock_sha256) \
         FROM agent_profiles a JOIN agent_releases r ON r.id = a.current_release_id WHERE a.slug = 'jolt-crane'",
    )
    .await?;
    assert_eq!(rel, "0.1.0-rc.1|stage|available|false|64");
    // teams: billing mode as the initial value, Outpost Crew's specialist seat, every operated seat certified
    let teams: String = scalar(
        &db,
        "SELECT string_agg(t.slug || ':' || t.billing_mode || ':' || (SELECT count(*) FROM team_members m \
           WHERE m.team_id = t.id AND upper_inf(m.active_during)), ',' ORDER BY t.slug) FROM teams t",
    )
    .await?;
    assert_eq!(
        teams,
        "jigsaw-squad:team_rate:4,lattice-pod:team_rate:4,mosaic-unit:team_rate:4,outpost-crew:team_rate:3,prism-studio:team_rate:3"
    );
    let uncertified: i64 = scalar(
        &db,
        "SELECT count(*) FROM team_members m WHERE m.managed AND NOT EXISTS (SELECT 1 FROM operator_certifications c \
           WHERE c.person_id = m.operator_person_id AND c.agent_profile_id = m.agent_profile_id AND c.revoked_at IS NULL)",
    )
    .await?;
    assert_eq!(uncertified, 0);
    let onyx: String = scalar(
        &db,
        "SELECT m.role::text FROM team_members m JOIN agent_profiles a ON a.id = m.agent_profile_id \
           JOIN teams t ON t.id = m.team_id WHERE t.slug = 'outpost-crew' AND a.slug = 'onyx-vortex'",
    )
    .await?;
    assert_eq!(onyx, "specialist");
    // the catalogue's own composition guard: only teams whose agents all have a release are publishable
    let lattice_pod: Vec<String> = scalar(
        &db,
        "SELECT teams_publishable(id) FROM teams WHERE slug = 'lattice-pod'",
    )
    .await?;
    assert!(
        lattice_pod
            .iter()
            .all(|p| p.contains("has no available current release")),
        "{lattice_pod:?}"
    );
    assert!(
        !lattice_pod.iter().any(|p| p.contains("jolt-crane")),
        "jolt has its release: {lattice_pod:?}"
    );
    // no price anywhere (M9): the mirror is empty, nothing priced was written
    let mirror: i64 = scalar(&db, "SELECT count(*) FROM ever_now_price_mirror").await?;
    assert_eq!(mirror, 0);

    // a second run changes nothing (every column of every table)
    let before = fingerprint(&db.admin_url).await?;
    let again = import(&db, SAMPLE_AGENCY, true).await?;
    assert!(!again.changed(), "second run changed something: {again:#?}");
    assert_eq!(again.agents.unchanged, 25);
    assert_eq!(again.team_members.unchanged, 18);
    let after = fingerprint(&db.admin_url).await?;
    assert!(
        changed(&before, &after).is_empty(),
        "rows changed: {:?}",
        changed(&before, &after)
    );
    db.drop_database().await
}

#[tokio::test]
async fn sample_agency_roster_on_top_of_the_seed() -> Result<()> {
    let db = migrated().await?;
    seed(&db, SeedSet::SampleAgency).await?;
    let seeded_ids: String = scalar(
        &db,
        "SELECT md5(string_agg(id::text, ',' ORDER BY id)) FROM (SELECT id FROM people UNION ALL SELECT id FROM agent_profiles \
           UNION ALL SELECT id FROM teams UNION ALL SELECT id FROM team_members) x",
    )
    .await?;
    let rep = import(&db, SAMPLE_AGENCY, false).await?;
    assert_eq!(
        rep.provider_row.created + rep.humans.created + rep.agents.created + rep.teams.created,
        0,
        "{rep:#?}"
    );
    assert_eq!(
        rep.agents.updated, 25,
        "copy, skills and the specialists' tiers: {rep:#?}"
    );
    assert_eq!(rep.teams.updated, 5, "descriptions + what we do: {rep:#?}");
    assert_eq!(
        rep.team_members.updated, 1,
        "Outpost Crew: Onyx Vortex is the specialist seat: {rep:#?}"
    );
    assert_eq!(
        rep.certifications.changed(),
        0,
        "the seed's 26 certifications are the roster's"
    );
    let ids_now: String = scalar(
        &db,
        "SELECT md5(string_agg(id::text, ',' ORDER BY id)) FROM (SELECT id FROM people UNION ALL SELECT id FROM agent_profiles \
           UNION ALL SELECT id FROM teams UNION ALL SELECT id FROM team_members) x",
    )
    .await?;
    assert_eq!(
        seeded_ids, ids_now,
        "the import works on the seed's own rows"
    );
    let specialists: i64 = scalar(
        &db,
        "SELECT count(*) FROM agent_profiles WHERE tier = 'specialist'",
    )
    .await?;
    assert_eq!(specialists, 0);
    // the blocked placeholder releases stay (no registry given): nothing can start on an unbuilt agent
    let blocked: i64 = scalar(
        &db,
        "SELECT count(*) FROM agent_releases WHERE status = 'blocked'",
    )
    .await?;
    assert_eq!(blocked, 25);
    let before = fingerprint(&db.admin_url).await?;
    let again = import(&db, SAMPLE_AGENCY, false).await?;
    assert!(!again.changed(), "{again:#?}");
    assert!(changed(&before, &fingerprint(&db.admin_url).await?).is_empty());
    db.drop_database().await
}

#[tokio::test]
async fn seats_that_leave_the_roster_are_closed_not_deleted() -> Result<()> {
    let db = migrated().await?;
    seed(&db, SeedSet::Platform).await?;
    import(&db, SAMPLE_AGENCY, false).await?;
    let without_dapple =
        SAMPLE_AGENCY.replacen("  { agent = \"dapple-otter\", role = \"qa\" },\n", "", 1);
    assert_ne!(without_dapple, SAMPLE_AGENCY);
    let rep = import(&db, &without_dapple, false).await?;
    assert_eq!(rep.team_members.updated, 1, "{rep:#?}");
    let seats: String = scalar(
        &db,
        "SELECT count(*)::text || '/' || count(*) FILTER (WHERE upper_inf(m.active_during))::text \
         FROM team_members m JOIN teams t ON t.id = m.team_id WHERE t.slug = 'jigsaw-squad'",
    )
    .await?;
    assert_eq!(seats, "4/3", "the seat is kept, closed");
    // and comes back on the same row
    let rep = import(&db, SAMPLE_AGENCY, false).await?;
    assert_eq!(rep.team_members.updated, 1, "{rep:#?}");
    let seats: String = scalar(
        &db,
        "SELECT count(*)::text || '/' || count(*) FILTER (WHERE upper_inf(m.active_during))::text \
         FROM team_members m JOIN teams t ON t.id = m.team_id WHERE t.slug = 'jigsaw-squad'",
    )
    .await?;
    assert_eq!(seats, "4/4");
    db.drop_database().await
}

#[tokio::test]
async fn the_importer_refuses_what_the_catalogue_refuses() -> Result<()> {
    let invalid = |text: &str| -> Vec<String> {
        match roster::parse(text) {
            Ok(r) => roster::validate(&r),
            Err(e) => vec![e.to_string()],
        }
    };
    assert!(
        invalid(SAMPLE_AGENCY).is_empty(),
        "{:?}",
        invalid(SAMPLE_AGENCY)
    );
    // a Senior-tier agent without "Senior", and a title without "Virtual"
    let p = invalid(&SAMPLE_AGENCY.replacen(
        "title = \"Virtual Senior Full Stack Engineer\"\ntier = \"senior\"",
        "title = \"Virtual Full Stack Engineer\"\ntier = \"senior\"",
        1,
    ));
    assert!(p.iter().any(|x| x.contains("tier's seniority")), "{p:?}");
    let p = invalid(&SAMPLE_AGENCY.replacen(
        "title = \"Virtual QA Engineer\"",
        "title = \"QA Engineer\"",
        1,
    ));
    assert!(p.iter().any(|x| x.contains("tier's seniority")), "{p:?}");
    // no specialist tier
    let p = invalid(&SAMPLE_AGENCY.replacen(
        "tier = \"engineer\"\ncategory = \"qa\"",
        "tier = \"specialist\"\ncategory = \"qa\"",
        1,
    ));
    assert!(
        p.iter()
            .any(|x| x.contains("specialists are priced at a tier")),
        "{p:?}"
    );
    // an operated seat driven by an operator who is not certified for that agent
    let p = invalid(&SAMPLE_AGENCY.replacen(
        "{ agent = \"ochre-vale\", role = \"engineer\" }",
        "{ agent = \"ochre-vale\", role = \"engineer\", operator = \"yuna-v\" }",
        1,
    ));
    assert!(p.iter().any(|x| x.contains("not certified")), "{p:?}");
    // Now-vs-Ops: a price has no field to land in
    let priced = SAMPLE_AGENCY.replacen(
        "billing_mode = \"team_rate\"\nfeatured = true\nposition = 1",
        "billing_mode = \"team_rate\"\nteam_hourly_usd = 85\nfeatured = true\nposition = 1",
        1,
    );
    assert_ne!(priced, SAMPLE_AGENCY);
    let p = invalid(&priced);
    assert!(p.iter().any(|x| x.contains("unknown field")), "{p:?}");

    // database refusals: a slug held by another provider
    let db = migrated().await?;
    seed(&db, SeedSet::Platform).await?;
    let other = SAMPLE_AGENCY
        .replacen("slug = \"sample-agency\"", "slug = \"other-agency\"", 1)
        .replacen("kind = \"internal\"", "kind = \"agency\"", 1);
    import(&db, SAMPLE_AGENCY, false).await?;
    let err = import(&db, &other, false)
        .await
        .err()
        .map(|e| e.to_string())
        .unwrap_or_default();
    assert!(err.contains("belongs to another provider"), "{err}");

    // a tampered lock (its sha no longer matches the registry) and a lock of another provider
    let index = std::fs::read(registry_dir().join("registry.json"))?;
    let tampered = roster::read_registry(&index, |rel| {
        let mut b = std::fs::read(registry_dir().join(rel))?;
        b.push(b'\n');
        Ok(b)
    });
    assert!(matches!(tampered, Err(RosterError::Registry(m)) if m.contains("lock_sha256")));
    let foreign_lock = std::fs::read(
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("fixtures/agent-locks/nova-quill.agent.lock.json"),
    )?;
    let sha = {
        use sha2::Digest as _;
        hex::encode(sha2::Sha256::digest(&foreign_lock))
    };
    let index = String::from_utf8(index)?.replace(
        "57ea88df738cc672ca61b8aa5d7e15e483d2d24ccc2ccb0e7563abb642b05035",
        &sha,
    );
    let foreign = roster::read_registry(index.as_bytes(), |_| Ok(foreign_lock.clone()));
    assert!(matches!(foreign, Err(RosterError::Registry(m)) if m.contains("provider")));
    db.drop_database().await
}
