-- SPDX-License-Identifier: Apache-2.0
-- The tenancy world for the isolation probe (data-model §7 "the RLS suite seeds two providers and two
-- customer orgs"; security-spec ST-02 / ST-47). Runs as ever_ops_worker after `world()` created the tenants:
--   provider A (active)       — the probe's own provider; its catalogue is published
--   provider B (onboarding)   — the foreign provider; EVERY row of B is private (drafts), so nothing of B
--                               may ever be visible to A or to the public
--   provider C (active)       — an unrelated provider with a published catalogue (public rows must stay
--                               visible: the probe also catches over-restriction)
--   org A / org B             — customers
-- Every tenant table gets at least one row of A and one of B (green by absence is red: the probe fails a
-- table without fixture rows). Ids are deterministic: md5 of a fixture name.
-- A migration that adds tenant tables adds their rows here as well.

CREATE FUNCTION pg_temp.k(name text) RETURNS uuid LANGUAGE sql STABLE AS
  $$ SELECT current_setting('ops_test.' || name)::uuid $$;
CREATE FUNCTION pg_temp.id(name text) RETURNS uuid LANGUAGE sql STABLE AS
  $$ SELECT md5('ever-ops-tenancy-fixture:' || name)::uuid $$;

-- ---------------------------------------------------------------------------------------------------
-- Catalogue (migration `catalog`)

-- people: a lead and an operator per provider; A and C published + approved, B drafts
INSERT INTO people (id, provider_id, slug, first_name, last_name, display_name, kind, human_role, is_operator,
                    publication, moderation, tr)
SELECT pg_temp.id(p || '-' || r), pg_temp.k('provider_' || p), 'fx-' || p || '-' || r, initcap(r), upper(p),
       initcap(r) || ' ' || upper(p) || '.', 'employee',
       CASE r WHEN 'lead' THEN 'lead_engineer' ELSE 'senior_engineer' END::human_role, r = 'op',
       CASE p WHEN 'b' THEN 'draft' ELSE 'published' END::publication_state,
       CASE p WHEN 'b' THEN 'pending' ELSE 'approved' END::moderation_state,
       jsonb_build_object('en', jsonb_build_object('title', initcap(r)))
FROM unnest(ARRAY['a','b','c']) AS p, unnest(ARRAY['lead','op']) AS r;

-- the operator people are operators of their provider (people.is_operator ⇒ a live operator membership)
INSERT INTO provider_members (provider_id, user_id, role, person_id)
SELECT pg_temp.k('provider_' || p), pg_temp.k('owner_' || p), 'operator', pg_temp.id(p || '-op')
FROM unnest(ARRAY['a','b','c']) AS p;

-- agents: one operated agent per provider; A also has an automated one
INSERT INTO agent_profiles (id, provider_id, slug, name, tier, repo_full_name, avatar_path, managed,
                            default_operator_person_id, unmanaged_accepted_by, unmanaged_accepted_at,
                            runtimes_supported, runtime_default, tech_list, publication, moderation, tr)
SELECT pg_temp.id(p || '-' || a), pg_temp.k('provider_' || p), 'fx-' || p || '-' || a, 'Agent ' || upper(p) || a,
       'senior', 'fx-org-' || p || '/agent-' || a, '/avatars/' || p || a || '.png', a = 'operated',
       CASE WHEN a = 'operated' THEN pg_temp.id(p || '-op') END,
       CASE WHEN a = 'automated' THEN pg_temp.k('owner_' || p) END,
       CASE WHEN a = 'automated' THEN timestamptz '2026-11-01 00:00Z' END,
       ARRAY['claude-code','codex'], 'claude-code', 'TypeScript, Rust',
       CASE p WHEN 'b' THEN 'draft' ELSE 'published' END::publication_state,
       CASE p WHEN 'b' THEN 'pending' ELSE 'approved' END::moderation_state,
       jsonb_build_object('en', jsonb_build_object('title', 'Virtual Senior Engineer'))
FROM (VALUES ('a','operated'), ('a','automated'), ('b','operated'), ('b','automated'), ('c','operated')) AS v(p, a);

INSERT INTO agent_releases (id, agent_profile_id, version, git_tag, git_sha, manifest, eval_report, changelog_md, base_image,
                            released_at)
SELECT pg_temp.id(v.p || '-' || v.a || '-rel'), pg_temp.id(v.p || '-' || v.a), '1.0.0', 'v1.0.0', repeat('a', 40),
       '{}'::jsonb, '{"passed": true}'::jsonb, 'First release.', 'ever-agent-base-2026.11', timestamptz '2026-11-01 00:00Z'
FROM (VALUES ('a','operated'), ('a','automated'), ('b','operated'), ('b','automated'), ('c','operated')) AS v(p, a);
UPDATE agent_profiles SET current_release_id = pg_temp.id(substr(slug, 4) || '-rel') WHERE slug LIKE 'fx-%';

INSERT INTO operator_certifications (provider_id, person_id, agent_profile_id, certified_at, certified_by, evidence)
SELECT pg_temp.k('provider_' || p), pg_temp.id(p || '-op'), pg_temp.id(p || '-operated'),
       timestamptz '2026-11-01 00:00Z', pg_temp.k('owner_' || p), '{"fixture": true}'::jsonb
FROM unnest(ARRAY['a','b','c']) AS p;

-- teams: a mixed team per provider (human lead, operated agent with its operator; A adds an automated agent)
INSERT INTO teams (id, provider_id, slug, name, lead_operator_person_id, publication, moderation, tr)
SELECT pg_temp.id(p || '-team'), pg_temp.k('provider_' || p), 'fx-' || p || '-team', 'Team ' || upper(p),
       pg_temp.id(p || '-lead'),
       CASE p WHEN 'b' THEN 'draft' ELSE 'published' END::publication_state,
       CASE p WHEN 'b' THEN 'pending' ELSE 'approved' END::moderation_state,
       jsonb_build_object('en', jsonb_build_object('tagline', 'A team'))
FROM unnest(ARRAY['a','b','c']) AS p;

INSERT INTO team_members (id, team_id, member_kind, person_id, role, instances, active_during)
SELECT pg_temp.id(p || '-tm-lead'), pg_temp.id(p || '-team'), 'human', pg_temp.id(p || '-lead'), 'lead', 0,
       tstzrange('2026-11-01 00:00Z', NULL)
FROM unnest(ARRAY['a','b','c']) AS p;
INSERT INTO team_members (id, team_id, member_kind, agent_profile_id, role, operator_person_id, active_during)
SELECT pg_temp.id(p || '-tm-agent'), pg_temp.id(p || '-team'), 'agent', pg_temp.id(p || '-operated'), 'engineer',
       pg_temp.id(p || '-op'), tstzrange('2026-11-01 00:00Z', NULL)
FROM unnest(ARRAY['a','b','c']) AS p;
INSERT INTO team_members (id, team_id, member_kind, agent_profile_id, role, unmanaged_accepted_by, unmanaged_accepted_at,
                          active_during)
VALUES (pg_temp.id('a-tm-auto'), pg_temp.id('a-team'), 'agent', pg_temp.id('a-automated'), 'qa', pg_temp.k('owner_a'),
        timestamptz '2026-11-01 00:00Z', tstzrange('2026-11-01 00:00Z', NULL));

INSERT INTO technologies (id, slug, tr) VALUES (pg_temp.id('tech-rust'), 'fx-rust', '{"en": {"title": "Rust"}}');
INSERT INTO profile_technologies (subject_kind, subject_id, technology_id, position_order)
SELECT 'agent', pg_temp.id(p || '-operated'), pg_temp.id('tech-rust'), 0 FROM unnest(ARRAY['a','b','c']) AS p;

INSERT INTO availability (id, subject_kind, subject_id, available_from, hours_per_week, max_concurrent_instances)
SELECT pg_temp.id(p || '-avail'), 'agent', pg_temp.id(p || '-operated'), timestamptz '2026-11-01 00:00Z', 40, 2
FROM unnest(ARRAY['a','b','c']) AS p;

INSERT INTO operator_slots (id, provider_id, person_id, slot)
SELECT pg_temp.id(p || '-slot'), pg_temp.k('provider_' || p), pg_temp.id(p || '-op'),
       tstzrange('2026-11-02 09:00Z', '2026-11-02 13:00Z')
FROM unnest(ARRAY['a','b','c']) AS p;

INSERT INTO ever_now_profile_links (id, subject_kind, subject_id, workspace_ref, ever_now_account_ref, handle, kind,
                                    badges, sync_state)
SELECT pg_temp.id(p || '-link'), 'agent', pg_temp.id(p || '-operated'), 'ws-' || p,
       CASE WHEN p = 'b' THEN NULL ELSE 'acct-' || p END, 'fx-' || p || '-operated', 'agent',
       ARRAY['agent','operated'], CASE WHEN p = 'b' THEN 'requested' ELSE 'active' END
FROM unnest(ARRAY['a','b','c']) AS p;

INSERT INTO ever_now_price_mirror (id, profile_link_id, subject_kind, subject_ref, hourly_minor, source_version, read_at)
SELECT pg_temp.id(p || '-mirror'), pg_temp.id(p || '-link'), 'agent_profile', pg_temp.id(p || '-operated'), 2900,
       'rev-1', timestamptz '2026-11-01 00:00Z'
FROM unnest(ARRAY['a','b','c']) AS p;

INSERT INTO catalog_sync (id, subject_kind, subject_id, target, ever_now_profile_link_id, status)
SELECT pg_temp.id(p || '-sync'), 'agent', pg_temp.id(p || '-operated'), 'ever_now', pg_temp.id(p || '-link'), 'pending'
FROM unnest(ARRAY['a','b','c']) AS p;

-- ---------------------------------------------------------------------------------------------------
-- Engagements, gate, slots (migration `commercial`), fleet and connectivity (`fleet_connectivity`), work
-- and diary (`work_diary`), media / revisions / legal (`catalogue_media`), operations (`operations_settings`)

INSERT INTO legal_versions (id, kind, version, effective_at, package_ref, publication)
VALUES (pg_temp.id('legal-waiver-no-gate'), 'gate_waiver_no_gate', '2026.11', '2026-11-01', 'legal/2026.11/waiver-no-gate', 'published'),
       (pg_temp.id('legal-deploy-consent'), 'deploy_consent', '2026.11', '2026-11-01', 'legal/2026.11/deploy-consent', 'published'),
       (pg_temp.id('legal-customer-terms'), 'customer_terms', '2026.11', '2026-11-01', 'legal/2026.11/customer-terms', 'published');

INSERT INTO leads (id, provider_id, source, name, email, company_key, wants, consent)
SELECT pg_temp.id(p || '-lead-row'), pg_temp.k('provider_' || p), 'agency_site', 'Lead ' || upper(p),
       'lead-' || p || '@example.test', p || '.example.test', 'agents', '{"terms_version": "2026.11"}'
FROM unnest(ARRAY['a','b']) AS p;

-- A: an automated-agent engagement under no_gate (waiver + standing production deploy consent) and a team
-- engagement; B: an engagement with an operated and an automated agent, also under no_gate
INSERT INTO engagements (id, org_id, provider_id, kind, code, channel, direct_source, state, started_at)
VALUES (pg_temp.id('a-eng'), pg_temp.k('org_a'), pg_temp.k('provider_a'), 'agent', 'FX-A-01', 'direct', 'provider_site',
        'active', '2026-11-02 08:00Z'),
       (pg_temp.id('b-eng'), pg_temp.k('org_b'), pg_temp.k('provider_b'), 'agent', 'FX-B-01', 'direct', 'offline',
        'active', '2026-11-02 08:00Z');
INSERT INTO engagements (id, org_id, provider_id, kind, team_id, team_billing_mode, code, channel, state, started_at,
                         ever_now_profile_link_id)
VALUES (pg_temp.id('a-team-eng'), pg_temp.k('org_a'), pg_temp.k('provider_a'), 'team', pg_temp.id('a-team'), 'team_rate',
        'FX-A-02', 'ever_now', 'active', '2026-11-02 08:00Z', NULL);

INSERT INTO waiver_acceptances (id, engagement_id, gate_mode, legal_version_id, waiver_text_sha256, accepted_by, accepted_at)
SELECT pg_temp.id(p || '-waiver'), pg_temp.id(p || '-eng'), 'no_gate', pg_temp.id('legal-waiver-no-gate'),
       sha256(convert_to('waiver ' || p, 'UTF8')), pg_temp.k('buyer_' || p), '2026-11-02 08:00Z'
FROM unnest(ARRAY['a','b']) AS p;
UPDATE engagements SET gate_mode = 'no_gate', deploy_envs = '{production,staging}'
 WHERE id IN (pg_temp.id('a-eng'), pg_temp.id('b-eng'));

INSERT INTO agent_instances (id, engagement_id, agent_profile_id, release_id, ordinal, runtime, state)
VALUES (pg_temp.id('a-inst-auto'), pg_temp.id('a-eng'), pg_temp.id('a-automated'), pg_temp.id('a-automated-rel'), 1,
        'claude-code', 'working'),
       (pg_temp.id('b-inst-auto'), pg_temp.id('b-eng'), pg_temp.id('b-automated'), pg_temp.id('b-automated-rel'), 1,
        'claude-code', 'working'),
       (pg_temp.id('b-inst-op'), pg_temp.id('b-eng'), pg_temp.id('b-operated'), pg_temp.id('b-operated-rel'), 1,
        'codex', 'waiting');
INSERT INTO agent_instances (id, engagement_id, agent_profile_id, team_member_ref, release_id, ordinal, runtime, state)
VALUES (pg_temp.id('a-inst-team'), pg_temp.id('a-team-eng'), pg_temp.id('a-operated'), pg_temp.id('a-tm-agent'),
        pg_temp.id('a-operated-rel'), 1, 'claude-code', 'ready');

INSERT INTO deploy_consents (id, engagement_id, env, gate_mode, legal_version_id, consent_text_sha256, accepted_by, accepted_at)
SELECT pg_temp.id(p || '-consent'), pg_temp.id(p || '-eng'), 'production', 'no_gate', pg_temp.id('legal-deploy-consent'),
       sha256(convert_to('consent ' || p, 'UTF8')), pg_temp.k('buyer_' || p), '2026-11-02 08:05Z'
FROM unnest(ARRAY['a','b']) AS p;

INSERT INTO slot_bookings (id, provider_id, org_id, engagement_id, kind, agent_profile_id, operator_slot_ids,
                           operator_person_id, starts_at, state)
VALUES (pg_temp.id('a-booking'), pg_temp.k('provider_a'), pg_temp.k('org_a'), pg_temp.id('a-eng'), 'instant',
        pg_temp.id('a-automated'), '{}', NULL, '2026-11-02 08:00Z', 'started'),
       (pg_temp.id('b-booking'), pg_temp.k('provider_b'), pg_temp.k('org_b'), pg_temp.id('b-eng'), 'hire',
        pg_temp.id('b-operated'), ARRAY[pg_temp.id('b-slot')], pg_temp.id('b-op'), '2026-11-02 09:00Z', 'confirmed');

INSERT INTO engagement_members (engagement_id, person_id, team_member_id, human_role, billing, started_at)
VALUES (pg_temp.id('a-team-eng'), pg_temp.id('a-lead'), pg_temp.id('a-tm-lead'), 'lead_engineer', 'team_hour',
        '2026-11-02 08:00Z'),
       (pg_temp.id('b-eng'), pg_temp.id('b-lead'), NULL, 'lead_engineer', 'pool', '2026-11-02 08:00Z');

INSERT INTO handoff_tokens (token_sha256, kind, provider_id, intent, agent_profile_id, engagement_id, expires_at, created_at)
SELECT sha256(convert_to('handoff ' || p, 'UTF8')), 'agency_handoff', pg_temp.k('provider_' || p), 'hire',
       pg_temp.id(p || '-automated'), pg_temp.id(p || '-eng'), '2026-11-16 00:00Z', '2026-11-02 00:00Z'
FROM unnest(ARRAY['a','b']) AS p;

INSERT INTO instance_state_transitions (instance_id, from_state, to_state, actor, at)
SELECT pg_temp.id(i), 'ready', 'working', 'worker', '2026-11-02 08:30Z'
FROM unnest(ARRAY['a-inst-auto','a-inst-team','b-inst-auto','b-inst-op']) AS i;

INSERT INTO assignments (id, instance_id, operator_person_id, role, active_during)
VALUES (pg_temp.id('a-assign'), pg_temp.id('a-inst-team'), pg_temp.id('a-op'), 'lead_operator',
        tstzrange('2026-11-02 08:00Z', NULL)),
       (pg_temp.id('b-assign'), pg_temp.id('b-inst-op'), pg_temp.id('b-op'), 'lead_operator',
        tstzrange('2026-11-02 08:00Z', NULL));

INSERT INTO connections (id, org_id, kind, external_account_id, display_name)
SELECT pg_temp.id(p || '-conn'), pg_temp.k('org_' || p), 'slack', 'T-' || upper(p), 'Slack ' || upper(p)
FROM unnest(ARRAY['a','b']) AS p;
INSERT INTO routes (id, connection_id, instance_id, target)
VALUES (pg_temp.id('a-route'), pg_temp.id('a-conn'), pg_temp.id('a-inst-team'), 'C-ENG'),
       (pg_temp.id('b-route'), pg_temp.id('b-conn'), pg_temp.id('b-inst-op'), 'C-OPS');

INSERT INTO tasks (id, instance_id, source, title, created_by)
VALUES (pg_temp.id('a-task'), pg_temp.id('a-inst-team'), 'chat', 'Fix the login page', 'connector'),
       (pg_temp.id('b-task'), pg_temp.id('b-inst-op'), 'tracker', 'Ship the report', 'connector');
INSERT INTO task_events (task_id, instance_id, kind, actor, payload, occurred_at)
VALUES (pg_temp.id('a-task'), pg_temp.id('a-inst-team'), 'task.created', 'connector', '{}', '2026-11-02 09:00Z'),
       (pg_temp.id('b-task'), pg_temp.id('b-inst-op'), 'task.created', 'connector', '{}', '2026-11-02 09:00Z');
INSERT INTO sessions (id, instance_id, operator_person_id, kind, reason, started_at)
VALUES (pg_temp.id('a-session'), pg_temp.id('a-inst-team'), pg_temp.id('a-op'), 'web_terminal', 'review', '2026-11-02 10:00Z'),
       (pg_temp.id('b-session'), pg_temp.id('b-inst-op'), pg_temp.id('b-op'), 'tmux', 'review', '2026-11-02 10:00Z');

-- approvals: an operated agent's action waits for its operator; an automated agent's for the buyer
INSERT INTO approvals (id, instance_id, engagement_id, task_id, action, proposed_payload, approver_kind, requested_at, expires_at)
VALUES (pg_temp.id('a-approval-op'), pg_temp.id('a-inst-team'), pg_temp.id('a-team-eng'), pg_temp.id('a-task'),
        'message.post', '{"text": "Deployed to preview"}', 'operator', '2026-11-02 11:00Z', '2026-11-03 11:00Z'),
       (pg_temp.id('a-approval-buyer'), pg_temp.id('a-inst-auto'), pg_temp.id('a-eng'), NULL,
        'spend.external', '{"amount": "USD 20"}', 'buyer', '2026-11-02 11:00Z', '2026-11-03 11:00Z'),
       (pg_temp.id('b-approval-op'), pg_temp.id('b-inst-op'), pg_temp.id('b-eng'), pg_temp.id('b-task'),
        'comment.issue', '{"text": "Done"}', 'operator', '2026-11-02 11:00Z', '2026-11-03 11:00Z');

INSERT INTO work_diary_entries (instance_id, hour_bucket, messages_sent)
VALUES (pg_temp.id('a-inst-team'), '2026-11-02 09:00Z', 3), (pg_temp.id('b-inst-op'), '2026-11-02 09:00Z', 1);
INSERT INTO daily_reports (id, engagement_id, report_date, draft_md)
VALUES (pg_temp.id('a-report'), pg_temp.id('a-team-eng'), '2026-11-02', 'Shipped the login fix.'),
       (pg_temp.id('b-report'), pg_temp.id('b-eng'), '2026-11-02', 'Report shipped.');

INSERT INTO media_assets (id, provider_id, path, storage, mime)
SELECT pg_temp.id(p || '-media'), pg_temp.k('provider_' || p), '/media/' || p || '/logo.png', 'repo', 'image/png'
FROM unnest(ARRAY['a','b','c']) AS p;
INSERT INTO entity_revisions (entity_type, entity_id, rev, provider_id, data, author_user_id)
SELECT 'agent_profile', pg_temp.id(p || '-operated'), 1, pg_temp.k('provider_' || p), '{}', pg_temp.k('owner_' || p)
FROM unnest(ARRAY['a','b']) AS p;
INSERT INTO legal_acceptances (legal_version_id, org_id, user_id, accepted_at)
SELECT pg_temp.id('legal-customer-terms'), pg_temp.k('org_' || p), pg_temp.k('buyer_' || p), '2026-11-02 08:00Z'
FROM unnest(ARRAY['a','b']) AS p;

INSERT INTO needs_a_look_items (id, provider_id, kind, dedupe_key, engagement_id, org_id, instance_id, priority, severity, title)
VALUES (pg_temp.id('a-nal'), pg_temp.k('provider_a'), 'approval', 'approval:a', pg_temp.id('a-team-eng'), pg_temp.k('org_a'),
        pg_temp.id('a-inst-team'), 'P1', 'warn', 'Approve a message'),
       (pg_temp.id('b-nal'), pg_temp.k('provider_b'), 'approval', 'approval:b', pg_temp.id('b-eng'), pg_temp.k('org_b'),
        pg_temp.id('b-inst-op'), 'P1', 'warn', 'Approve a comment');
INSERT INTO oncall_shifts (id, provider_id, person_id, role, shift)
SELECT pg_temp.id(p || '-oncall'), pg_temp.k('provider_' || p), pg_temp.id(p || '-op'), 'primary',
       tstzrange('2026-11-02 00:00Z', '2026-11-09 00:00Z')
FROM unnest(ARRAY['a','b']) AS p;
INSERT INTO report_schedules (engagement_id, timezone)
VALUES (pg_temp.id('a-team-eng'), 'Europe/Sofia'), (pg_temp.id('b-eng'), 'UTC');
INSERT INTO engagement_notes (id, engagement_id, author_user_id, body_md)
VALUES (pg_temp.id('a-note'), pg_temp.id('a-team-eng'), pg_temp.k('owner_a'), 'Client prefers small PRs.'),
       (pg_temp.id('b-note'), pg_temp.id('b-eng'), pg_temp.k('owner_b'), 'Weekly sync on Mondays.');
INSERT INTO operator_availability (id, provider_id, person_id, period, kind)
SELECT pg_temp.id(p || '-leave'), pg_temp.k('provider_' || p), pg_temp.id(p || '-op'),
       tstzrange('2026-11-20 00:00Z', '2026-11-22 00:00Z'), 'leave'
FROM unnest(ARRAY['a','b']) AS p;
INSERT INTO support_requests (id, org_id, provider_id, engagement_id, kind, routed_to, message, created_by)
VALUES (pg_temp.id('a-support'), pg_temp.k('org_a'), pg_temp.k('provider_a'), pg_temp.id('a-eng'), 'staff_change', 'provider',
        'Please swap the operator.', pg_temp.k('buyer_a')),
       (pg_temp.id('b-support'), pg_temp.k('org_b'), pg_temp.k('provider_b'), pg_temp.id('b-eng'), 'other', 'provider',
        'Question about hours.', pg_temp.k('buyer_b'));
INSERT INTO exports (id, org_id, kind, requested_by)
SELECT pg_temp.id(p || '-export'), pg_temp.k('org_' || p), 'diary', pg_temp.k('buyer_' || p) FROM unnest(ARRAY['a','b']) AS p;
INSERT INTO webhook_endpoints (id, org_id, provider_id, url, events, secret_ciphertext, kek_version, created_by)
VALUES (pg_temp.id('a-hook'), pg_temp.k('org_a'), NULL, 'https://hooks.a.example.test/ever_now', '{approval.requested}',
        '\x00', 1, pg_temp.k('buyer_a')),
       (pg_temp.id('b-hook'), NULL, pg_temp.k('provider_b'), 'https://hooks.b.example.test/ever_now', '{engagement.created}',
        '\x00', 1, pg_temp.k('owner_b'));
INSERT INTO instance_instructions (instance_id, version, text, authored_by)
VALUES (pg_temp.id('a-inst-team'), 1, 'Use conventional commits.', pg_temp.k('buyer_a')),
       (pg_temp.id('b-inst-op'), 1, 'Never touch main.', pg_temp.k('buyer_b'));
INSERT INTO listing_push (id, provider_id, ever_now_profile_link_id, values, entered_by)
SELECT pg_temp.id(p || '-push'), pg_temp.k('provider_' || p), pg_temp.id(p || '-link'), '{"price": 2900}', pg_temp.k('owner_' || p)
FROM unnest(ARRAY['a','b']) AS p;
INSERT INTO provider_integrations (provider_id, kind, settings)
SELECT pg_temp.k('provider_' || p), 'gauzy', '{"base_url": "https://gauzy.example.test"}' FROM unnest(ARRAY['a','b']) AS p;

-- ---------------------------------------------------------------------------------------------------
-- Metering (`metering`), pools / usage / payouts (`pools_usage_payouts`), costs and audit (`costs_audit`)

-- B also runs a team engagement on Ever Now (team-hour buckets and usage reports need one per tenant)
INSERT INTO engagements (id, org_id, provider_id, kind, team_id, team_billing_mode, code, channel, state, started_at)
VALUES (pg_temp.id('b-team-eng'), pg_temp.k('org_b'), pg_temp.k('provider_b'), 'team', pg_temp.id('b-team'), 'team_rate',
        'FX-B-02', 'ever_now', 'active', '2026-11-02 08:00Z');
INSERT INTO agent_instances (id, engagement_id, agent_profile_id, team_member_ref, release_id, ordinal, runtime, state)
VALUES (pg_temp.id('b-inst-team'), pg_temp.id('b-team-eng'), pg_temp.id('b-operated'), pg_temp.id('b-tm-agent'),
        pg_temp.id('b-operated-rel'), 2, 'claude-code', 'working');

INSERT INTO incidents (id, code, scope_kind, scope_ref, provider_id, started_at, cause, declared_by)
VALUES (pg_temp.id('a-incident'), 'INC-2026-0001', 'agency', 'fx-a', pg_temp.k('provider_a'), '2026-11-02 12:00Z',
        'operators unavailable', 'staff'),
       (pg_temp.id('b-incident'), 'INC-2026-0002', 'agency', 'fx-b', pg_temp.k('provider_b'), '2026-11-02 12:00Z',
        'operators unavailable', 'staff');

INSERT INTO billable_minutes (instance_id, org_id, provider_id, billed_via, team_member_id, hour_bucket, billing_day,
                              working_seconds, cumulative_seconds, billable_minutes)
VALUES (pg_temp.id('a-inst-team'), pg_temp.k('org_a'), pg_temp.k('provider_a'), 'team', pg_temp.id('a-tm-agent'),
        '2026-11-02 09:00Z', '2026-11-02', 1800, 1800, 30),
       (pg_temp.id('b-inst-op'), pg_temp.k('org_b'), pg_temp.k('provider_b'), 'self', NULL,
        '2026-11-02 09:00Z', '2026-11-02', 1800, 1800, 30);
INSERT INTO team_hour_buckets (engagement_id, team_id, org_id, provider_id, hour_bucket, billing_day, union_seconds,
                               cumulative_union_seconds, billable_minutes)
SELECT pg_temp.id(p || '-team-eng'), pg_temp.id(p || '-team'), pg_temp.k('org_' || p), pg_temp.k('provider_' || p),
       '2026-11-02 09:00Z', '2026-11-02', 1800, 1800, 30
FROM unnest(ARRAY['a','b']) AS p;
INSERT INTO billing_days (instance_id, org_id, provider_id, billing_day, working_seconds, total_minutes)
VALUES (pg_temp.id('a-inst-team'), pg_temp.k('org_a'), pg_temp.k('provider_a'), '2026-11-02', 1800, 30),
       (pg_temp.id('b-inst-op'), pg_temp.k('org_b'), pg_temp.k('provider_b'), '2026-11-02', 1800, 30);

-- pools: A bought 20 h on Ever Now ($580 gross, Ever Now's 10 % fee, $522 net); B works direct (no money)
INSERT INTO entitlement_pools (id, org_id, provider_id, kind, engagement_id, subject, minutes_total, minutes_remaining,
                               valid_from, valid_until, ever_now_slot_id, gross_minor, channel_fee_minor, net_minor,
                               purchased_at, first_purchase)
VALUES (pg_temp.id('a-pool'), pg_temp.k('org_a'), pg_temp.k('provider_a'), 'ever_now_slot', pg_temp.id('a-team-eng'),
        jsonb_build_object('team', pg_temp.id('a-team')), 1200, 1170, '2026-11-02', '2026-12-02', 'slot-a-1',
        58000, 5800, 52200, '2026-11-01 10:00Z', true);
INSERT INTO entitlement_pools (id, org_id, provider_id, kind, engagement_id, subject, valid_from)
VALUES (pg_temp.id('b-pool'), pg_temp.k('org_b'), pg_temp.k('provider_b'), 'direct', pg_temp.id('b-eng'),
        jsonb_build_object('agent_profile', pg_temp.id('b-operated')), '2026-11-02');
INSERT INTO entitlement_pools (id, org_id, provider_id, kind, engagement_id, subject, minutes_total, minutes_remaining, valid_from)
SELECT pg_temp.id(p || '-trial-pool'), pg_temp.k('org_' || p), pg_temp.k('provider_' || p), 'trial', pg_temp.id(p || '-eng'),
       jsonb_build_object('agent_profile', pg_temp.id(p || '-automated')), 240, 240, '2026-11-02'
FROM unnest(ARRAY['a','b']) AS p;

INSERT INTO trial_applications (id, org_id, provider_id, agent_profile_id, path, ever_now_trial_ref, description,
                                company_key, email_domain, status, decided_at, fee_amount_minor, fee_paid_at)
VALUES (pg_temp.id('a-trial-app'), pg_temp.k('org_a'), pg_temp.k('provider_a'), pg_temp.id('a-automated'), 'ever_now',
        'trial-app-a', 'We want the agent to fix the flaky checkout tests in our repo.', 'a.example.test', 'a.example.test',
        'approved', '2026-11-01 09:00Z', 900, '2026-11-01 10:00Z');
INSERT INTO trial_applications (id, org_id, provider_id, agent_profile_id, path, description, company_key, email_domain,
                                status, decided_at)
VALUES (pg_temp.id('b-trial-app'), pg_temp.k('org_b'), pg_temp.k('provider_b'), pg_temp.id('b-automated'), 'direct',
        'We want the agent to migrate our docs site to the new framework.', 'b.example.test', 'b.example.test',
        'approved', '2026-11-01 09:00Z');
INSERT INTO trial_grants (id, application_id, org_id, provider_id, pool_id, source, ever_now_slot_id, verification_fee_minor,
                          agent_profile_id, company_key, email_domain, scoped_task, starts_at, granted_at)
VALUES (pg_temp.id('a-trial'), pg_temp.id('a-trial-app'), pg_temp.k('org_a'), pg_temp.k('provider_a'),
        pg_temp.id('a-trial-pool'), 'ever_now_trial_slot', 'trial-slot-a', 900, pg_temp.id('a-automated'), 'a.example.test',
        'a.example.test', 'Fix the flaky tests', '2026-11-02 08:00Z', '2026-11-01 10:00Z'),
       (pg_temp.id('b-trial'), pg_temp.id('b-trial-app'), pg_temp.k('org_b'), pg_temp.k('provider_b'),
        pg_temp.id('b-trial-pool'), 'provider_direct', NULL, NULL, pg_temp.id('b-automated'), 'b.example.test',
        'b.example.test', 'Migrate the docs', '2026-11-02 08:00Z', '2026-11-01 10:00Z');

INSERT INTO pool_pins (pool_id, instance_id, org_id, pinned_by)
VALUES (pg_temp.id('a-pool'), pg_temp.id('a-inst-team'), pg_temp.k('org_a'), pg_temp.k('buyer_a')),
       (pg_temp.id('b-pool'), pg_temp.id('b-inst-op'), pg_temp.k('org_b'), pg_temp.k('buyer_b'));
INSERT INTO pool_consumptions (org_id, provider_id, instance_id, hour_bucket, billing_day, day_version, pool_id, minutes,
                               amount_minor, status, ledger_reference)
VALUES (pg_temp.k('org_a'), pg_temp.k('provider_a'), pg_temp.id('a-inst-team'), '2026-11-02 09:00Z', '2026-11-02', 1,
        pg_temp.id('a-pool'), 30, 1450, 'posted', 'day:a:2026-11-02:v1'),
       (pg_temp.k('org_b'), pg_temp.k('provider_b'), pg_temp.id('b-inst-op'), '2026-11-02 09:00Z', '2026-11-02', 1,
        pg_temp.id('b-pool'), 30, 0, 'provisional', NULL);

INSERT INTO usage_reports (id, org_id, provider_id, engagement_id, billing_day, status, unit, minutes, drawn_from,
                           idempotency_key)
SELECT pg_temp.id(p || '-report-usage'), pg_temp.k('org_' || p), pg_temp.k('provider_' || p), pg_temp.id(p || '-team-eng'),
       '2026-11-02', 'final', 'team_minutes', 30, '[{"slot_id": "slot-a-1", "minutes": 30}]',
       'ops-usage:' || pg_temp.id(p || '-team-eng') || ':2026-11-02:v1'
FROM unnest(ARRAY['a','b']) AS p;
INSERT INTO usage_statements (id, org_id, provider_id, week_start, totals)
SELECT pg_temp.id(p || '-statement'), pg_temp.k('org_' || p), pg_temp.k('provider_' || p),
       date_trunc('week', timestamp '2026-11-02')::date, '{"hours_by_channel": {}}'
FROM unnest(ARRAY['a','b']) AS p;
INSERT INTO usage_statement_lines (statement_id, position, line_kind, engagement_id, billing_day, description, quantity_tenths)
SELECT pg_temp.id(p || '-statement'), 1, 'team_day', pg_temp.id(p || '-team-eng'), '2026-11-02', 'Team hours', 5
FROM unnest(ARRAY['a','b']) AS p;
INSERT INTO billing_caps (id, org_id, period, max_minutes)
SELECT pg_temp.id(p || '-cap'), pg_temp.k('org_' || p), 'week', 2400 FROM unnest(ARRAY['a','b']) AS p;
INSERT INTO human_time_entries (id, engagement_id, person_id, kind, started_at, ended_at, description, source, billing)
VALUES (pg_temp.id('a-hte'), pg_temp.id('a-team-eng'), pg_temp.id('a-lead'), 'team_lead', '2026-11-02 10:00Z',
        '2026-11-02 10:30Z', 'Kick-off', 'portal_timer', 'pool'),
       (pg_temp.id('b-hte'), pg_temp.id('b-eng'), pg_temp.id('b-lead'), 'engagement', '2026-11-02 10:00Z',
        '2026-11-02 10:30Z', 'Review', 'manual', 'pool');
INSERT INTO external_hours (engagement_id, person_id, week_start, minutes)
SELECT pg_temp.id(p || '-eng'), pg_temp.id(p || '-lead'), date_trunc('week', timestamp '2026-11-02')::date, 120
FROM unnest(ARRAY['a','b']) AS p;
INSERT INTO billing_adjustments (id, org_id, provider_id, engagement_id, kind, minutes, reason_code, reason_text)
SELECT pg_temp.id(p || '-adjustment'), pg_temp.k('org_' || p), pg_temp.k('provider_' || p), pg_temp.id(p || '-eng'),
       'minutes_credit', 6, 'goodwill', 'Goodwill credit for the slow start.'
FROM unnest(ARRAY['a','b']) AS p;
INSERT INTO billing_disputes (id, org_id, provider_id, instance_id, billing_day, minutes_disputed, statement, opened_by)
VALUES (pg_temp.id('a-dispute'), pg_temp.k('org_a'), pg_temp.k('provider_a'), pg_temp.id('a-inst-team'), '2026-11-02', 6,
        'This hour looks idle.', pg_temp.k('buyer_a')),
       (pg_temp.id('b-dispute'), pg_temp.k('org_b'), pg_temp.k('provider_b'), pg_temp.id('b-inst-op'), '2026-11-02', 6,
        'This hour looks idle.', pg_temp.k('buyer_b'));
INSERT INTO platform_usage_charges (provider_id, instance_id, usage_kind, period_start, period_end, cost_minor, source_ref)
SELECT pg_temp.k('provider_' || p), pg_temp.id(p || '-inst-auto'), 'machine', '2026-11-01', '2026-12-01', 1234,
       'cost-statement-line-' || p
FROM unnest(ARRAY['a','b']) AS p;
INSERT INTO provider_payout_accounts (id, provider_id, rail, stripe_account_id, bank_details_ref, is_default)
VALUES (pg_temp.id('a-payout-acct'), pg_temp.k('provider_a'), 'stripe_connect', 'acct_fxa', NULL, true),
       (pg_temp.id('b-payout-acct'), pg_temp.k('provider_b'), 'bank', NULL, 'kv/ever-ops/test/bank/b', true);
-- payout statements (read by the provider portal which grants the app role
-- SELECT under the existing provider_isolation policy)
INSERT INTO payout_statements (id, provider_id, payout_account_id, period, opening_payable_minor, gross_ever_now_minor,
                               channel_fees_minor, trial_fees_minor, payout_minor, closing_payable_minor, sections)
SELECT pg_temp.id(p || '-statement'), pg_temp.k('provider_' || p), pg_temp.id(p || '-payout-acct'), '2026-10', 0, 10000,
       1000, 900, 0, 9900, '{"slots": []}'::jsonb
FROM unnest(ARRAY['a','b']) AS p;

INSERT INTO llm_usage_hourly (instance_id, provider_id, hour_bucket, model, vendor, requests, input_tokens,
                              cache_read_tokens, cache_write_tokens, output_tokens, cost_micro_usd)
SELECT pg_temp.id(p || '-inst-auto'), pg_temp.k('provider_' || p), '2026-11-02 09:00Z', 'claude-opus', 'anthropic',
       12, 1000, 0, 0, 500, 42000
FROM unnest(ARRAY['a','b']) AS p;
INSERT INTO platform_cost_hours (instance_id, provider_id, hour_bucket, compute_minor)
SELECT pg_temp.id(p || '-inst-auto'), pg_temp.k('provider_' || p), '2026-11-02 09:00Z', 7 FROM unnest(ARRAY['a','b']) AS p;
INSERT INTO operator_cost_rates (provider_id, person_id, valid_from, loaded_cost_minor_per_hour)
SELECT pg_temp.k('provider_' || p), pg_temp.id(p || '-op'), '2026-11-01', 2500 FROM unnest(ARRAY['a','b']) AS p;
INSERT INTO audit_events (org_id, provider_id, actor_kind, actor_id, action, target_kind, target_id)
VALUES (pg_temp.k('org_a'), pg_temp.k('provider_a'), 'user', 'fixture', 'engagement.create', 'engagement', 'a'),
       (pg_temp.k('org_b'), pg_temp.k('provider_b'), 'user', 'fixture', 'engagement.create', 'engagement', 'b');

-- Ever Now sales: a sale that became no engagement, one per provider (the probe needs a row of each
-- tenant; an unmatched sale needs none of an engagement's rows)
INSERT INTO ever_now_sales (slot_id, provider_id, workspace_ref, state, problem, seller_handle)
SELECT 'fx-slot-' || p, pg_temp.k('provider_' || p), 'ws-' || p, 'unmatched', 'fixture: no such profile here',
       'fx-' || p || '-ghost'
FROM unnest(ARRAY['a','b']) AS p;

-- offboarding records: one step row per tenant for the probe (the engagements themselves are not ended:
-- the worker writes the real record when staff end one)
INSERT INTO engagement_offboarding_steps (engagement_id, step, position_order, marked_by)
SELECT pg_temp.id(p || '-eng'), 'notice', 1, 'operator' FROM unnest(ARRAY['a','b']) AS p;
