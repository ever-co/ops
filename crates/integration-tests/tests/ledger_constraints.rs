// SPDX-License-Identifier: Apache-2.0
//! Ledger, metering and money-path invariants enforced by the database (data-model §3.3, §4.8, §4.9; billing spec
//! §4.10, §5, §6.1–§6.7, §10.2, §11). The ledger part posts through `ledger_post()` and then tries every way to
//! break it: unbalanced, single-legged, mixed units, unnamed rail / provider, another provider's account (R11), an
//! edit, a posting added to an old entry, a forged predecessor hash, no open period, a replay with other postings.
//! Each refusal runs as `ever_ops_worker` and must fail with its own message; positive controls prove the valid shapes
//! are accepted and that `ledger_verify_chain()` finds an intact chain.

use ever_ops_integration_tests::{expect_accepted, expect_refused, fixture_id, world};
use sqlx::{Connection, PgConnection};

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn ledger_and_money_path_invariants_are_database_constraints() -> anyhow::Result<()> {
    let w = world().await?;
    let mut conn = PgConnection::connect(&w.db.worker_url).await?;
    let mut id = std::collections::HashMap::new();
    for name in [
        "a-pool",
        "a-team-eng",
        "a-eng",
        "a-team",
        "a-inst-team",
        "b-eng",
        "b-pool",
        "a-report-usage",
        "a-trial-pool",
        "a-automated",
        "a-statement",
    ] {
        id.insert(name, fixture_id(&mut conn, name).await?);
    }
    let i = |k: &str| id[k];
    let (pa, pb, oa) = (w.t.provider_a, w.t.provider_b, w.t.org_a);

    // ---- the ledger: valid entries first (positive controls) ----------------------------------------
    let payout = "SELECT ledger_post('ever.payout', 'ever_po:fx-1', 'ever-co', \
           '[{\"key\": \"rail:funds\", \"kind\": \"asset\", \"currency\": \"USD\", \"amount\": 52200}, \
             {\"key\": \"asset:recv:ever\", \"kind\": \"asset\", \"currency\": \"USD\", \"amount\": -52200}]'::jsonb, \
           p_rail => 'ever_now')"
        .to_owned();
    let first: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(payout.clone()))
        .fetch_one(&mut conn)
        .await?;
    let replay: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(payout))
        .fetch_one(&mut conn)
        .await?;
    assert_eq!(
        first, replay,
        "a replay with the same postings returns the original entry (billing §6.4)"
    );
    let split = format!(
        "SELECT ledger_post('usage.split', 'day:fx:2026-11-02:v1:split', 'ever-co', \
           '[{{\"key\": \"rev:provider_services:{pa}:agent:senior\", \"kind\": \"revenue\", \"currency\": \"USD\", \"amount\": 14500}}, \
             {{\"key\": \"exp:channel_fee:ever\", \"kind\": \"expense\", \"currency\": \"USD\", \"amount\": -1450}}, \
             {{\"key\": \"provider:payable:{pa}\", \"kind\": \"liability\", \"currency\": \"USD\", \"amount\": -13050}}]'::jsonb, \
           p_provider_id => '{pa}', p_pool_ref => '{}', p_door => 'ever_now_slot')",
        i("a-pool")
    );
    sqlx::query(sqlx::AssertSqlSafe(split))
        .execute(&mut conn)
        .await?;
    let minutes = format!(
        "SELECT ledger_post('usage.consume', 'day:fx:2026-11-02:v1', 'ever-co', \
           '[{{\"key\": \"min:pool:{0}\", \"kind\": \"memo\", \"currency\": \"MIN\", \"amount\": 30}}, \
             {{\"key\": \"min:delivered:senior\", \"kind\": \"memo\", \"currency\": \"MIN\", \"amount\": -30}}]'::jsonb, \
           p_provider_id => '{pa}', p_pool_ref => '{0}')",
        i("a-pool")
    );
    sqlx::query(sqlx::AssertSqlSafe(minutes))
        .execute(&mut conn)
        .await?;
    let broken: Option<i64> = sqlx::query_scalar("SELECT broken_entry FROM ledger_verify_chain()")
        .fetch_optional(&mut conn)
        .await?;
    assert_eq!(broken, None, "the chain of valid entries verifies (R7)");
    let pool_account_provider: Option<uuid::Uuid> = sqlx::query_scalar(
        "SELECT provider_id FROM ledger_account WHERE key = 'min:pool:' || $1::text",
    )
    .bind(i("a-pool"))
    .fetch_one(&mut conn)
    .await?;
    assert_eq!(
        pool_account_provider,
        Some(pa),
        "a pool account takes its pool's provider"
    );
    conn.close().await?;

    let post = |kind: &str, reference: &str, postings: &str, extra: &str| {
        format!(
            "SELECT ledger_post('{kind}', '{reference}', 'ever-co', '{postings}'::jsonb{extra})"
        )
    };
    let usd = |key: &str, kind: &str, amount: i64| {
        format!(
            "{{\"key\": \"{key}\", \"kind\": \"{kind}\", \"currency\": \"USD\", \"amount\": {amount}}}"
        )
    };
    let cases: Vec<(String, &str)> = vec![
        // billing §6.4: a replay with different postings is an error
        (
            post("ever.payout", "ever_po:fx-1",
                 &format!("[{}, {}]", usd("rail:funds", "asset", 100), usd("asset:recv:ever", "asset", -100)),
                 ", p_rail => 'ever_now'"),
            "with different postings refused",
        ),
        // double entry: balanced, at least two legs, one unit
        (
            post("credit.grant", "fx-unbalanced",
                 &format!("[{}, {}]", usd("asset:recv:ever", "asset", 100), usd("exp:writeoff", "expense", -90)), ""),
            "does not balance",
        ),
        (
            post("credit.grant", "fx-one-leg", &format!("[{}]", usd("asset:recv:ever", "asset", 0)), ""),
            "check constraint",
        ),
        (
            format!(
                "SELECT ledger_post('credit.grant', 'fx-mixed', 'ever-co', '[{}, \
                 {{\"key\": \"min:issued:credit\", \"kind\": \"memo\", \"currency\": \"MIN\", \"amount\": -100}}]'::jsonb)",
                usd("asset:recv:ever", "asset", 100)
            ),
            "mixes units",
        ),
        // named rail / provider; R11 provider isolation in money
        (
            post("ever.payout", "fx-no-rail",
                 &format!("[{}, {}]", usd("rail:funds", "asset", 100), usd("asset:recv:ever", "asset", -100)), ""),
            "without naming its rail",
        ),
        (
            post("holdback.release", "fx-no-provider",
                 &format!("[{}, {}]", usd(&format!("provider:holdback:{pa}"), "liability", 100),
                          usd(&format!("provider:payable:{pa}"), "liability", -100)), ""),
            "without naming its provider",
        ),
        (
            post("holdback.release", "fx-other-provider",
                 &format!("[{}, {}]", usd(&format!("provider:holdback:{pa}"), "liability", 100),
                          usd(&format!("provider:payable:{pa}"), "liability", -100)),
                 &format!(", p_provider_id => '{pb}'")),
            "an account of another provider (R11)",
        ),
        (
            post("credit.grant", "fx-bad-key",
                 &format!("[{}, {}]", usd("provider:payable:not-a-uuid", "liability", 100), usd("exp:writeoff", "expense", -100)), ""),
            "must carry its provider id",
        ),
        (
            "SELECT ledger_post('trial.grant', 'fx-ghost-pool', 'ever-co', \
             '[{\"key\": \"min:pool:00000000-0000-4000-8000-000000000000\", \"kind\": \"memo\", \"currency\": \"MIN\", \"amount\": -6}, \
               {\"key\": \"min:issued:trial\", \"kind\": \"memo\", \"currency\": \"MIN\", \"amount\": 6}]'::jsonb)".to_owned(),
            "names no entitlement pool",
        ),
        // billing §6.6: an open accounting period
        (
            post("credit.grant", "fx-old",
                 &format!("[{}, {}]", usd("asset:recv:ever", "asset", 100), usd("exp:writeoff", "expense", -100)),
                 ", p_occurred_at => '2001-01-15'"),
            "no open accounting period",
        ),
        // append-only, and the chain: an edit, a posting added to an old entry, a forged predecessor
        ("UPDATE ledger_entry SET reference = 'x'".to_owned(), "append-only"),
        ("UPDATE ledger_account SET kind = 'asset' WHERE key = 'exp:channel_fee:ever'".to_owned(), "append-only"),
        (
            "INSERT INTO ledger_posting (entry_id, account_id, amount_minor, currency) \
             SELECT e.id, a.id, v, 'USD' FROM (SELECT min(id) AS id FROM ledger_entry) e, \
               ledger_account a, (VALUES (5), (-5)) AS x(v) WHERE a.key = 'asset:recv:ever'".to_owned(),
            "hash does not match",
        ),
        (
            "INSERT INTO ledger_entry (ulid, kind, prev_hash, hash, platform_entity) \
             VALUES ('01JBZZZZZZZZZZZZZZZZZZZZZZ', 'credit.grant', repeat('0', 64), repeat('a', 64), 'ever-co')"
                .to_owned(),
            "does not follow the newest entry",
        ),
        // ---- pools: no money outside the channels, channel fit, conserved minutes, trial size ----
        (
            format!(
                "INSERT INTO entitlement_pools (org_id, provider_id, kind, engagement_id, subject, valid_from, gross_minor) \
                 VALUES ('{oa}', '{pa}', 'staff_credit', '{}', '{{}}', now(), 100)",
                i("a-eng")
            ),
            "entitlement_pools_no_money_outside_channels",
        ),
        (
            format!(
                "INSERT INTO entitlement_pools (org_id, provider_id, kind, engagement_id, subject, minutes_total, minutes_remaining, \
                   valid_from, ever_now_slot_id, gross_minor, channel_fee_minor, net_minor) \
                 VALUES ('{oa}', '{pa}', 'ever_now_slot', '{}', '{{}}', 60, 60, now(), 'slot-fx-x', 1000, 100, 900)",
                i("a-eng")
            ),
            "serves only an ever_now engagement",
        ),
        (
            format!("UPDATE entitlement_pools SET minutes_remaining = 1200, minutes_refunded = 60 WHERE id = '{}'", i("a-pool")),
            "entitlement_pools_minutes_conserved",
        ),
        (
            format!(
                "INSERT INTO entitlement_pools (org_id, provider_id, kind, engagement_id, subject, minutes_total, minutes_remaining, valid_from) \
                 VALUES ('{oa}', '{pa}', 'trial', '{}', '{{}}', 300, 300, now())",
                i("a-eng")
            ),
            "entitlement_pools_trial_shape",
        ),
        (
            format!("UPDATE entitlement_pools SET gross_minor = 1 WHERE id = '{}'", i("a-pool")),
            "never change (they mirror Ever Now)",
        ),
        // ---- usage reports: Ever Now engagements only, frozen, adjustment versions chain -------------------
        (
            format!(
                "INSERT INTO usage_reports (org_id, provider_id, engagement_id, billing_day, status, unit, minutes, idempotency_key) \
                 VALUES ('{oa}', '{pa}', '{}', '2026-11-02', 'final', 'instance_minutes', 6, 'ops-usage:fx-direct')",
                i("a-eng")
            ),
            "only Ever Now engagements are reported",
        ),
        (
            format!("UPDATE usage_reports SET minutes = 36 WHERE id = '{}'", i("a-report-usage")),
            "frozen once written",
        ),
        (
            format!(
                "INSERT INTO usage_reports (org_id, provider_id, engagement_id, billing_day, status, version, previous_minutes, \
                   unit, minutes, idempotency_key) \
                 VALUES ('{oa}', '{pa}', '{}', '2026-11-02', 'final', 2, 12, 'team_minutes', 36, 'ops-usage:fx-v2')",
                i("a-team-eng")
            ),
            "must follow version 1",
        ),
        // ---- payouts: a self-hosted (statements_only) statement never pays ---------------------------------
        (
            format!(
                "INSERT INTO payout_statements (provider_id, period, opening_payable_minor, payout_minor, closing_payable_minor, \
                   sections, status) VALUES ('{pa}', '2026-11', 0, 500, 0, '{{}}', 'informational')"
            ),
            "payout_statements_informational_pays_nothing",
        ),
        (
            format!(
                "INSERT INTO provider_usage_invoices (provider_id, number, platform_entity, period_from, period_to, lines, \
                   subtotal_minor, tax_minor, total_minor, issue_date, due_date) \
                 VALUES ('{pa}', 'CMU-0001', 'ever-co', '2026-11-01', '2026-11-30', '[]', 100, 20, 100, '2026-12-01', '2026-12-16')"
            ),
            "check constraint",
        ),
        (
            "UPDATE platform_usage_charges SET cost_minor = cost_minor + 1".to_owned(),
            "booked once, at cost",
        ),
        (
            "INSERT INTO ever_now_payout_import (ever_now_payout_id, workspace_ref, amount_minor, paid_at, raw, matched_minor) \
             VALUES ('po-fx', 'ws-a', 1000, now(), '{}', 400)".to_owned(),
            "matched_minor",
        ),
        // ---- metering: 6-minute increments, closed rows immutable, team-hour mode, billing days forward ---
        (
            format!(
                "INSERT INTO billable_minutes (instance_id, org_id, provider_id, billed_via, team_member_id, hour_bucket, \
                   billing_day, working_seconds, cumulative_seconds, billable_minutes) \
                 SELECT '{}', '{oa}', '{pa}', 'team', team_member_ref, '2026-11-02 10:00Z', '2026-11-02', 420, 2220, 7 \
                 FROM agent_instances WHERE id = '{}'",
                i("a-inst-team"),
                i("a-inst-team")
            ),
            "check constraint",
        ),
        (
            "UPDATE billable_minutes SET status = 'closed'; UPDATE billable_minutes SET billable_minutes = 36".to_owned(),
            "is immutable",
        ),
        (
            format!(
                "INSERT INTO team_hour_buckets (engagement_id, team_id, org_id, provider_id, hour_bucket, billing_day, \
                   cumulative_union_seconds, billable_minutes) \
                 VALUES ('{}', '{}', '{oa}', '{pa}', '2026-11-02 10:00Z', '2026-11-02', 0, 0)",
                i("a-eng"),
                i("a-team")
            ),
            "belong to a team_rate engagement",
        ),
        (
            "UPDATE billing_days SET status = 'closed', closed_at = now(); UPDATE billing_days SET status = 'open', closed_at = NULL"
                .to_owned(),
            "cannot go back",
        ),
        (
            "UPDATE accounting_periods SET status = 'closed', closed_at = now(); UPDATE accounting_periods SET status = 'open', closed_at = NULL"
                .to_owned(),
            "is closed",
        ),
        (
            "INSERT INTO accounting_periods (period, status, starts_at, ends_at) VALUES ('2031-01', 'open', '2031-01-02', '2031-02-01')"
                .to_owned(),
            "accounting_periods_whole_month",
        ),
        ("UPDATE audit_events SET action = 'x'".to_owned(), "append-only"),
        (
            "UPDATE pool_consumptions SET minutes = 36 WHERE status = 'posted'".to_owned(),
            "posted consumption is immutable",
        ),
        // trials: a grant follows an approved application
        (
            format!(
                "INSERT INTO trial_applications (id, org_id, provider_id, agent_profile_id, path, description, company_key, \
                   email_domain) VALUES (md5('fx-app')::uuid, '{oa}', '{pa}', '{}', 'direct', \
                   'An application that nobody has approved yet, for the guard.', 'x.example.test', 'x.example.test'); \
                 INSERT INTO trial_grants (org_id, provider_id, pool_id, source, application_id, company_key, email_domain, \
                   scoped_task, agent_profile_id) \
                 VALUES ('{oa}', '{pa}', '{}', 'provider_direct', md5('fx-app')::uuid, 'x.example.test', 'x.example.test', \
                   'x', '{}')",
                i("a-automated"),
                i("a-trial-pool"),
                i("a-automated")
            ),
            "follows an APPROVED application",
        ),
    ];
    for (sql, expect) in &cases {
        expect_refused(&w, sql, expect).await?;
    }

    // a meter event is anchored once and never edited
    expect_accepted(
        &w,
        &format!(
            "INSERT INTO meter_events (event_id, instance_id, boot_id, seq, kind, state, occurred_at, mono_ms, release, runtime) \
             VALUES ('01JC0000000000000000000000', '{}', md5('boot')::uuid, 1, 'state_change', 'working', now(), 0, \
             '1.0.0', 'claude-code'); \
             UPDATE meter_events SET effective_at = now() WHERE event_id = '01JC0000000000000000000000'",
            i("a-inst-team")
        ),
    )
    .await?;
    expect_refused(
        &w,
        "UPDATE meter_events SET state = 'waiting' WHERE event_id = '01JC0000000000000000000000'",
        "a meter event is immutable",
    )
    .await?;
    expect_refused(
        &w,
        "UPDATE meter_events SET effective_at = effective_at + interval '1 second' WHERE event_id = '01JC0000000000000000000000'",
        "a meter event is immutable",
    )
    .await?;
    let _ = (i("b-eng"), i("b-pool"), i("a-statement"));
    w.db.drop_database().await?;
    Ok(())
}
