// SPDX-License-Identifier: Apache-2.0
//! Catalogue invariants enforced by the database (data-model §4.2):
//! each case runs as `ever_ops_worker` (BYPASSRLS — the integrity triggers and constraints still bite)
//! and must be refused with its own message. The fixture world itself is the positive control: every
//! shape below exists there in its valid form.

use ever_ops_integration_tests::{expect_refused, fixture_id, world};
use sqlx::{Connection, PgConnection};

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn catalogue_invariants_are_database_constraints() -> anyhow::Result<()> {
    let w = world().await?;
    let mut conn = PgConnection::connect(&w.db.worker_url).await?;
    let a_op = fixture_id(&mut conn, "a-op").await?;
    let a_lead = fixture_id(&mut conn, "a-lead").await?;
    let a_team = fixture_id(&mut conn, "a-team").await?;
    let a_link = fixture_id(&mut conn, "a-link").await?;
    let a_operated = fixture_id(&mut conn, "a-operated").await?;
    let b_op = fixture_id(&mut conn, "b-op").await?;
    let b_operated = fixture_id(&mut conn, "b-operated").await?;
    let c_lead = fixture_id(&mut conn, "c-lead").await?;
    conn.close().await?;
    let pa = w.t.provider_a;

    let cases: Vec<(String, &str)> = vec![
        // one provider per team; members, operators and leads of the same provider
        (
            format!(
                "INSERT INTO team_members (team_id, member_kind, agent_profile_id, role, operator_person_id) \
                 VALUES ('{a_team}', 'agent', '{b_operated}', 'engineer', '{b_op}')"
            ),
            "belongs to provider",
        ),
        (
            format!(
                "INSERT INTO teams (provider_id, slug, name, lead_operator_person_id, tr) \
                 VALUES ('{pa}', 'fx-bad-lead', 'Bad', '{c_lead}', '{{\"en\": {{}}}}')"
            ),
            "belongs to provider",
        ),
        // an operated agent member has an operator; an automated one has none and the provider's acceptance
        (
            format!(
                "INSERT INTO team_members (team_id, member_kind, agent_profile_id, role) \
                 VALUES ('{a_team}', 'agent', '{a_operated}', 'engineer')"
            ),
            "team_members_check",
        ),
        // an operated agent needs a default operator
        (
            format!(
                "INSERT INTO agent_profiles (provider_id, slug, name, tier, repo_full_name, avatar_path, \
                 runtimes_supported, runtime_default, tech_list, tr) \
                 VALUES ('{pa}', 'fx-no-op', 'No Op', 'senior', 'x/agent-no-op', '/a.png', '{{claude-code}}', \
                 'claude-code', 'Go', '{{\"en\": {{}}}}')"
            ),
            "agent_profiles_operator_when_managed",
        ),
        // unknown runtime
        (
            format!(
                "INSERT INTO agent_profiles (provider_id, slug, name, tier, repo_full_name, avatar_path, \
                 default_operator_person_id, runtimes_supported, runtime_default, tech_list, tr) \
                 VALUES ('{pa}', 'fx-bad-rt', 'Bad RT', 'senior', 'x/agent-bad-rt', '/a.png', '{a_op}', \
                 '{{gpt-pilot}}', 'gpt-pilot', 'Go', '{{\"en\": {{}}}}')"
            ),
            "agent_profiles_runtimes_known",
        ),
        // D7: catalogue text needs English and known locales only
        (
            format!("UPDATE people SET tr = '{{\"xx\": {{}}}}' WHERE id = '{a_op}'"),
            "must contain en",
        ),
        // people.is_operator ⇒ a live operator membership (checked at commit)
        (
            format!("UPDATE people SET is_operator = true WHERE id = '{a_lead}'"),
            "has no live operator membership",
        ),
        // M9 / Now-vs-Ops: the Ever Now mirror is append-only and never edited in Ever Ops
        (
            format!(
                "UPDATE ever_now_price_mirror SET hourly_minor = 1 WHERE profile_link_id = '{a_link}'"
            ),
            "append-only",
        ),
        // a team's billing mode follows the newest mirrored listing once one exists
        (
            format!(
                "INSERT INTO ever_now_profile_links (subject_kind, subject_id, workspace_ref, handle, kind) \
                 VALUES ('team', '{a_team}', 'ws-a', 'fx-a-team', 'team'); \
                 INSERT INTO ever_now_price_mirror (profile_link_id, subject_kind, subject_ref, team_billing_mode, \
                   team_hourly_minor, source_version, read_at) \
                 SELECT id, 'team', '{a_team}', 'per_member', NULL, 'rev-1', '2026-11-01' \
                 FROM ever_now_profile_links WHERE handle = 'fx-a-team'; \
                 UPDATE teams SET billing_mode = 'team_rate' WHERE id = '{a_team}'"
            ),
            "is mirrored from Ever Now",
        ),
        // the mirror row must describe its link's subject
        (
            format!(
                "INSERT INTO ever_now_price_mirror (profile_link_id, subject_kind, subject_ref, hourly_minor, \
                 source_version, read_at) VALUES ('{a_link}', 'agent_profile', '{b_operated}', 2900, 'rev-x', now())"
            ),
            "mirror row names subject",
        ),
        // Operated only on an agent / team link; never Operated and Automated together
        (
            format!(
                "INSERT INTO ever_now_profile_links (subject_kind, subject_id, workspace_ref, handle, kind, badges) \
                 VALUES ('person', '{a_op}', 'ws-a', 'fx-a-op', 'human', '{{human,operated}}')"
            ),
            "ever_now_profile_links_badges_fit",
        ),
        // a link of provider A's agent cannot be filed under provider B
        (
            format!(
                "INSERT INTO ever_now_profile_links (provider_id, subject_kind, subject_id, workspace_ref, handle, kind) \
                 VALUES ('{}', 'agent', '{a_operated}', 'ws-b', 'fx-stolen', 'agent')",
                w.t.provider_b
            ),
            "belongs to provider",
        ),
        // an operator cannot hold two overlapping slots
        (
            format!(
                "INSERT INTO operator_slots (provider_id, person_id, slot) \
                 VALUES ('{pa}', '{a_op}', tstzrange('2026-11-02 12:00Z', '2026-11-02 14:00Z'))"
            ),
            "operator_slots_person_id_slot_excl",
        ),
        // certification: operator and agent of the same provider
        (
            format!(
                "INSERT INTO operator_certifications (provider_id, person_id, agent_profile_id, certified_at, \
                 certified_by, evidence) VALUES ('{pa}', '{a_op}', '{b_operated}', now(), '{}', '{{}}')",
                w.t.provider_a_owner.0
            ),
            "belongs to provider",
        ),
        // no hard deletes (D6): no role but the owner has DELETE (the owner meets the no-delete trigger)
        (
            format!("DELETE FROM ever_now_profile_links WHERE id = '{a_link}'"),
            "permission denied",
        ),
        // a release is immutable apart from its status
        (
            format!(
                "UPDATE agent_releases SET git_sha = repeat('b', 40) WHERE agent_profile_id = '{a_operated}'"
            ),
            "a release is immutable",
        ),
    ];
    for (sql, expect) in &cases {
        expect_refused(&w, sql, expect).await?;
    }

    // the composition guard: A's team is publishable, a team with an uncertified operator is not
    let mut conn = PgConnection::connect(&w.db.worker_url).await?;
    let ok: Vec<String> = sqlx::query_scalar("SELECT unnest(teams_publishable($1))")
        .bind(a_team)
        .fetch_all(&mut conn)
        .await?;
    assert!(
        ok.is_empty(),
        "fixture team A should be publishable: {ok:?}"
    );
    sqlx::query("UPDATE operator_certifications SET revoked_at = certified_at + interval '1 day' WHERE person_id = $1")
        .bind(a_op)
        .execute(&mut conn)
        .await?;
    let problems: Vec<String> = sqlx::query_scalar("SELECT unnest(teams_publishable($1))")
        .bind(a_team)
        .fetch_all(&mut conn)
        .await?;
    assert!(
        problems
            .iter()
            .any(|p| p.contains("holds no live certification")),
        "an uncertified operator must block publication: {problems:?}"
    );
    conn.close().await?;
    w.db.drop_database().await?;
    Ok(())
}
