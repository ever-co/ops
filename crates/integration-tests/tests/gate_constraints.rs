// SPDX-License-Identifier: Apache-2.0
//! Engagement, gate-mode, fleet and work invariants enforced by the database (data-model §4.3–§4.6, §4.13).
//! Each refusal runs as `ever_ops_worker` (BYPASSRLS — the integrity triggers still bite) and must fail with its own message; the positive controls next to them prove the
//! valid shape is accepted, so a refusal is never "everything is refused".

use ever_ops_integration_tests::{expect_accepted, expect_refused, fixture_id, world};
use sqlx::{Connection, PgConnection};

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn gate_modes_deploys_and_merges_are_database_constraints() -> anyhow::Result<()> {
    let w = world().await?;
    let mut conn = PgConnection::connect(&w.db.worker_url).await?;
    let mut id = std::collections::HashMap::new();
    for name in [
        "a-eng",
        "a-team-eng",
        "a-team",
        "a-inst-auto",
        "a-inst-team",
        "a-op",
        "a-consent",
        "a-waiver",
        "a-operated",
        "a-automated",
        "a-automated-rel",
        "b-conn",
        "legal-waiver-no-gate",
        "legal-deploy-consent",
        "a-approval-buyer",
    ] {
        id.insert(name, fixture_id(&mut conn, name).await?);
    }
    conn.close().await?;
    let (pa, oa) = (w.t.provider_a, w.t.org_a);
    let buyer_a = w.t.org_a_owner.0;
    let owner_a = w.t.provider_a_owner.0;
    let i = |k: &str| id[k];

    // A fresh engagement of A with no agent attached yet (operated or automated decided later).
    let new_eng = |code: &str| {
        format!(
            "INSERT INTO engagements (id, org_id, provider_id, kind, code, channel, direct_source) \
             VALUES (md5('{code}')::uuid, '{oa}', '{pa}', 'agent', '{code}', 'direct', 'offline');"
        )
    };

    let cases: Vec<(String, &str)> = vec![
        // provider_decides / no_gate need a current waiver of that mode (checked at commit)
        (
            format!(
                "{} UPDATE engagements SET gate_mode = 'no_gate' WHERE code = 'FX-T1'",
                new_eng("FX-T1")
            ),
            "without a current waiver",
        ),
        // trusted kinds are class R / G only — never a deploy, a merge or a floor kind
        (
            format!(
                "UPDATE engagements SET trusted_action_kinds = '{{deploy.preview}}' WHERE id = '{}'",
                i("a-eng")
            ),
            "check constraint",
        ),
        (
            format!(
                "UPDATE engagements SET gate_mode = 'provider_decides', trusted_action_kinds = '{{pr.merge}}' WHERE id = '{}'",
                i("a-eng")
            ),
            "engagements_trusted_kinds_allowed",
        ),
        // a waiver is accepted by an owner of the org — not a provider member
        (
            format!(
                "{} INSERT INTO waiver_acceptances (engagement_id, gate_mode, legal_version_id, waiver_text_sha256, accepted_by) \
                 VALUES (md5('FX-T2')::uuid, 'no_gate', '{}', sha256('x'), '{owner_a}')",
                new_eng("FX-T2"),
                i("legal-waiver-no-gate")
            ),
            "accepted by an owner",
        ),
        // a waiver names a published waiver document of its own mode
        (
            format!(
                "{} INSERT INTO waiver_acceptances (engagement_id, gate_mode, legal_version_id, waiver_text_sha256, accepted_by) \
                 VALUES (md5('FX-T3')::uuid, 'no_gate', '{}', sha256('x'), '{buyer_a}')",
                new_eng("FX-T3"),
                i("legal-deploy-consent")
            ),
            "must name a published gate_waiver_no_gate",
        ),
        // withdrawing the waiver while the engagement stays in no_gate is refused at commit
        (
            format!(
                "UPDATE waiver_acceptances SET withdrawn_at = accepted_at + interval '1 hour' WHERE id = '{}'",
                i("a-waiver")
            ),
            "without a current waiver",
        ),
        // a standing deploy consent only under no_gate, only for an enabled env, only with an automated agent
        (
            format!(
                "INSERT INTO deploy_consents (engagement_id, env, gate_mode, legal_version_id, consent_text_sha256, accepted_by) \
                 VALUES ('{}', 'qa', 'no_gate', '{}', sha256('x'), '{buyer_a}')",
                i("a-eng"),
                i("legal-deploy-consent")
            ),
            "is not enabled for deploys",
        ),
        (
            format!(
                "{} INSERT INTO waiver_acceptances (engagement_id, gate_mode, legal_version_id, waiver_text_sha256, accepted_by) \
                 VALUES (md5('FX-T4')::uuid, 'no_gate', '{}', sha256('x'), '{buyer_a}'); \
                 UPDATE engagements SET gate_mode = 'no_gate', deploy_envs = '{{production}}' WHERE code = 'FX-T4'; \
                 INSERT INTO deploy_consents (engagement_id, env, gate_mode, legal_version_id, consent_text_sha256, accepted_by) \
                 VALUES (md5('FX-T4')::uuid, 'production', 'no_gate', '{}', sha256('x'), '{buyer_a}')",
                new_eng("FX-T4"),
                i("legal-waiver-no-gate"),
                i("legal-deploy-consent")
            ),
            "has no automated agent",
        ),
        // a decided approval never changes
        (
            format!(
                "UPDATE approvals SET state = 'approved', decided_at = now(), decided_by_user_id = '{buyer_a}' WHERE id = '{}'; \
                 UPDATE approvals SET state = 'rejected' WHERE id = '{}'",
                i("a-approval-buyer"),
                i("a-approval-buyer")
            ),
            "never changes",
        ),
        // a production deploy is approved by the client, never by an operator alone
        (
            format!(
                "UPDATE engagements SET deploy_envs = '{{production}}' WHERE id = '{}'; \
                 INSERT INTO approvals (instance_id, engagement_id, action, proposed_payload, approver_kind, state, decided_at, \
                   decided_by_person_id, operator_reviewed_by_person_id, expires_at) \
                 VALUES ('{}', '{}', 'deploy.production', '{{\"env\": \"production\"}}', 'operator', 'approved', now(), '{}', '{}', \
                   now() + interval '1 day')",
                i("a-team-eng"),
                i("a-inst-team"),
                i("a-team-eng"),
                i("a-op"),
                i("a-op")
            ),
            "approvals_client_decides_class_c",
        ),
        // only to an environment a client owner enabled
        (
            format!(
                "INSERT INTO approvals (instance_id, engagement_id, action, proposed_payload, approver_kind, expires_at) \
                 VALUES ('{}', '{}', 'deploy.production', '{{\"env\": \"qa\"}}', 'buyer', now() + interval '1 day')",
                i("a-inst-auto"),
                i("a-eng")
            ),
            "are not enabled on engagement",
        ),
        // pr.merge needs "agent may merge"
        (
            format!(
                "INSERT INTO approvals (instance_id, engagement_id, action, proposed_payload, approver_kind, expires_at) \
                 VALUES ('{}', '{}', 'pr.merge', '{{}}', 'buyer', now() + interval '1 day')",
                i("a-inst-auto"),
                i("a-eng")
            ),
            "has not enabled \"agent may merge\"",
        ),
        // no_gate never auto-passes a deploy (only the standing consent does) or a merge
        (
            format!(
                "INSERT INTO approvals (instance_id, engagement_id, action, proposed_payload, approver_kind, state, decided_at, \
                   auto_decision, expires_at) \
                 VALUES ('{}', '{}', 'deploy.production', '{{\"env\": \"production\"}}', 'buyer', 'approved', now(), 'no_gate', \
                   now() + interval '1 day')",
                i("a-inst-auto"),
                i("a-eng")
            ),
            "cannot pass on no_gate",
        ),
        // an operated agent's action never passes without its operator
        (
            format!(
                "UPDATE engagements SET deploy_envs = '{{production}}' WHERE id = '{}'; \
                 INSERT INTO approvals (instance_id, engagement_id, action, proposed_payload, approver_kind, state, decided_at, \
                   auto_decision, deploy_consent_id, expires_at) \
                 VALUES ('{}', '{}', 'deploy.production', '{{\"env\": \"production\"}}', 'buyer', 'approved', now(), \
                   'deploy_consent', '{}', now() + interval '1 day')",
                i("a-team-eng"),
                i("a-inst-team"),
                i("a-team-eng"),
                i("a-consent")
            ),
            "only an automated instance",
        ),
        (
            format!(
                "INSERT INTO approvals (instance_id, engagement_id, action, proposed_payload, approver_kind, expires_at) \
                 VALUES ('{}', '{}', 'message.post', '{{}}', 'buyer', now() + interval '1 day')",
                i("a-inst-team"),
                i("a-team-eng")
            ),
            "approved by its operator in every gate mode",
        ),
        // a trusted-kind pass needs provider_decides and a kind the provider trusted
        (
            format!(
                "INSERT INTO approvals (instance_id, engagement_id, action, proposed_payload, approver_kind, state, decided_at, \
                   auto_decision, expires_at) \
                 VALUES ('{}', '{}', 'email.send', '{{}}', 'buyer', 'approved', now(), 'trusted_action_kind', now() + interval '1 day')",
                i("a-inst-auto"),
                i("a-eng")
            ),
            "is not a provider-trusted kind",
        ),
        // F kinds are never approvable
        (
            format!(
                "INSERT INTO approvals (instance_id, engagement_id, action, proposed_payload, approver_kind, expires_at) \
                 VALUES ('{}', '{}', 'repo.delete', '{{}}', 'buyer', now() + interval '1 day')",
                i("a-inst-auto"),
                i("a-eng")
            ),
            "violates check constraint",
        ),
        // a buyer decision comes from an owner (or a member when the engagement allows it)
        (
            format!(
                "UPDATE approvals SET state = 'approved', decided_at = now(), decided_by_user_id = '{owner_a}' WHERE id = '{}'",
                i("a-approval-buyer")
            ),
            "decided by an owner",
        ),
        // retention 7–180 days
        (
            format!(
                "UPDATE engagements SET retention_days = 5 WHERE id = '{}'",
                i("a-eng")
            ),
            "check constraint",
        ),
        // an engagement never changes provider
        (
            format!(
                "UPDATE engagements SET provider_id = '{}' WHERE id = '{}'",
                w.t.provider_c,
                i("a-eng")
            ),
            "never changes its customer, provider",
        ),
        // a team runs at most `concurrency` engagements at once
        (
            format!(
                "INSERT INTO engagements (org_id, provider_id, kind, team_id, team_billing_mode, code, channel, state) \
                 VALUES ('{oa}', '{pa}', 'team', '{}', 'team_rate', 'FX-T5', 'ever_now', 'active')",
                i("a-team")
            ),
            "its concurrency is 1",
        ),
        // a human-only engagement has no instances
        (
            format!(
                "INSERT INTO engagements (id, org_id, provider_id, kind, code, channel, direct_source) \
                 VALUES (md5('FX-T6')::uuid, '{oa}', '{pa}', 'human', 'FX-T6', 'direct', 'upwork'); \
                 INSERT INTO agent_instances (engagement_id, agent_profile_id, release_id, ordinal, runtime) \
                 VALUES (md5('FX-T6')::uuid, '{}', '{}', 9, 'claude-code')",
                i("a-automated"),
                i("a-automated-rel")
            ),
            "is human-only",
        ),
        // no instance starts on a blocked release
        (
            format!(
                "UPDATE agent_releases SET status = 'blocked' WHERE id = '{}'; \
                 INSERT INTO agent_instances (engagement_id, agent_profile_id, release_id, ordinal, runtime) \
                 VALUES ('{}', '{}', '{}', 9, 'claude-code')",
                i("a-automated-rel"),
                i("a-eng"),
                i("a-automated"),
                i("a-automated-rel")
            ),
            "no instance starts on an unbuilt or blocked agent",
        ),
        // a team engagement's instance fills a seat of its team
        (
            format!(
                "INSERT INTO agent_instances (engagement_id, agent_profile_id, release_id, ordinal, runtime) \
                 VALUES ('{}', '{}', '{}', 9, 'claude-code')",
                i("a-team-eng"),
                i("a-automated"),
                i("a-automated-rel")
            ),
            "fills an agent seat",
        ),
        // an automated instance has no lead operator
        (
            format!(
                "INSERT INTO assignments (instance_id, operator_person_id, role, active_during) \
                 VALUES ('{}', '{}', 'lead_operator', tstzrange(now(), NULL))",
                i("a-inst-auto"),
                i("a-op")
            ),
            "is automated",
        ),
        // a route never joins another customer's connection
        (
            format!(
                "INSERT INTO routes (connection_id, instance_id, target) VALUES ('{}', '{}', 'C-X')",
                i("b-conn"),
                i("a-inst-team")
            ),
            "is not a connection of the instance's customer",
        ),
        // two-person rule
        (
            format!(
                "INSERT INTO pending_actions (action, target_kind, target_id, payload, requested_by, reason, confirmed_by, \
                   status, expires_at) VALUES ('payout.run', 'payout_statement', 'x', '{{}}', '{owner_a}', 'monthly', \
                   '{owner_a}', 'confirmed', now() + interval '1 day')"
            ),
            "check constraint",
        ),
    ];
    for (sql, expect) in &cases {
        expect_refused(&w, sql, expect).await?;
    }

    // positive controls: the standing consent lets an automated agent's production deploy pass on no_gate …
    expect_accepted(
        &w,
        &format!(
            "INSERT INTO approvals (instance_id, engagement_id, action, proposed_payload, approver_kind, state, decided_at, \
               auto_decision, deploy_consent_id, expires_at) \
             VALUES ('{}', '{}', 'deploy.production', '{{\"env\": \"production\"}}', 'buyer', 'approved', now(), \
               'deploy_consent', '{}', now() + interval '1 day')",
            i("a-inst-auto"),
            i("a-eng"),
            i("a-consent")
        ),
    )
    .await?;
    // … the runtime config shows the waiver and the standing production consent …
    let mut conn = PgConnection::connect(&w.db.worker_url).await?;
    let (waiver, prod): (Option<uuid::Uuid>, bool) = sqlx::query_as(
        "SELECT waiver_ref, production_deploy_approved FROM engagement_gate_config WHERE engagement_id = $1",
    )
    .bind(i("a-eng"))
    .fetch_one(&mut conn)
    .await?;
    assert_eq!(
        waiver,
        Some(i("a-waiver")),
        "waiver_ref names the current waiver"
    );
    assert!(
        prod,
        "production_deploy_approved under no_gate with a standing consent"
    );
    // … and leaving no_gate withdraws the consent and drops the flag
    sqlx::query("UPDATE engagements SET gate_mode = 'buyer_approves' WHERE id = $1")
        .bind(i("a-eng"))
        .execute(&mut conn)
        .await?;
    let (waiver, prod): (Option<uuid::Uuid>, bool) = sqlx::query_as(
        "SELECT waiver_ref, production_deploy_approved FROM engagement_gate_config WHERE engagement_id = $1",
    )
    .bind(i("a-eng"))
    .fetch_one(&mut conn)
    .await?;
    let withdrawn: bool =
        sqlx::query_scalar("SELECT withdrawn_at IS NOT NULL FROM deploy_consents WHERE id = $1")
            .bind(i("a-consent"))
            .fetch_one(&mut conn)
            .await?;
    assert!(
        waiver.is_none() && !prod && withdrawn,
        "leaving no_gate must withdraw the standing consent (got waiver_ref {waiver:?}, flag {prod}, withdrawn {withdrawn})"
    );
    conn.close().await?;
    w.db.drop_database().await?;
    Ok(())
}
