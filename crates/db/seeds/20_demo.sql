-- SPDX-License-Identifier: Apache-2.0
-- Seed set `demo` (data-model §9 item 12; dev and local only — never in a hosted stage / prod environment): on top of
-- `platform` + `sample-agency`, a second provider `demo-agency` (one human sold alone, one operated and one automated
-- agent, one mixed team billed per member), two client orgs (acme-demo with engagements at both providers incl. a
-- human-only direct engagement with a valueless direct pool; globex-demo with a team_rate team engagement), one
-- engagement in each gate mode (waivers, a standing production deploy consent under no_gate), a pending buyer
-- approval from the automated agent, an Ever Now trial (application → approval → paid slot → grant booked into the next
-- free operator slot), two Ever Now purchases (one first block, one with a money-back refund), Ever Now payouts
-- covering them, mirrored listings "as if echoed by Ever Now", operator calendars for a fortnight, hand-off tokens,
-- Ever Now profile links in `active` and `error`, a week of metering for both team modes' data paths, usage reports
-- (provisional, final, acked, one late-event adjustment), a weekly usage statement, a month of Ever One usage at cost,
-- a draft payout statement and a CMU- provider usage invoice — plus the ledger entries behind the money.
-- Fixed epoch: Monday 2026-11-02 … Friday 2026-11-06 (UTC). Every id md5-derived; every update guarded; idempotent.

CREATE OR REPLACE FUNCTION pg_temp.sid(name text) RETURNS uuid LANGUAGE sql IMMUTABLE AS
  $$ SELECT md5('ever-ops-seed:' || name)::uuid $$;
CREATE OR REPLACE FUNCTION pg_temp.uid(email text) RETURNS uuid LANGUAGE sql STABLE AS
  $$ SELECT id FROM users WHERE users.email = $1::citext $$;
-- a deterministic ULID-shaped id (Crockford digits only) for seeded ledger entries
CREATE OR REPLACE FUNCTION pg_temp.ulid(n int) RETURNS text LANGUAGE sql IMMUTABLE AS
  $$ SELECT '01JD1' || lpad(n::text, 21, '0') $$;
CREATE OR REPLACE FUNCTION pg_temp.usd(key text, kind text, amount bigint) RETURNS jsonb LANGUAGE sql IMMUTABLE AS
  $$ SELECT jsonb_build_object('key', key, 'kind', kind, 'currency', 'USD', 'amount', amount) $$;
CREATE OR REPLACE FUNCTION pg_temp.mins(key text, amount bigint) RETURNS jsonb LANGUAGE sql IMMUTABLE AS
  $$ SELECT jsonb_build_object('key', key, 'kind', 'memo', 'currency', 'MIN', 'amount', amount) $$;

-- ---------------------------------------------------------------------------------------------------
-- People and tenants

INSERT INTO users (id, email, display_name)
SELECT pg_temp.sid('demo:user:' || e), e, n
FROM (VALUES ('owner@demo-agency.example.test','Demo Owner'), ('operator@demo-agency.example.test','Dana O.'),
             ('owner@acme.example.test','Avery Acme'), ('member@acme.example.test','Morgan Acme'),
             ('owner@globex.example.test','Gale Globex')) AS u(e, n)
ON CONFLICT (email) DO NOTHING;

INSERT INTO providers (id, slug, display_name, legal_name, country, kind, status, website_url, site_origins, support_email,
                       billing_email, ever_now_workspace_ref, ever_now_payee, onboarding_source, integrates_via, tr,
                       onboarded_at)
VALUES (pg_temp.sid('demo:provider'), 'demo-agency', 'Demo Agency', 'Demo Agency OÜ', 'EE', 'agency', 'active',
        'https://demo-agency.example.test', '{https://demo-agency.example.test}', 'support@demo-agency.example.test',
        'billing@demo-agency.example.test', 'ws-demo-agency', 'ever_ops', 'seed', 'ever_now_and_direct',
        '{"en": {"tagline": "A second agency, for demos", "about": "Demo data."}}', '2026-11-01 00:00Z')
ON CONFLICT (slug) DO NOTHING;
UPDATE providers SET ever_now_workspace_ref = 'ws-sample-agency'
 WHERE id = pg_temp.sid('provider:sample-agency') AND ever_now_workspace_ref IS NULL;

INSERT INTO people (id, provider_id, slug, first_name, last_name, display_name, kind, human_role, is_operator,
                    sold_alone_in_ops, publication, moderation, position_order, tr)
VALUES (pg_temp.sid('demo:person:dana-o'), pg_temp.sid('demo:provider'), 'dana-o', 'Dana', 'O.', 'Dana O.', 'employee',
        'senior_engineer', true, true, 'published', 'approved', 1, '{"en": {"title": "Senior Engineer"}}'),
       (pg_temp.sid('demo:person:lee-h'), pg_temp.sid('demo:provider'), 'lee-h', 'Lee', 'H.', 'Lee H.', 'contractor',
        'lead_engineer', false, true, 'published', 'approved', 2, '{"en": {"title": "Lead Engineer"}}')
ON CONFLICT (slug) DO NOTHING;
INSERT INTO provider_members (provider_id, user_id, role, person_id)
VALUES (pg_temp.sid('demo:provider'), pg_temp.uid('owner@demo-agency.example.test'), 'provider_owner', NULL),
       (pg_temp.sid('demo:provider'), pg_temp.uid('operator@demo-agency.example.test'), 'operator', pg_temp.sid('demo:person:dana-o'))
ON CONFLICT (provider_id, user_id, role) DO NOTHING;

INSERT INTO agent_profiles (id, provider_id, slug, name, tier, category_slug, repo_full_name, avatar_path,
                            default_operator_person_id, managed, unmanaged_accepted_by, unmanaged_accepted_at,
                            runtimes_supported, runtime_default, tech_list, publication, moderation, position_order, tr)
VALUES (pg_temp.sid('demo:agent:ava'), pg_temp.sid('demo:provider'), 'demo-ava', 'Ava', 'senior', 'full-stack',
        'demo-agency/agent-ava', '/media/demo/ava.png', pg_temp.sid('demo:person:dana-o'), true, NULL, NULL,
        ARRAY['claude-code','codex'], 'claude-code', 'TypeScript, React, PostgreSQL', 'published', 'approved', 1,
        '{"en": {"title": "Virtual Senior Full Stack Engineer"}}'),
       (pg_temp.sid('demo:agent:bolt'), pg_temp.sid('demo:provider'), 'demo-bolt', 'Bolt', 'engineer', 'qa',
        'demo-agency/agent-bolt', '/media/demo/bolt.png', NULL, false, pg_temp.uid('owner@demo-agency.example.test'),
        '2026-11-01 00:00Z', ARRAY['claude-code'], 'claude-code', 'Playwright, CI', 'published', 'approved', 2,
        '{"en": {"title": "Virtual QA Engineer"}}')
ON CONFLICT (slug) DO NOTHING;

-- demo releases: the two demo agents, and the three Jigsaw Squad agents of Sample Agency (dev data only)
INSERT INTO agent_releases (id, agent_profile_id, version, git_tag, git_sha, manifest, eval_report, changelog_md, base_image,
                            status, released_at)
SELECT pg_temp.sid('demo:release:' || a), p.id, '1.0.0', 'v1.0.0', repeat('d', 40), '{}', '{"passed": true}',
       'Demo release.', 'ever-agent-base-2026.11', 'available', '2026-11-01 00:00Z'
FROM unnest(ARRAY['demo-ava','demo-bolt','eider-dune','lantern-quail','dapple-otter']) AS a
JOIN agent_profiles p ON p.slug = a
ON CONFLICT (agent_profile_id, version) DO NOTHING;
UPDATE agent_profiles p SET current_release_id = pg_temp.sid('demo:release:' || p.slug)
 WHERE p.slug IN ('demo-ava','demo-bolt','eider-dune','lantern-quail','dapple-otter')
   AND p.current_release_id IS DISTINCT FROM pg_temp.sid('demo:release:' || p.slug);

INSERT INTO operator_certifications (provider_id, person_id, agent_profile_id, certified_at, certified_by, evidence)
VALUES (pg_temp.sid('demo:provider'), pg_temp.sid('demo:person:dana-o'), pg_temp.sid('demo:agent:ava'), '2026-11-01 00:00Z',
        pg_temp.uid('owner@demo-agency.example.test'), '{"seed": "demo"}')
ON CONFLICT (person_id, agent_profile_id) DO NOTHING;

-- the mixed team, billed per member
INSERT INTO teams (id, provider_id, slug, name, category_slug, lead_operator_person_id, billing_mode, concurrency,
                   publication, moderation, tr)
VALUES (pg_temp.sid('demo:team:mixed'), pg_temp.sid('demo:provider'), 'demo-mixed', 'Mixed Pod', 'product-pod',
        pg_temp.sid('demo:person:lee-h'), 'per_member', 2, 'published', 'approved',
        '{"en": {"tagline": "A human lead, an operated agent and an automated one"}}')
ON CONFLICT (slug) DO NOTHING;
INSERT INTO team_members (id, team_id, member_kind, person_id, agent_profile_id, role, instances, operator_person_id,
                          unmanaged_accepted_by, unmanaged_accepted_at, position_order, active_during)
VALUES (pg_temp.sid('demo:tm:lead'), pg_temp.sid('demo:team:mixed'), 'human', pg_temp.sid('demo:person:lee-h'), NULL, 'lead',
        0, NULL, NULL, NULL, 0, tstzrange('2026-11-01 00:00Z', NULL)),
       (pg_temp.sid('demo:tm:ava'), pg_temp.sid('demo:team:mixed'), 'agent', NULL, pg_temp.sid('demo:agent:ava'), 'engineer',
        1, pg_temp.sid('demo:person:dana-o'), NULL, NULL, 1, tstzrange('2026-11-01 00:00Z', NULL)),
       (pg_temp.sid('demo:tm:bolt'), pg_temp.sid('demo:team:mixed'), 'agent', NULL, pg_temp.sid('demo:agent:bolt'), 'qa',
        1, NULL, pg_temp.uid('owner@demo-agency.example.test'), '2026-11-01 00:00Z', 2, tstzrange('2026-11-01 00:00Z', NULL))
ON CONFLICT (id) DO NOTHING;

-- Ever Now profile links (active and error) and the mirrored listings, as if echoed by Ever Now
INSERT INTO ever_now_profile_links (id, subject_kind, subject_id, workspace_ref, ever_now_account_ref, handle, profile_url,
                                    kind, badges, sync_state, last_error)
VALUES (pg_temp.sid('demo:link:ava'), 'agent', pg_temp.sid('demo:agent:ava'), 'ws-demo-agency', 'acct-demo-ava', 'demo-ava',
        'https://now.ever.co/@demo-ava', 'agent', '{agent,operated}', 'active', NULL),
       (pg_temp.sid('demo:link:bolt'), 'agent', pg_temp.sid('demo:agent:bolt'), 'ws-demo-agency', 'acct-demo-bolt',
        'demo-bolt', 'https://now.ever.co/@demo-bolt', 'agent', '{agent,automated}', 'active', NULL),
       (pg_temp.sid('demo:link:mixed'), 'team', pg_temp.sid('demo:team:mixed'), 'ws-demo-agency', 'acct-demo-mixed',
        'demo-mixed', 'https://now.ever.co/@demo-mixed', 'team', '{team,operated}', 'active', NULL),
       (pg_temp.sid('demo:link:lee-h'), 'person', pg_temp.sid('demo:person:lee-h'), 'ws-demo-agency', NULL, 'lee-h', NULL,
        'human', '{human}', 'error', 'Ever Now refused the handle (demo error state)'),
       (pg_temp.sid('demo:link:jigsaw-squad'), 'team', pg_temp.sid('team:jigsaw-squad'), 'ws-sample-agency', 'acct-jigsaw-squad',
        'jigsaw-squad', 'https://now.ever.co/@jigsaw-squad', 'team', '{team,operated}', 'active', NULL),
       (pg_temp.sid('demo:link:agency-lead'), 'person', pg_temp.sid('person:rhea-s'), 'ws-sample-agency', 'acct-agency-lead', 'agency-lead',
        'https://now.ever.co/@agency-lead', 'human', '{human}', 'active', NULL)
ON CONFLICT (subject_kind, subject_id) DO NOTHING;
INSERT INTO ever_now_price_mirror (id, profile_link_id, subject_kind, subject_ref, hourly_minor, team_billing_mode,
                                   team_hourly_minor, member_rates, block_offers, trial_slot, next_slot_at, source_version, read_at)
VALUES (pg_temp.sid('demo:mirror:ava'), pg_temp.sid('demo:link:ava'), 'agent_profile', pg_temp.sid('demo:agent:ava'), 2900,
        NULL, NULL, '{}', '[{"hours": 10, "discount_bps": 0}]', '{"minutes": 240, "verification_fee_minor": 900, "enabled": true}',
        '2026-11-02 09:00Z', 'rev-1', '2026-11-01 12:00Z'),
       (pg_temp.sid('demo:mirror:bolt'), pg_temp.sid('demo:link:bolt'), 'agent_profile', pg_temp.sid('demo:agent:bolt'), 1900,
        NULL, NULL, '{}', '[]', NULL, NULL, 'rev-1', '2026-11-01 12:00Z'),
       (pg_temp.sid('demo:mirror:mixed'), pg_temp.sid('demo:link:mixed'), 'team', pg_temp.sid('demo:team:mixed'), NULL,
        'per_member', NULL,
        jsonb_build_object(pg_temp.sid('demo:tm:lead')::text, 4900, pg_temp.sid('demo:tm:ava')::text, 2900,
                           pg_temp.sid('demo:tm:bolt')::text, 1900),
        '[]', NULL, '2026-11-02 09:00Z', 'rev-1', '2026-11-01 12:00Z'),
       (pg_temp.sid('demo:mirror:jigsaw-squad'), pg_temp.sid('demo:link:jigsaw-squad'), 'team', pg_temp.sid('team:jigsaw-squad'), NULL,
        'team_rate', 8500, '{}', '[{"hours": 20, "discount_bps": 0}]', NULL, '2026-11-02 09:00Z', 'rev-1', '2026-11-01 12:00Z'),
       (pg_temp.sid('demo:mirror:agency-lead'), pg_temp.sid('demo:link:agency-lead'), 'person', pg_temp.sid('person:rhea-s'), 4900,
        NULL, NULL, '{}', '[]', NULL, NULL, 'rev-1', '2026-11-01 12:00Z')
ON CONFLICT (profile_link_id, source_version) DO NOTHING;

-- operator calendars for a fortnight: weekdays 2026-11-02 … 13, 09:00–13:00 and 14:00–18:00 UTC
INSERT INTO operator_slots (id, provider_id, person_id, slot, capacity_points)
SELECT pg_temp.sid('demo:slot:' || p.slug || ':' || to_char(d + h, 'YYYYMMDDHH24')), p.provider_id, p.id,
       tstzrange(d + h, d + h + interval '4 hours'), 8
FROM people p
CROSS JOIN generate_series(timestamptz '2026-11-02 00:00Z', timestamptz '2026-11-13 00:00Z', interval '1 day') AS d
CROSS JOIN (VALUES (interval '9 hours'), (interval '14 hours')) AS hh(h)
WHERE p.slug IN ('dana-o','rhea-s','musa-e') AND extract(isodow FROM d) < 6
ON CONFLICT (id) DO NOTHING;
INSERT INTO operator_availability (id, provider_id, person_id, period, kind, note)
VALUES (pg_temp.sid('demo:leave:dana'), pg_temp.sid('demo:provider'), pg_temp.sid('demo:person:dana-o'),
        tstzrange('2026-11-12 00:00Z', '2026-11-13 00:00Z'), 'leave', 'Demo day off')
ON CONFLICT (id) DO NOTHING;
UPDATE operator_slots SET state = 'blocked', source = 'leave'
 WHERE person_id = pg_temp.sid('demo:person:dana-o') AND slot && tstzrange('2026-11-12 00:00Z', '2026-11-13 00:00Z')
   AND state <> 'blocked';

-- client orgs
INSERT INTO organizations (id, slug, name, kind, created_via)
VALUES (pg_temp.sid('demo:org:acme'), 'acme-demo', 'Acme (demo)', 'client', 'direct'),
       (pg_temp.sid('demo:org:globex'), 'globex-demo', 'Globex (demo)', 'client', 'ever_now_activation')
ON CONFLICT (slug) DO NOTHING;
INSERT INTO memberships (org_id, user_id, role)
VALUES (pg_temp.sid('demo:org:acme'), pg_temp.uid('owner@acme.example.test'), 'owner'),
       (pg_temp.sid('demo:org:acme'), pg_temp.uid('member@acme.example.test'), 'member'),
       (pg_temp.sid('demo:org:globex'), pg_temp.uid('owner@globex.example.test'), 'owner')
ON CONFLICT (org_id, user_id) DO NOTHING;
INSERT INTO billing_profiles (org_id, statement_name, statement_emails, billing_tz)
VALUES (pg_temp.sid('demo:org:acme'), 'Acme', '{owner@acme.example.test}', 'UTC'),
       (pg_temp.sid('demo:org:globex'), 'Globex', '{owner@globex.example.test}', 'UTC')
ON CONFLICT (org_id) DO NOTHING;

-- ---------------------------------------------------------------------------------------------------
-- Engagements: one per gate mode (acme × demo-agency), a human-only direct engagement (acme × Sample Agency), a
-- team_rate team engagement on Ever Now (globex × Sample Agency) and an Ever Now trial (globex × demo-agency)

INSERT INTO engagements (id, org_id, provider_id, kind, team_id, team_billing_mode, code, channel, direct_source, state,
                         ever_now_profile_link_id, lead_operator_person_id, starts_at, started_at)
VALUES (pg_temp.sid('demo:eng:acme-1'), pg_temp.sid('demo:org:acme'), pg_temp.sid('demo:provider'), 'agent', NULL, NULL,
        'ACME-01', 'ever_now', NULL, 'active', pg_temp.sid('demo:link:bolt'), NULL, '2026-11-02 08:00Z', '2026-11-02 08:00Z'),
       (pg_temp.sid('demo:eng:acme-2'), pg_temp.sid('demo:org:acme'), pg_temp.sid('demo:provider'), 'agent', NULL, NULL,
        'ACME-02', 'direct', 'provider_site', 'active', NULL, NULL, '2026-11-02 08:00Z', '2026-11-02 08:00Z'),
       (pg_temp.sid('demo:eng:acme-3'), pg_temp.sid('demo:org:acme'), pg_temp.sid('demo:provider'), 'agent', NULL, NULL,
        'ACME-03', 'direct', 'provider_site', 'active', NULL, NULL, '2026-11-02 08:00Z', '2026-11-02 08:00Z'),
       (pg_temp.sid('demo:eng:acme-4'), pg_temp.sid('demo:org:acme'), pg_temp.sid('provider:sample-agency'), 'human', NULL, NULL,
        'ACME-04', 'direct', 'upwork', 'active', NULL, pg_temp.sid('person:rhea-s'), '2026-11-02 08:00Z', '2026-11-02 08:00Z'),
       (pg_temp.sid('demo:eng:globex-1'), pg_temp.sid('demo:org:globex'), pg_temp.sid('provider:sample-agency'), 'team',
        pg_temp.sid('team:jigsaw-squad'), 'team_rate', 'GLOBEX-01', 'ever_now', NULL, 'active', pg_temp.sid('demo:link:jigsaw-squad'),
        pg_temp.sid('person:rhea-s'), '2026-11-02 09:00Z', '2026-11-02 09:00Z'),
       (pg_temp.sid('demo:eng:globex-2'), pg_temp.sid('demo:org:globex'), pg_temp.sid('demo:provider'), 'agent', NULL, NULL,
        'GLOBEX-02', 'ever_now', NULL, 'trial', pg_temp.sid('demo:link:ava'), pg_temp.sid('demo:person:dana-o'),
        '2026-11-02 09:00Z', '2026-11-02 09:00Z')
ON CONFLICT (org_id, code) DO NOTHING;

-- gate modes: provider_decides and no_gate need the owner's waiver first
INSERT INTO waiver_acceptances (id, engagement_id, gate_mode, legal_version_id, waiver_text_sha256, trusted_action_kinds,
                                accepted_by, accepted_at)
VALUES (pg_temp.sid('demo:waiver:acme-2'), pg_temp.sid('demo:eng:acme-2'), 'provider_decides',
        pg_temp.sid('legal:gate_waiver_provider_decides'), sha256('gate_waiver_provider_decides 2026.11'),
        '{issue.create,comment.pr}', pg_temp.uid('owner@acme.example.test'), '2026-11-02 08:00Z'),
       (pg_temp.sid('demo:waiver:acme-3'), pg_temp.sid('demo:eng:acme-3'), 'no_gate', pg_temp.sid('legal:gate_waiver_no_gate'),
        sha256('gate_waiver_no_gate 2026.11'), '{}', pg_temp.uid('owner@acme.example.test'), '2026-11-02 08:00Z')
ON CONFLICT (id) DO NOTHING;
UPDATE engagements SET gate_mode = 'provider_decides', trusted_action_kinds = '{issue.create,comment.pr}'
 WHERE id = pg_temp.sid('demo:eng:acme-2') AND gate_mode <> 'provider_decides';
UPDATE engagements SET gate_mode = 'no_gate', deploy_envs = '{production,preview}'
 WHERE id = pg_temp.sid('demo:eng:acme-3') AND gate_mode <> 'no_gate';

INSERT INTO agent_instances (id, engagement_id, agent_profile_id, team_member_ref, release_id, ordinal, runtime, state, is_trial)
VALUES (pg_temp.sid('demo:inst:bolt-1'), pg_temp.sid('demo:eng:acme-1'), pg_temp.sid('demo:agent:bolt'), NULL,
        pg_temp.sid('demo:release:demo-bolt'), 1, 'claude-code', 'working', false),
       (pg_temp.sid('demo:inst:bolt-2'), pg_temp.sid('demo:eng:acme-2'), pg_temp.sid('demo:agent:bolt'), NULL,
        pg_temp.sid('demo:release:demo-bolt'), 2, 'claude-code', 'waiting', false),
       (pg_temp.sid('demo:inst:bolt-3'), pg_temp.sid('demo:eng:acme-3'), pg_temp.sid('demo:agent:bolt'), NULL,
        pg_temp.sid('demo:release:demo-bolt'), 3, 'claude-code', 'ready', false),
       (pg_temp.sid('demo:inst:eider'), pg_temp.sid('demo:eng:globex-1'), pg_temp.sid('agent:eider-dune'),
        pg_temp.sid('team-member:jigsaw-squad:eider-dune'), pg_temp.sid('demo:release:eider-dune'), 1, 'claude-code', 'working', false),
       (pg_temp.sid('demo:inst:lantern'), pg_temp.sid('demo:eng:globex-1'), pg_temp.sid('agent:lantern-quail'),
        pg_temp.sid('team-member:jigsaw-squad:lantern-quail'), pg_temp.sid('demo:release:lantern-quail'), 1, 'codex', 'working', false),
       (pg_temp.sid('demo:inst:dapple'), pg_temp.sid('demo:eng:globex-1'), pg_temp.sid('agent:dapple-otter'),
        pg_temp.sid('team-member:jigsaw-squad:dapple-otter'), pg_temp.sid('demo:release:dapple-otter'), 1, 'claude-code', 'ready', false),
       (pg_temp.sid('demo:inst:ava-trial'), pg_temp.sid('demo:eng:globex-2'), pg_temp.sid('demo:agent:ava'), NULL,
        pg_temp.sid('demo:release:demo-ava'), 1, 'claude-code', 'working', true)
ON CONFLICT (id) DO NOTHING;

-- the owner's standing production deploy consent, only under no_gate, for the automated agent
INSERT INTO deploy_consents (id, engagement_id, env, gate_mode, legal_version_id, consent_text_sha256, accepted_by, accepted_at)
VALUES (pg_temp.sid('demo:consent:acme-3'), pg_temp.sid('demo:eng:acme-3'), 'production', 'no_gate',
        pg_temp.sid('legal:deploy_consent'), sha256('deploy_consent 2026.11'), pg_temp.uid('owner@acme.example.test'),
        '2026-11-02 08:05Z')
ON CONFLICT (id) DO NOTHING;

INSERT INTO assignments (id, instance_id, operator_person_id, role, active_during)
VALUES (pg_temp.sid('demo:assign:eider'), pg_temp.sid('demo:inst:eider'), pg_temp.sid('person:rhea-s'), 'lead_operator',
        tstzrange('2026-11-02 09:00Z', NULL)),
       (pg_temp.sid('demo:assign:lantern'), pg_temp.sid('demo:inst:lantern'), pg_temp.sid('person:rhea-s'), 'lead_operator',
        tstzrange('2026-11-02 09:00Z', NULL)),
       (pg_temp.sid('demo:assign:dapple'), pg_temp.sid('demo:inst:dapple'), pg_temp.sid('person:musa-e'), 'lead_operator',
        tstzrange('2026-11-02 09:00Z', NULL)),
       (pg_temp.sid('demo:assign:ava'), pg_temp.sid('demo:inst:ava-trial'), pg_temp.sid('demo:person:dana-o'), 'lead_operator',
        tstzrange('2026-11-02 09:00Z', NULL))
ON CONFLICT (id) DO NOTHING;

INSERT INTO engagement_members (engagement_id, person_id, team_member_id, human_role, billing, ever_now_mirror_id, started_at)
VALUES (pg_temp.sid('demo:eng:globex-1'), pg_temp.sid('person:rhea-s'), pg_temp.sid('team-member:jigsaw-squad:lead'),
        'lead_engineer', 'team_hour', NULL, '2026-11-02 09:00Z'),
       (pg_temp.sid('demo:eng:acme-4'), pg_temp.sid('person:rhea-s'), NULL, 'lead_engineer', 'human_hours',
        pg_temp.sid('demo:mirror:agency-lead'), '2026-11-02 08:00Z')
ON CONFLICT (engagement_id, person_id, started_at) DO NOTHING;

INSERT INTO handoff_tokens (token_sha256, kind, provider_id, intent, team_id, agent_profile_id, org_id, engagement_id,
                            external_ref, email_hint, expires_at, created_at)
VALUES (sha256('demo:handoff:globex-activation'), 'ever_now_activation', pg_temp.sid('provider:sample-agency'), 'activate',
        pg_temp.sid('team:jigsaw-squad'), NULL, pg_temp.sid('demo:org:globex'), pg_temp.sid('demo:eng:globex-1'),
        'cn-slot-globex-1', 'owner@globex.example.test', '2026-11-16 00:00Z', '2026-11-02 00:00Z'),
       (sha256('demo:handoff:agency-site'), 'agency_handoff', pg_temp.sid('demo:provider'), 'trial', NULL,
        pg_temp.sid('demo:agent:ava'), NULL, NULL, NULL, 'prospect@initech.example.test', '2026-11-16 00:00Z', '2026-11-02 00:00Z')
ON CONFLICT (token_sha256) DO NOTHING;

-- connections, routes, tasks, diary, daily report (globex team engagement)
INSERT INTO connections (id, org_id, kind, external_account_id, display_name)
VALUES (pg_temp.sid('demo:conn:globex-slack'), pg_temp.sid('demo:org:globex'), 'slack', 'T-GLOBEX', 'Globex Slack'),
       (pg_temp.sid('demo:conn:acme-github'), pg_temp.sid('demo:org:acme'), 'github', 'gh-install-acme', 'acme-inc')
ON CONFLICT (kind, external_account_id, org_id,
             coalesce(provider_app_id, '00000000-0000-0000-0000-000000000000'::uuid)) DO NOTHING;
INSERT INTO routes (id, connection_id, instance_id, target, is_primary)
VALUES (pg_temp.sid('demo:route:globex-eng'), pg_temp.sid('demo:conn:globex-slack'), pg_temp.sid('demo:inst:eider'), 'C-ENG', true),
       (pg_temp.sid('demo:route:acme-repo'), pg_temp.sid('demo:conn:acme-github'), pg_temp.sid('demo:inst:bolt-1'), 'acme/web', true)
ON CONFLICT (connection_id, target, instance_id) DO NOTHING;
INSERT INTO tasks (id, instance_id, source, external_ref, title, state, created_by)
VALUES (pg_temp.sid('demo:task:eider-1'), pg_temp.sid('demo:inst:eider'), 'chat', 'slack:1730538000.0001',
        'Add rate limiting to the public API', 'in_progress', 'connector'),
       (pg_temp.sid('demo:task:bolt-1'), pg_temp.sid('demo:inst:bolt-1'), 'github', 'github:acme/web#77',
        'Fix the flaky checkout test', 'in_review', 'connector')
ON CONFLICT (id) DO NOTHING;
INSERT INTO task_events (task_id, instance_id, kind, actor, payload, external_event_id, occurred_at)
VALUES (pg_temp.sid('demo:task:eider-1'), pg_temp.sid('demo:inst:eider'), 'task.created', 'connector', '{}', 'demo-te-1',
        '2026-11-02 09:05Z'),
       (pg_temp.sid('demo:task:bolt-1'), pg_temp.sid('demo:inst:bolt-1'), 'pr.opened', 'instance', '{"pr": 77}', 'demo-te-2',
        '2026-11-02 13:40Z')
ON CONFLICT (instance_id, external_event_id) WHERE external_event_id IS NOT NULL DO NOTHING;
INSERT INTO work_diary_entries (instance_id, hour_bucket, task_ids, commits, pull_requests, messages_sent, summary)
SELECT i.id, d + interval '9 hours', ARRAY[pg_temp.sid('demo:task:eider-1')],
       '[{"repo": "globex/api", "sha": "abc1234", "message": "rate limiter"}]', '[]', 2, 'Worked on the rate limiter.'
FROM agent_instances i, generate_series(timestamptz '2026-11-02 00:00Z', timestamptz '2026-11-06 00:00Z', interval '1 day') AS d
WHERE i.id = pg_temp.sid('demo:inst:eider')
ON CONFLICT (instance_id, hour_bucket) DO NOTHING;
INSERT INTO daily_reports (id, engagement_id, report_date, draft_md, final_md, sent_by_person_id, sent_at)
VALUES (pg_temp.sid('demo:report:globex-1:2026-11-02'), pg_temp.sid('demo:eng:globex-1'), '2026-11-02',
        'Rate limiter in review.', 'Rate limiter in review.', pg_temp.sid('person:rhea-s'), '2026-11-02 18:00Z')
ON CONFLICT (engagement_id, report_date) DO NOTHING;

-- approvals: the automated agent's pending buyer approval (buyer_approves), a provider-trusted kind that passed
-- (provider_decides), a production deploy on the standing consent (no_gate), an operated agent's operator approval
INSERT INTO approvals (id, instance_id, engagement_id, task_id, action, proposed_payload, approver_kind, state, decided_at,
                       auto_decision, deploy_consent_id, requested_at, expires_at)
VALUES (pg_temp.sid('demo:approval:bolt-spend'), pg_temp.sid('demo:inst:bolt-1'), pg_temp.sid('demo:eng:acme-1'),
        pg_temp.sid('demo:task:bolt-1'), 'spend.external', '{"what": "CI minutes top-up", "amount": "USD 20"}', 'buyer',
        'pending', NULL, NULL, NULL, '2026-11-04 10:00Z', '2026-11-05 10:00Z'),
       (pg_temp.sid('demo:approval:bolt-issue'), pg_temp.sid('demo:inst:bolt-2'), pg_temp.sid('demo:eng:acme-2'), NULL,
        'issue.create', '{"title": "Flaky test in checkout"}', 'buyer', 'approved', '2026-11-03 11:00Z',
        'trusted_action_kind', NULL, '2026-11-03 11:00Z', '2026-11-04 11:00Z'),
       (pg_temp.sid('demo:approval:bolt-deploy'), pg_temp.sid('demo:inst:bolt-3'), pg_temp.sid('demo:eng:acme-3'), NULL,
        'deploy.production', '{"env": "production", "sha": "abc1234"}', 'buyer', 'approved', '2026-11-03 15:00Z',
        'deploy_consent', pg_temp.sid('demo:consent:acme-3'), '2026-11-03 15:00Z', '2026-11-04 15:00Z'),
       (pg_temp.sid('demo:approval:eider-post'), pg_temp.sid('demo:inst:eider'), pg_temp.sid('demo:eng:globex-1'),
        pg_temp.sid('demo:task:eider-1'), 'message.post', '{"text": "Rate limiter is ready for review"}', 'operator',
        'pending', NULL, NULL, NULL, '2026-11-04 16:00Z', '2026-11-05 16:00Z')
ON CONFLICT (id) DO NOTHING;
INSERT INTO needs_a_look_items (id, provider_id, kind, dedupe_key, engagement_id, org_id, team_id, instance_id, task_id,
                                approval_id, owner_operator_person_id, priority, severity, title, raised_at, last_seen_at)
VALUES (pg_temp.sid('demo:nal:eider-post'), pg_temp.sid('provider:sample-agency'), 'approval', 'approval:demo-eider-post',
        pg_temp.sid('demo:eng:globex-1'), pg_temp.sid('demo:org:globex'), pg_temp.sid('team:jigsaw-squad'),
        pg_temp.sid('demo:inst:eider'), pg_temp.sid('demo:task:eider-1'), pg_temp.sid('demo:approval:eider-post'),
        pg_temp.sid('person:rhea-s'), 'P1', 'warn', 'Approve a message to the client', '2026-11-04 16:00Z', '2026-11-04 16:00Z')
ON CONFLICT (id) DO NOTHING;

-- ---------------------------------------------------------------------------------------------------
-- Money: pools (purchases in), the trial, consumption, usage reports and statements, payouts — and the ledger

INSERT INTO entitlement_pools (id, org_id, provider_id, kind, status, engagement_id, subject, minutes_total, minutes_remaining,
                               minutes_refunded, valid_from, valid_until, ever_now_slot_id, ever_now_pool_id,
                               ever_now_profile_link_id, gross_minor, channel_fee_minor, net_minor, discount_bps,
                               purchased_at, first_purchase)
VALUES (pg_temp.sid('demo:pool:globex-1'), pg_temp.sid('demo:org:globex'), pg_temp.sid('provider:sample-agency'), 'ever_now_slot',
        'active', pg_temp.sid('demo:eng:globex-1'), jsonb_build_object('team', pg_temp.sid('team:jigsaw-squad')), 1200, 744, 0,
        '2026-11-02 09:00Z', '2026-12-02 09:00Z', 'cn-slot-globex-1', 'cn-pool-globex-1', pg_temp.sid('demo:link:jigsaw-squad'),
        170000, 17000, 153000, 0, '2026-11-01 15:00Z', true),
       (pg_temp.sid('demo:pool:acme-1'), pg_temp.sid('demo:org:acme'), pg_temp.sid('demo:provider'), 'ever_now_slot',
        'active', pg_temp.sid('demo:eng:acme-1'), jsonb_build_object('agent_profile', pg_temp.sid('demo:agent:bolt')), 600, 228,
        300, '2026-11-02 08:00Z', '2026-12-02 08:00Z', 'cn-slot-acme-1', 'cn-pool-acme-1', pg_temp.sid('demo:link:bolt'),
        19000, 1900, 17100, 0, '2026-11-01 16:00Z', true)
ON CONFLICT (id) DO NOTHING;
INSERT INTO entitlement_pools (id, org_id, provider_id, kind, status, engagement_id, subject, minutes_total, minutes_remaining,
                               valid_from, valid_until)
VALUES (pg_temp.sid('demo:pool:acme-2'), pg_temp.sid('demo:org:acme'), pg_temp.sid('demo:provider'), 'direct', 'active',
        pg_temp.sid('demo:eng:acme-2'), '{}', NULL, NULL, '2026-11-02 08:00Z', NULL),
       (pg_temp.sid('demo:pool:acme-3'), pg_temp.sid('demo:org:acme'), pg_temp.sid('demo:provider'), 'direct', 'active',
        pg_temp.sid('demo:eng:acme-3'), '{}', NULL, NULL, '2026-11-02 08:00Z', NULL),
       (pg_temp.sid('demo:pool:acme-4'), pg_temp.sid('demo:org:acme'), pg_temp.sid('provider:sample-agency'), 'direct', 'active',
        pg_temp.sid('demo:eng:acme-4'), '{}', NULL, NULL, '2026-11-02 08:00Z', NULL),
       (pg_temp.sid('demo:pool:globex-trial'), pg_temp.sid('demo:org:globex'), pg_temp.sid('demo:provider'), 'trial', 'active',
        pg_temp.sid('demo:eng:globex-2'), jsonb_build_object('agent_profile', pg_temp.sid('demo:agent:ava')), 240, 240,
        '2026-11-02 09:00Z', '2026-12-02 09:00Z')
ON CONFLICT (id) DO NOTHING;

-- the trial: applied → approved → $9 paid on Ever Now → granted at the next free operator slot
INSERT INTO trial_applications (id, org_id, provider_id, agent_profile_id, team_id, path, ever_now_trial_ref, description,
                                company_key, email_domain, applicant_name, applicant_email, status, decided_by, decided_at,
                                fee_amount_minor, fee_paid_at, proposed_start_at)
VALUES (pg_temp.sid('demo:trial-app:globex'), pg_temp.sid('demo:org:globex'), pg_temp.sid('demo:provider'),
        pg_temp.sid('demo:agent:ava'), NULL, 'ever_now', 'cn-trial-app-globex',
        'We want the agent to add end-to-end tests to our onboarding flow.', 'globex.example.test', 'globex.example.test',
        'Gale Globex', 'owner@globex.example.test', 'approved', pg_temp.uid('owner@demo-agency.example.test'),
        '2026-11-01 14:00Z', 900, '2026-11-01 15:00Z', '2026-11-02 09:00Z'),
       (pg_temp.sid('demo:trial-app:acme-pending'), pg_temp.sid('demo:org:acme'), pg_temp.sid('provider:sample-agency'), NULL,
        pg_temp.sid('team:lattice-pod'), 'ever_now', 'cn-trial-app-acme', 'We want a team to build the first version of an internal tool.',
        'acme.example.test', 'acme.example.test', 'Avery Acme', 'owner@acme.example.test', 'applied', NULL, NULL, 900, NULL, NULL),
       (pg_temp.sid('demo:trial-app:initech-declined'), NULL, pg_temp.sid('demo:provider'), pg_temp.sid('demo:agent:bolt'),
        NULL, 'direct', NULL, 'Please run our whole QA department for free for a month, thanks.', 'initech.example.test',
        'initech.example.test', 'Pat Initech', 'prospect@initech.example.test', 'declined',
        pg_temp.uid('owner@demo-agency.example.test'), '2026-11-02 10:00Z', NULL, NULL, NULL)
ON CONFLICT (id) DO NOTHING;
INSERT INTO trial_grants (id, application_id, org_id, provider_id, pool_id, source, ever_now_slot_id, verification_fee_minor,
                          agent_profile_id, company_key, email_domain, scoped_task, starts_at, status, granted_at, expires_at)
VALUES (pg_temp.sid('demo:trial:globex'), pg_temp.sid('demo:trial-app:globex'), pg_temp.sid('demo:org:globex'),
        pg_temp.sid('demo:provider'), pg_temp.sid('demo:pool:globex-trial'), 'ever_now_trial_slot', 'cn-trial-slot-globex', 900,
        pg_temp.sid('demo:agent:ava'), 'globex.example.test', 'globex.example.test', 'End-to-end tests for onboarding',
        '2026-11-02 09:00Z', 'active', '2026-11-01 15:00Z', '2026-12-02 09:00Z')
ON CONFLICT (id) DO NOTHING;
INSERT INTO slot_bookings (id, provider_id, org_id, engagement_id, trial_grant_id, kind, agent_profile_id, operator_slot_ids,
                           operator_person_id, starts_at, ends_at, ever_now_slot_id, state)
VALUES (pg_temp.sid('demo:booking:globex-trial'), pg_temp.sid('demo:provider'), pg_temp.sid('demo:org:globex'),
        pg_temp.sid('demo:eng:globex-2'), pg_temp.sid('demo:trial:globex'), 'trial', pg_temp.sid('demo:agent:ava'),
        ARRAY[pg_temp.sid('demo:slot:dana-o:2026110209')], pg_temp.sid('demo:person:dana-o'), '2026-11-02 09:00Z',
        '2026-11-02 13:00Z', 'cn-trial-slot-globex', 'started'),
       (pg_temp.sid('demo:booking:acme-instant'), pg_temp.sid('demo:provider'), pg_temp.sid('demo:org:acme'),
        pg_temp.sid('demo:eng:acme-1'), NULL, 'instant', pg_temp.sid('demo:agent:bolt'), '{}', NULL, '2026-11-02 08:00Z',
        NULL, 'cn-slot-acme-1', 'started')
ON CONFLICT (id) DO NOTHING;
UPDATE operator_slots SET state = 'booked'
 WHERE id = pg_temp.sid('demo:slot:dana-o:2026110209') AND state <> 'booked';

-- a week of metering (2026-11-02 … 06). GLOBEX-01 ("Billed as a team"): Eider works 09:00–10:00 and Lantern
-- 09:30–10:30, so the team's day is the UNION, 90 minutes, not the 120-minute sum. ACME-01's automated agent works
-- 13:00–14:12 on Monday (72 minutes).
INSERT INTO meter_events (event_id, instance_id, boot_id, seq, kind, state, prev_state, reason, occurred_at, mono_ms,
                          effective_at, release, runtime, received_at)
SELECT 'demo-' || m.inst || '-' || to_char(d, 'YYYYMMDD') || '-' || m.n, pg_temp.sid('demo:inst:' || m.inst),
       pg_temp.sid('demo:boot:' || m.inst), (extract(day FROM d)::int * 10) + m.n, 'state_change', m.st::instance_state,
       m.prev::instance_state, m.reason::meter_reason, d + m.at, (extract(day FROM d)::bigint * 86400000) + m.n,
       d + m.at, '1.0.0', 'claude-code', d + m.at
FROM generate_series(timestamptz '2026-11-02 00:00Z', timestamptz '2026-11-06 00:00Z', interval '1 day') AS d
CROSS JOIN (VALUES ('eider', 1, 'working', 'ready', 'task_started', interval '9 hours'),
                   ('eider', 2, 'waiting', 'working', 'operator_review', interval '10 hours'),
                   ('lantern', 1, 'working', 'ready', 'task_started', interval '9 hours 30 minutes'),
                   ('lantern', 2, 'waiting', 'working', 'operator_review', interval '10 hours 30 minutes'))
       AS m(inst, n, st, prev, reason, at)
ON CONFLICT (event_id) DO NOTHING;
INSERT INTO working_intervals (instance_id, started_at, ended_at, boot_id, close_reason)
SELECT pg_temp.sid('demo:inst:' || w.inst), d + w.s, d + w.e, pg_temp.sid('demo:boot:' || w.inst), 'operator_review'
FROM generate_series(timestamptz '2026-11-02 00:00Z', timestamptz '2026-11-06 00:00Z', interval '1 day') AS d
CROSS JOIN (VALUES ('eider', interval '9 hours', interval '10 hours'),
                   ('lantern', interval '9 hours 30 minutes', interval '10 hours 30 minutes')) AS w(inst, s, e)
WHERE NOT EXISTS (SELECT 1 FROM working_intervals x WHERE x.instance_id = pg_temp.sid('demo:inst:' || w.inst)
                    AND x.started_at = d + w.s);
INSERT INTO working_intervals (instance_id, started_at, ended_at, boot_id, close_reason)
SELECT pg_temp.sid('demo:inst:bolt-1'), '2026-11-02 13:00Z', '2026-11-02 14:12Z', pg_temp.sid('demo:boot:bolt-1'), 'task_done'
WHERE NOT EXISTS (SELECT 1 FROM working_intervals x WHERE x.instance_id = pg_temp.sid('demo:inst:bolt-1'));

-- billable minutes per UTC hour (6-minute increments, nearest, per instance per day; cumulative per day)
INSERT INTO billable_minutes (instance_id, org_id, provider_id, billed_via, team_member_id, hour_bucket, billing_day, version,
                              working_seconds, cumulative_seconds, billable_minutes, status, computed_at)
SELECT pg_temp.sid('demo:inst:' || b.inst), b.org, b.prov, b.via, b.tm, d + b.h, d::date, 1, b.ws, b.cum, b.bm,
       CASE WHEN d < timestamptz '2026-11-06 00:00Z' THEN 'closed' ELSE 'provisional' END, d + interval '1 day 2 hours'
FROM generate_series(timestamptz '2026-11-02 00:00Z', timestamptz '2026-11-06 00:00Z', interval '1 day') AS d
CROSS JOIN (VALUES ('eider', pg_temp.sid('demo:org:globex'), pg_temp.sid('provider:sample-agency'), 'team',
                    pg_temp.sid('team-member:jigsaw-squad:eider-dune'), interval '9 hours', 3600, 3600, 60),
                   ('lantern', pg_temp.sid('demo:org:globex'), pg_temp.sid('provider:sample-agency'), 'team',
                    pg_temp.sid('team-member:jigsaw-squad:lantern-quail'), interval '9 hours', 1800, 1800, 30),
                   ('lantern', pg_temp.sid('demo:org:globex'), pg_temp.sid('provider:sample-agency'), 'team',
                    pg_temp.sid('team-member:jigsaw-squad:lantern-quail'), interval '10 hours', 1800, 3600, 30))
       AS b(inst, org, prov, via, tm, h, ws, cum, bm)
ON CONFLICT DO NOTHING;
INSERT INTO billable_minutes (instance_id, org_id, provider_id, billed_via, hour_bucket, billing_day, version, working_seconds,
                              cumulative_seconds, billable_minutes, status, computed_at)
VALUES (pg_temp.sid('demo:inst:bolt-1'), pg_temp.sid('demo:org:acme'), pg_temp.sid('demo:provider'), 'self',
        '2026-11-02 13:00Z', '2026-11-02', 1, 3600, 3600, 60, 'closed', '2026-11-03 02:00Z'),
       (pg_temp.sid('demo:inst:bolt-1'), pg_temp.sid('demo:org:acme'), pg_temp.sid('demo:provider'), 'self',
        '2026-11-02 14:00Z', '2026-11-02', 1, 720, 4320, 12, 'closed', '2026-11-03 02:00Z')
ON CONFLICT DO NOTHING;
INSERT INTO team_hour_buckets (engagement_id, team_id, org_id, provider_id, hour_bucket, billing_day, version, union_seconds,
                               cumulative_union_seconds, billable_minutes, member_minutes, status, computed_at)
SELECT pg_temp.sid('demo:eng:globex-1'), pg_temp.sid('team:jigsaw-squad'), pg_temp.sid('demo:org:globex'),
       pg_temp.sid('provider:sample-agency'), d + t.h, d::date, 1, t.us, t.cum, t.bm,
       jsonb_build_object(pg_temp.sid('demo:inst:eider')::text, t.eider, pg_temp.sid('demo:inst:lantern')::text, t.lantern),
       CASE WHEN d < timestamptz '2026-11-06 00:00Z' THEN 'closed' ELSE 'provisional' END, d + interval '1 day 2 hours'
FROM generate_series(timestamptz '2026-11-02 00:00Z', timestamptz '2026-11-06 00:00Z', interval '1 day') AS d
CROSS JOIN (VALUES (interval '9 hours', 3600, 3600, 60, 60, 30), (interval '10 hours', 1800, 5400, 30, 0, 30))
       AS t(h, us, cum, bm, eider, lantern)
ON CONFLICT (engagement_id, hour_bucket, version) DO NOTHING;
INSERT INTO billing_days (instance_id, team_engagement_id, org_id, provider_id, billing_day, status, working_seconds,
                          total_minutes, closed_at)
SELECT pg_temp.sid('demo:inst:' || x.inst), NULL, pg_temp.sid('demo:org:globex'), pg_temp.sid('provider:sample-agency'), d::date,
       CASE WHEN d < timestamptz '2026-11-06 00:00Z' THEN 'closed'::billing_day_status ELSE 'open' END, x.ws, x.mins,
       CASE WHEN d < timestamptz '2026-11-06 00:00Z' THEN d + interval '1 day 2 hours' END
FROM generate_series(timestamptz '2026-11-02 00:00Z', timestamptz '2026-11-06 00:00Z', interval '1 day') AS d
CROSS JOIN (VALUES ('eider', 3600, 60), ('lantern', 3600, 60)) AS x(inst, ws, mins)
ON CONFLICT DO NOTHING;

-- usage reports to Ever Now: finals for Mon–Thu (acked Mon–Wed), Friday provisional, and a late-event
-- adjustment for Tuesday (version 2: 96 minutes, previous 90)
INSERT INTO usage_reports (id, org_id, provider_id, engagement_id, billing_day, status, version, previous_minutes, unit, minutes,
                           drawn_from, work_summary, idempotency_key, delivery_state, sent_at, acked_at, ever_now_report_id)
SELECT pg_temp.sid('demo:usage:globex-1:' || d::date || ':v1'), pg_temp.sid('demo:org:globex'), pg_temp.sid('provider:sample-agency'),
       pg_temp.sid('demo:eng:globex-1'), d::date,
       CASE WHEN d < timestamptz '2026-11-06 00:00Z' THEN 'final' ELSE 'provisional' END, 1, 0, 'team_minutes',
       90, jsonb_build_array(jsonb_build_object('slot_id', 'cn-slot-globex-1', 'minutes', 90)),
       '1 task, 1 commit', 'ops-usage:' || pg_temp.sid('demo:eng:globex-1') || ':' || d::date ||
         CASE WHEN d < timestamptz '2026-11-06 00:00Z' THEN ':v1' ELSE ':p1' END,
       CASE WHEN d < timestamptz '2026-11-05 00:00Z' THEN 'acked' ELSE 'sent' END, d + interval '1 day 2 hours 15 minutes',
       CASE WHEN d < timestamptz '2026-11-05 00:00Z' THEN d + interval '1 day 2 hours 16 minutes' END,
       'cn-report-' || to_char(d, 'YYYYMMDD')
FROM generate_series(timestamptz '2026-11-02 00:00Z', timestamptz '2026-11-06 00:00Z', interval '1 day') AS d
ON CONFLICT (id) DO NOTHING;
INSERT INTO usage_reports (id, org_id, provider_id, engagement_id, billing_day, status, version, previous_minutes, unit, minutes,
                           drawn_from, work_summary, idempotency_key, delivery_state, sent_at, acked_at, ever_now_report_id)
VALUES (pg_temp.sid('demo:usage:globex-1:2026-11-03:v2'), pg_temp.sid('demo:org:globex'), pg_temp.sid('provider:sample-agency'),
        pg_temp.sid('demo:eng:globex-1'), '2026-11-03', 'final', 2, 90, 'team_minutes', 96,
        '[{"slot_id": "cn-slot-globex-1", "minutes": 6}]', 'late event', 'ops-usage:' || pg_temp.sid('demo:eng:globex-1') ||
        ':2026-11-03:v2', 'acked', '2026-11-05 03:00Z', '2026-11-05 03:01Z', 'cn-report-20261103-v2'),
       (pg_temp.sid('demo:usage:acme-1:2026-11-02:v1'), pg_temp.sid('demo:org:acme'), pg_temp.sid('demo:provider'),
        pg_temp.sid('demo:eng:acme-1'), '2026-11-02', 'final', 1, 0, 'instance_minutes', 72,
        '[{"slot_id": "cn-slot-acme-1", "minutes": 72}]', '1 task, 1 PR', 'ops-usage:' || pg_temp.sid('demo:eng:acme-1') ||
        ':2026-11-02:v1', 'acked', '2026-11-03 02:15Z', '2026-11-03 02:16Z', 'cn-report-acme-20261102')
ON CONFLICT (id) DO NOTHING;
INSERT INTO billing_days (instance_id, team_engagement_id, org_id, provider_id, billing_day, status, working_seconds,
                          total_minutes, closed_at, reported_in)
SELECT NULL, pg_temp.sid('demo:eng:globex-1'), pg_temp.sid('demo:org:globex'), pg_temp.sid('provider:sample-agency'), d::date,
       CASE WHEN d < timestamptz '2026-11-05 00:00Z' THEN 'reported'::billing_day_status
            WHEN d < timestamptz '2026-11-06 00:00Z' THEN 'closed' ELSE 'open' END,
       5400, 90, CASE WHEN d < timestamptz '2026-11-06 00:00Z' THEN d + interval '1 day 2 hours' END,
       CASE WHEN d < timestamptz '2026-11-05 00:00Z' THEN pg_temp.sid('demo:usage:globex-1:' || d::date || ':v1') END
FROM generate_series(timestamptz '2026-11-02 00:00Z', timestamptz '2026-11-06 00:00Z', interval '1 day') AS d
ON CONFLICT DO NOTHING;
INSERT INTO billing_days (instance_id, org_id, provider_id, billing_day, status, working_seconds, total_minutes, closed_at,
                          reported_in)
VALUES (pg_temp.sid('demo:inst:bolt-1'), pg_temp.sid('demo:org:acme'), pg_temp.sid('demo:provider'), '2026-11-02', 'reported',
        4320, 72, '2026-11-03 02:00Z', pg_temp.sid('demo:usage:acme-1:2026-11-02:v1'))
ON CONFLICT DO NOTHING;

-- consumption of the Ever Now pools (billing §5.2: value by cumulative apportionment of the pool's gross)
INSERT INTO pool_consumptions (org_id, provider_id, team_engagement_id, hour_bucket, billing_day, day_version, pool_id, minutes,
                               amount_minor, status, reason, ledger_reference)
SELECT pg_temp.sid('demo:org:globex'), pg_temp.sid('provider:sample-agency'), pg_temp.sid('demo:eng:globex-1'), d + c.h, d::date, 1,
       pg_temp.sid('demo:pool:globex-1'), c.m, c.m * 170000 / 1200,
       CASE WHEN d < timestamptz '2026-11-06 00:00Z' THEN 'posted' ELSE 'provisional' END, 'allocated',
       CASE WHEN d < timestamptz '2026-11-06 00:00Z' THEN 'tday:' || pg_temp.sid('demo:eng:globex-1') || ':' || d::date || ':v1' END
FROM generate_series(timestamptz '2026-11-02 00:00Z', timestamptz '2026-11-06 00:00Z', interval '1 day') AS d
CROSS JOIN (VALUES (interval '9 hours', 60), (interval '10 hours', 30)) AS c(h, m)
ON CONFLICT DO NOTHING;
INSERT INTO pool_consumptions (org_id, provider_id, team_engagement_id, hour_bucket, billing_day, day_version, pool_id, minutes,
                               amount_minor, status, reason, ledger_reference)
VALUES (pg_temp.sid('demo:org:globex'), pg_temp.sid('provider:sample-agency'), pg_temp.sid('demo:eng:globex-1'),
        '2026-11-03 10:00Z', '2026-11-03', 2, pg_temp.sid('demo:pool:globex-1'), 6, 850, 'posted', 'adjustment',
        'tday:' || pg_temp.sid('demo:eng:globex-1') || ':2026-11-03:v2')
ON CONFLICT DO NOTHING;
INSERT INTO pool_consumptions (org_id, provider_id, instance_id, hour_bucket, billing_day, day_version, pool_id, minutes,
                               amount_minor, status, reason, ledger_reference)
VALUES (pg_temp.sid('demo:org:acme'), pg_temp.sid('demo:provider'), pg_temp.sid('demo:inst:bolt-1'), '2026-11-02 13:00Z',
        '2026-11-02', 1, pg_temp.sid('demo:pool:acme-1'), 60, 1900, 'posted', 'allocated',
        'day:' || pg_temp.sid('demo:inst:bolt-1') || ':2026-11-02:v1'),
       (pg_temp.sid('demo:org:acme'), pg_temp.sid('demo:provider'), pg_temp.sid('demo:inst:bolt-1'), '2026-11-02 14:00Z',
        '2026-11-02', 1, pg_temp.sid('demo:pool:acme-1'), 12, 380, 'posted', 'allocated',
        'day:' || pg_temp.sid('demo:inst:bolt-1') || ':2026-11-02:v1')
ON CONFLICT DO NOTHING;

-- the human-only direct engagement: Rhea S.'s approved time (no money in Ever Ops)
INSERT INTO human_time_entries (id, engagement_id, person_id, kind, started_at, ended_at, description, source, billing,
                                approved_by_user_id, approved_at, status)
VALUES (pg_temp.sid('demo:hte:acme-4:1'), pg_temp.sid('demo:eng:acme-4'), pg_temp.sid('person:rhea-s'), 'human_engagement',
        '2026-11-03 08:00Z', '2026-11-03 10:00Z', 'Architecture review', 'portal_timer', 'pool',
        pg_temp.uid('owner@acme.example.test'), '2026-11-04 09:00Z', 'approved'),
       (pg_temp.sid('demo:hte:globex-1:lead'), pg_temp.sid('demo:eng:globex-1'), pg_temp.sid('person:rhea-s'), 'team_lead',
        '2026-11-02 11:00Z', '2026-11-02 11:30Z', 'Kick-off with the client', 'portal_timer', 'pool', NULL, NULL, 'pending')
ON CONFLICT (id) DO NOTHING;

-- the weekly usage statement (hours, not an invoice; billing §10.4)
INSERT INTO usage_statements (id, org_id, provider_id, week_start, totals, issued_at)
VALUES (pg_temp.sid('demo:statement:globex:2026-11-02'), pg_temp.sid('demo:org:globex'), pg_temp.sid('provider:sample-agency'),
        '2026-11-02', jsonb_build_object('hours_by_channel', jsonb_build_object('ever_now', 7.6),
          'balances', jsonb_build_array(jsonb_build_object('slot_id', 'cn-slot-globex-1', 'remaining_min', 744,
            'expires_at', '2026-12-02T09:00:00Z')), 'buy_more_url', 'https://now.ever.co/@jigsaw-squad'),
        '2026-11-09 06:00Z')
ON CONFLICT (org_id, provider_id, week_start) DO NOTHING;
INSERT INTO usage_statement_lines (statement_id, position, line_kind, engagement_id, team_id, billing_day, description,
                                   quantity_tenths, drawn_from, value_minor)
SELECT pg_temp.sid('demo:statement:globex:2026-11-02'), row_number() OVER (ORDER BY d)::int, 'team_day',
       pg_temp.sid('demo:eng:globex-1'), pg_temp.sid('team:jigsaw-squad'), d::date, 'Jigsaw Squad — team hours', 15,
       'cn-slot-globex-1', 12750
FROM generate_series(timestamptz '2026-11-02 00:00Z', timestamptz '2026-11-05 00:00Z', interval '1 day') AS d
ON CONFLICT (statement_id, position) DO NOTHING;

-- Ever One usage at cost for November (only the signed CostStatement lines are booked)
INSERT INTO platform_usage_charges (provider_id, instance_id, usage_kind, period_start, period_end, cost_minor, source_ref)
SELECT pg_temp.sid('demo:provider'), pg_temp.sid('demo:inst:' || c.inst), c.kind, '2026-11-01 00:00Z', '2026-12-01 00:00Z',
       c.cost, 'demo-cost-statement-2026-11:' || c.inst || ':' || c.kind
FROM (VALUES ('bolt-1','machine',1200), ('bolt-1','inference',834), ('ava-trial','machine',300), ('ava-trial','storage',134))
       AS c(inst, kind, cost)
ON CONFLICT (source_ref) DO NOTHING;

INSERT INTO provider_payout_accounts (id, provider_id, rail, stripe_account_id, bank_details_ref, status, is_default)
VALUES (pg_temp.sid('demo:payout-acct:sample-agency'), pg_temp.sid('provider:sample-agency'), 'stripe_connect', 'acct_demo_sampleagency',
        NULL, 'verified', true),
       (pg_temp.sid('demo:payout-acct:demo'), pg_temp.sid('demo:provider'), 'bank', NULL, 'kv/ever-ops/dev/bank/demo-agency',
        'pending', true)
ON CONFLICT (id) DO NOTHING;

-- Ever Now's payouts to Ever Ops (seller of record): Sample Agency's workspace (four accepted day reports) and the demo agency's
-- (the trial's $9, passed through in full)
INSERT INTO ever_now_payout_import (id, ever_now_payout_id, workspace_ref, amount_minor, paid_at, raw, matched_minor,
                                    ledger_reference, imported_at)
VALUES (pg_temp.sid('demo:cn-payout:sample-agency'), 'cn-po-sample-agency-1', 'ws-sample-agency', 45900, '2026-11-07 06:00Z',
        '{"demo": true}', 45900, 'ever_po:cn-po-sample-agency-1', '2026-11-07 06:05Z'),
       (pg_temp.sid('demo:cn-payout:demo'), 'cn-po-demo-agency-1', 'ws-demo-agency', 900, '2026-11-07 06:00Z',
        '{"demo": true}', 900, 'ever_po:cn-po-demo-agency-1', '2026-11-07 06:05Z')
ON CONFLICT (ever_now_payout_id) DO NOTHING;
INSERT INTO ever_now_payout_lines (payout_import_id, slot_id, provider_id, line_kind, report_id, minutes, amount_minor)
SELECT pg_temp.sid('demo:cn-payout:sample-agency'), 'cn-slot-globex-1', pg_temp.sid('provider:sample-agency'), 'usage',
       'cn-report-' || to_char(d, 'YYYYMMDD'), 90, 11475
FROM generate_series(timestamptz '2026-11-02 00:00Z', timestamptz '2026-11-05 00:00Z', interval '1 day') AS d
ON CONFLICT DO NOTHING;
INSERT INTO ever_now_payout_lines (payout_import_id, slot_id, provider_id, line_kind, report_id, minutes, amount_minor)
VALUES (pg_temp.sid('demo:cn-payout:demo'), 'cn-trial-slot-globex', pg_temp.sid('demo:provider'), 'trial_fee', '', NULL, 900)
ON CONFLICT DO NOTHING;

-- The ledger (billing §6.3, v5). Every entry goes through ledger_post(): balanced, chained, idempotent on re-run.
DO $$
DECLARE
  et uuid := pg_temp.sid('provider:sample-agency');
  da uuid := pg_temp.sid('demo:provider');
  pool_g uuid := pg_temp.sid('demo:pool:globex-1');
  pool_a uuid := pg_temp.sid('demo:pool:acme-1');
  pool_t uuid := pg_temp.sid('demo:pool:globex-trial');
  team text := pg_temp.sid('team:jigsaw-squad')::text;
  eng text := pg_temp.sid('demo:eng:globex-1')::text;
  bolt text := pg_temp.sid('demo:inst:bolt-1')::text;
  d date;
  n int := 0;
  ref text;
BEGIN
  -- purchases in: minutes only (no money entry at import)
  PERFORM ledger_post('ever.import_min', 'ever:cn-slot-globex-1', 'ever-co',
    jsonb_build_array(pg_temp.mins('min:issued:ever', 1200), pg_temp.mins('min:pool:' || pool_g, -1200)),
    '2026-11-01 15:00Z', NULL, et, pool_g, 'ever_now_slot', NULL, pg_temp.ulid(1));
  PERFORM ledger_post('ever.import_min', 'ever:cn-slot-acme-1', 'ever-co',
    jsonb_build_array(pg_temp.mins('min:issued:ever', 600), pg_temp.mins('min:pool:' || pool_a, -600)),
    '2026-11-01 16:00Z', NULL, da, pool_a, 'ever_now_slot', NULL, pg_temp.ulid(2));
  -- the trial: 240 free minutes, and the $9 straight to the provider (no fee, no split, no holdback)
  PERFORM ledger_post('trial.grant', 'trial:' || pg_temp.sid('demo:trial:globex'), 'ever-co',
    jsonb_build_array(pg_temp.mins('min:issued:trial', 240), pg_temp.mins('min:pool:' || pool_t, -240)),
    '2026-11-01 15:00Z', NULL, da, pool_t, 'trial', NULL, pg_temp.ulid(3));
  PERFORM ledger_post('trial.verification_fee', 'trialfee:cn-trial-slot-globex', 'ever-co',
    jsonb_build_array(pg_temp.usd('asset:recv:ever', 'asset', 900), pg_temp.usd('provider:payable:' || da, 'liability', -900)),
    '2026-11-01 15:00Z', NULL, da, NULL, NULL, NULL, pg_temp.ulid(4));
  n := 10;
  -- GLOBEX-01 day close Mon–Thu: 90 team-minutes a day = $127.50 gross, Ever Now's $12.75 passed through, 10 % holdback
  FOR d IN SELECT generate_series(date '2026-11-02', date '2026-11-05', interval '1 day')::date LOOP
    ref := 'tday:' || eng || ':' || d || ':v1';
    PERFORM ledger_post('team.consume', ref, 'ever-co',
      jsonb_build_array(pg_temp.mins('min:pool:' || pool_g, 90), pg_temp.mins('min:delivered:team:' || team, -90)),
      d + time '02:00' + interval '1 day', NULL, et, pool_g, 'ever_now_slot', NULL, pg_temp.ulid(n + 1));
    PERFORM ledger_post('team.recognize', ref, 'ever-co',
      jsonb_build_array(pg_temp.usd('asset:recv:ever', 'asset', 11475), pg_temp.usd('exp:channel_fee:ever', 'expense', 1275),
                        pg_temp.usd('rev:provider_services:' || et || ':team:' || team, 'revenue', -12750)),
      d + time '02:00' + interval '1 day', NULL, et, pool_g, 'ever_now_slot', NULL, pg_temp.ulid(n + 2));
    PERFORM ledger_post('usage.split', ref || ':split', 'ever-co',
      jsonb_build_array(pg_temp.usd('rev:provider_services:' || et || ':team:' || team, 'revenue', 12750),
                        pg_temp.usd('exp:channel_fee:ever', 'expense', -1275),
                        pg_temp.usd('provider:payable:' || et, 'liability', -11475)),
      d + time '02:00' + interval '1 day', NULL, et, pool_g, 'ever_now_slot', NULL, pg_temp.ulid(n + 3));
    PERFORM ledger_post('holdback.withhold', ref || ':hb', 'ever-co',
      jsonb_build_array(pg_temp.usd('provider:payable:' || et, 'liability', 1148),
                        pg_temp.usd('provider:holdback:' || et, 'liability', -1148)),
      d + time '02:00' + interval '1 day', NULL, et, NULL, NULL, NULL, pg_temp.ulid(n + 4));
    n := n + 10;
  END LOOP;
  -- the late event on Tuesday (usage report version 2): +6 team-minutes, the same split shares (billing §4.10, §6.3)
  ref := 'tday:' || eng || ':2026-11-03:v2';
  PERFORM ledger_post('usage.adjust_min', ref, 'ever-co',
    jsonb_build_array(pg_temp.mins('min:pool:' || pool_g, 6), pg_temp.mins('min:delivered:team:' || team, -6)),
    '2026-11-05 03:00Z', NULL, et, pool_g, 'ever_now_slot', NULL, pg_temp.ulid(91));
  PERFORM ledger_post('usage.adjust', ref, 'ever-co',
    jsonb_build_array(pg_temp.usd('asset:recv:ever', 'asset', 765), pg_temp.usd('exp:channel_fee:ever', 'expense', 85),
                      pg_temp.usd('rev:provider_services:' || et || ':team:' || team, 'revenue', -850)),
    '2026-11-05 03:00Z', NULL, et, pool_g, 'ever_now_slot', NULL, pg_temp.ulid(92));
  PERFORM ledger_post('usage.split', ref || ':split', 'ever-co',
    jsonb_build_array(pg_temp.usd('rev:provider_services:' || et || ':team:' || team, 'revenue', 850),
                      pg_temp.usd('exp:channel_fee:ever', 'expense', -85),
                      pg_temp.usd('provider:payable:' || et, 'liability', -765)),
    '2026-11-05 03:00Z', NULL, et, pool_g, 'ever_now_slot', NULL, pg_temp.ulid(93));
  PERFORM ledger_post('holdback.withhold', ref || ':hb', 'ever-co',
    jsonb_build_array(pg_temp.usd('provider:payable:' || et, 'liability', 77),
                      pg_temp.usd('provider:holdback:' || et, 'liability', -77)),
    '2026-11-05 03:00Z', NULL, et, NULL, NULL, NULL, pg_temp.ulid(94));
  -- ACME-01 Monday close: 72 minutes of a $190 / 10 h purchase = $22.80 gross, $2.28 fee share
  ref := 'day:' || bolt || ':2026-11-02:v1';
  PERFORM ledger_post('usage.consume', ref, 'ever-co',
    jsonb_build_array(pg_temp.mins('min:pool:' || pool_a, 72), pg_temp.mins('min:delivered:engineer', -72)),
    '2026-11-03 02:00Z', NULL, da, pool_a, 'ever_now_slot', NULL, pg_temp.ulid(101));
  PERFORM ledger_post('usage.recognize', ref, 'ever-co',
    jsonb_build_array(pg_temp.usd('asset:recv:ever', 'asset', 2052), pg_temp.usd('exp:channel_fee:ever', 'expense', 228),
                      pg_temp.usd('rev:provider_services:' || da || ':agent:engineer', 'revenue', -2280)),
    '2026-11-03 02:00Z', NULL, da, pool_a, 'ever_now_slot', NULL, pg_temp.ulid(102));
  PERFORM ledger_post('usage.split', ref || ':split', 'ever-co',
    jsonb_build_array(pg_temp.usd('rev:provider_services:' || da || ':agent:engineer', 'revenue', 2280),
                      pg_temp.usd('exp:channel_fee:ever', 'expense', -228),
                      pg_temp.usd('provider:payable:' || da, 'liability', -2052)),
    '2026-11-03 02:00Z', NULL, da, pool_a, 'ever_now_slot', NULL, pg_temp.ulid(103));
  PERFORM ledger_post('holdback.withhold', ref || ':hb', 'ever-co',
    jsonb_build_array(pg_temp.usd('provider:payable:' || da, 'liability', 205),
                      pg_temp.usd('provider:holdback:' || da, 'liability', -205)),
    '2026-11-03 02:00Z', NULL, da, NULL, NULL, NULL, pg_temp.ulid(104));
  -- money-back of unused minutes on ACME's first block (executed in Ever Now; minutes only here, §8.3)
  PERFORM ledger_post('ever.refund_min', 'ever_rf:cn-refund-acme-1', 'ever-co',
    jsonb_build_array(pg_temp.mins('min:pool:' || pool_a, 300), pg_temp.mins('min:refunded', -300)),
    '2026-11-05 12:00Z', NULL, da, pool_a, 'ever_now_slot', NULL, pg_temp.ulid(105));
  -- Ever Now's payouts to Ever Ops (rail ever_now)
  PERFORM ledger_post('ever.payout', 'ever_po:cn-po-sample-agency-1', 'ever-co',
    jsonb_build_array(pg_temp.usd('rail:funds', 'asset', 45900), pg_temp.usd('asset:recv:ever', 'asset', -45900)),
    '2026-11-07 06:05Z', 'ever_now', NULL, NULL, NULL, NULL, pg_temp.ulid(106));
  PERFORM ledger_post('ever.payout', 'ever_po:cn-po-demo-agency-1', 'ever-co',
    jsonb_build_array(pg_temp.usd('rail:funds', 'asset', 900), pg_temp.usd('asset:recv:ever', 'asset', -900)),
    '2026-11-07 06:05Z', 'ever_now', NULL, NULL, NULL, NULL, pg_temp.ulid(107));
  -- Ever One usage recharged at cost to the demo agency (payable first, the rest a receivable)
  PERFORM ledger_post('usage.recharge', 'recharge:' || da || ':2026-11', 'ever-co',
    jsonb_build_array(pg_temp.usd('provider:payable:' || da, 'liability', 2468),
                      pg_temp.usd('rev:platform_usage:' || da, 'revenue', -2468),
                      pg_temp.usd('exp:ever_one_usage', 'expense', 2468), pg_temp.usd('liab:ever_one', 'liability', -2468)),
    '2026-11-30 23:00Z', NULL, da, NULL, NULL, NULL, pg_temp.ulid(108));
END $$;

-- Sample Agency's draft payout statement (numbers from the ledger above) and the demo agency's at-cost CMU invoice
INSERT INTO payout_statements (id, provider_id, payout_account_id, period, opening_payable_minor, gross_ever_now_minor,
                               channel_fees_minor, trial_fees_minor, ever_one_usage_minor, holdback_withheld_minor,
                               payout_minor, closing_payable_minor, sections, status)
VALUES (pg_temp.sid('demo:payout:sample-agency:2026-11'), pg_temp.sid('provider:sample-agency'),
        pg_temp.sid('demo:payout-acct:sample-agency'), '2026-11', 0, 51850, 5185, 0, 0, 4669, 0, 41996,
        '{"ever_now": [{"slot_id": "cn-slot-globex-1", "minutes": 366}], "direct": [{"engagement": "ACME-04", "hours": 2}]}',
        'draft')
ON CONFLICT (provider_id, period) DO NOTHING;
INSERT INTO provider_usage_invoices (id, provider_id, number, platform_entity, period_from, period_to, lines, subtotal_minor,
                                     tax_minor, total_minor, tax_note, issue_date, due_date)
VALUES (pg_temp.sid('demo:cmu:demo:2026-11'), pg_temp.sid('demo:provider'), 'CMU-2026-0001', 'ever-co', '2026-11-01',
        '2026-11-30', '[{"kind": "machine", "minor": 1500}, {"kind": "inference", "minor": 834}, {"kind": "storage", "minor": 134}]',
        2468, 0, 2468, 'Reverse charge — Art. 196 Directive 2006/112/EC', '2026-12-05', '2026-12-20')
ON CONFLICT (number) DO NOTHING;

INSERT INTO incidents (id, code, scope_kind, scope_ref, provider_id, started_at, ended_at, billable, cause, declared_by)
VALUES (pg_temp.sid('demo:incident:1'), 'INC-2026-0412', 'inference_vendor', 'anthropic', NULL, '2026-11-04 12:00Z',
        '2026-11-04 12:20Z', false, 'Upstream 5xx (demo)', 'staff')
ON CONFLICT (code) DO NOTHING;
INSERT INTO audit_events (org_id, provider_id, actor_kind, actor_id, action, target_kind, target_id, reason, at)
SELECT pg_temp.sid('demo:org:acme'), pg_temp.sid('demo:provider'), 'user', pg_temp.uid('owner@acme.example.test')::text,
       'engagement.gate_mode', 'engagement', pg_temp.sid('demo:eng:acme-3')::text, 'demo: switched to no_gate', '2026-11-02 08:00Z'
WHERE NOT EXISTS (SELECT 1 FROM audit_events WHERE target_id = pg_temp.sid('demo:eng:acme-3')::text);

-- ---------------------------------------------------------------------------------------------------
-- Operations data for a browser demo (console, customer app, admin): machines, transitions, attaches, notes,
-- schedules, support, on-call, costs, availability, leads, technology chips, caps, sync state, a listing push, an
-- application, FX, a reconciliation run, revisions, pins, adjustments, a dispute, Upwork hours

INSERT INTO machines (id, platform_machine_id, backend, backend_ref, region, server_type, image, isolation,
                      cost_minor_per_hour, state, last_event_at, created_at)
SELECT pg_temp.sid('demo:machine:' || m), 'co-m-' || m, 'hetzner', 'hz-' || m, 'fsn1', 'cpx31', 'ever-agent-base-2026.11',
       'sandbox', 2, 'running', '2026-11-02 08:00Z', '2026-11-02 07:55Z'
FROM unnest(ARRAY['bolt-1','eider','lantern','dapple','ava-trial']) AS m
ON CONFLICT (platform_machine_id) DO NOTHING;
UPDATE agent_instances i SET machine_id = pg_temp.sid('demo:machine:' || m)
FROM unnest(ARRAY['bolt-1','eider','lantern','dapple','ava-trial']) AS m
WHERE i.id = pg_temp.sid('demo:inst:' || m) AND i.machine_id IS NULL;

INSERT INTO instance_state_transitions (instance_id, from_state, to_state, reason, actor, at)
SELECT pg_temp.sid('demo:inst:' || m), 'ready', 'working', 'task_started', 'instance', '2026-11-02 09:00Z'
FROM unnest(ARRAY['bolt-1','eider','lantern','ava-trial']) AS m
WHERE NOT EXISTS (SELECT 1 FROM instance_state_transitions x WHERE x.instance_id = pg_temp.sid('demo:inst:' || m));
INSERT INTO sessions (id, instance_id, operator_person_id, kind, reason, started_at, ended_at, takeover)
VALUES (pg_temp.sid('demo:session:eider'), pg_temp.sid('demo:inst:eider'), pg_temp.sid('person:rhea-s'), 'web_terminal',
        'Review the rate limiter diff', '2026-11-03 10:00Z', '2026-11-03 10:20Z', false)
ON CONFLICT (id) DO NOTHING;

INSERT INTO report_schedules (engagement_id, send_at_local, timezone, channels)
VALUES (pg_temp.sid('demo:eng:globex-1'), '18:00', 'Europe/Berlin', '[{"kind": "slack", "target": "C-ENG"}]'),
       (pg_temp.sid('demo:eng:acme-1'), '17:30', 'America/New_York', '[{"kind": "email"}]')
ON CONFLICT (engagement_id) DO NOTHING;
INSERT INTO engagement_notes (id, engagement_id, author_user_id, body_md, pinned, created_at)
VALUES (pg_temp.sid('demo:note:globex-1'), pg_temp.sid('demo:eng:globex-1'), pg_temp.owner_user(),
        'Globex prefers small PRs and a daily summary in #eng.', true, '2026-11-02 12:00Z')
ON CONFLICT (id) DO NOTHING;
INSERT INTO support_requests (id, org_id, provider_id, engagement_id, kind, routed_to, message, created_by)
VALUES (pg_temp.sid('demo:support:acme'), pg_temp.sid('demo:org:acme'), pg_temp.sid('demo:provider'),
        pg_temp.sid('demo:eng:acme-1'), 'staff_change', 'provider', 'Could Bolt also cover the mobile repo?',
        pg_temp.uid('owner@acme.example.test'))
ON CONFLICT (id) DO NOTHING;
INSERT INTO oncall_shifts (id, provider_id, person_id, role, shift)
VALUES (pg_temp.sid('demo:oncall:demo'), pg_temp.sid('demo:provider'), pg_temp.sid('demo:person:dana-o'), 'primary',
        tstzrange('2026-11-02 00:00Z', '2026-11-09 00:00Z')),
       (pg_temp.sid('demo:oncall:sample-agency'), pg_temp.sid('provider:sample-agency'), pg_temp.sid('person:rhea-s'), 'primary',
        tstzrange('2026-11-02 00:00Z', '2026-11-09 00:00Z'))
ON CONFLICT (id) DO NOTHING;

INSERT INTO llm_usage_hourly (instance_id, provider_id, hour_bucket, model, vendor, requests, input_tokens, cache_read_tokens,
                              cache_write_tokens, output_tokens, cost_micro_usd)
SELECT pg_temp.sid('demo:inst:' || m), p, '2026-11-02 09:00Z', 'claude-sonnet', 'anthropic', 40, 120000, 300000, 20000, 15000,
       910000
FROM (VALUES ('eider', pg_temp.sid('provider:sample-agency')), ('lantern', pg_temp.sid('provider:sample-agency')),
             ('bolt-1', pg_temp.sid('demo:provider'))) AS v(m, p)
ON CONFLICT (instance_id, hour_bucket, model) DO NOTHING;
INSERT INTO operator_cost_rates (provider_id, person_id, valid_from, loaded_cost_minor_per_hour)
VALUES (pg_temp.sid('provider:sample-agency'), pg_temp.sid('person:rhea-s'), '2026-11-01 00:00Z', 4000),
       (pg_temp.sid('provider:sample-agency'), pg_temp.sid('person:musa-e'), '2026-11-01 00:00Z', 2500),
       (pg_temp.sid('demo:provider'), pg_temp.sid('demo:person:dana-o'), '2026-11-01 00:00Z', 2200)
ON CONFLICT (person_id, valid_from) DO NOTHING;
INSERT INTO availability (id, subject_kind, subject_id, available_from, hours_per_week, max_concurrent_instances, note)
VALUES (pg_temp.sid('demo:avail:ava'), 'agent', pg_temp.sid('demo:agent:ava'), '2026-11-01 00:00Z', 40, 3,
        'Operator ratio 1:3'),
       (pg_temp.sid('demo:avail:jigsaw-squad'), 'team', pg_temp.sid('team:jigsaw-squad'), '2026-11-01 00:00Z', 40, NULL, NULL)
ON CONFLICT (id) DO NOTHING;

INSERT INTO leads (id, provider_id, source, source_site, name, email, company, company_key, wants, description, consent,
                   email_verified_at, status)
VALUES (pg_temp.sid('demo:lead:initech'), pg_temp.sid('demo:provider'), 'agency_site', 'https://demo-agency.example.test',
        'Pat Initech', 'prospect@initech.example.test', 'Initech', 'initech.example.test', 'agents',
        'QA automation for our billing app', '{"terms_version": "2026.11", "privacy_version": "2026.11", "marketing": false}',
        '2026-11-02 10:00Z', 'contacted')
ON CONFLICT (id) DO NOTHING;

INSERT INTO tech_categories (id, slug, position_order, tr)
VALUES (pg_temp.sid('demo:techcat:back-end'), 'back-end-stack', 1, '{"en": {"title": "Back-end stack"}}'),
       (pg_temp.sid('demo:techcat:front-end'), 'front-end-stack', 2, '{"en": {"title": "Front-end stack"}}')
ON CONFLICT (slug) DO NOTHING;
INSERT INTO technologies (id, slug, tech_category_id, tr)
VALUES (pg_temp.sid('demo:tech:nestjs'), 'nestjs', pg_temp.sid('demo:techcat:back-end'), '{"en": {"title": "NestJS"}}'),
       (pg_temp.sid('demo:tech:postgresql'), 'postgresql', pg_temp.sid('demo:techcat:back-end'), '{"en": {"title": "PostgreSQL"}}'),
       (pg_temp.sid('demo:tech:typescript'), 'typescript', pg_temp.sid('demo:techcat:front-end'), '{"en": {"title": "TypeScript"}}'),
       (pg_temp.sid('demo:tech:playwright'), 'playwright', pg_temp.sid('demo:techcat:front-end'), '{"en": {"title": "Playwright"}}')
ON CONFLICT (slug) DO NOTHING;
INSERT INTO profile_technologies (subject_kind, subject_id, technology_id, position_order)
VALUES ('agent', pg_temp.sid('agent:eider-dune'), pg_temp.sid('demo:tech:nestjs'), 1),
       ('agent', pg_temp.sid('agent:eider-dune'), pg_temp.sid('demo:tech:postgresql'), 2),
       ('agent', pg_temp.sid('agent:lantern-quail'), pg_temp.sid('demo:tech:typescript'), 1),
       ('agent', pg_temp.sid('demo:agent:bolt'), pg_temp.sid('demo:tech:playwright'), 1)
ON CONFLICT (subject_kind, subject_id, technology_id) DO NOTHING;

INSERT INTO billing_caps (id, org_id, instance_id, period, max_minutes, source, created_by)
VALUES (pg_temp.sid('demo:cap:acme'), pg_temp.sid('demo:org:acme'), NULL, 'week', 1200, 'client',
        pg_temp.uid('owner@acme.example.test'))
ON CONFLICT (id) DO NOTHING;
INSERT INTO pool_pins (pool_id, instance_id, org_id, pinned_by)
VALUES (pg_temp.sid('demo:pool:acme-1'), pg_temp.sid('demo:inst:bolt-1'), pg_temp.sid('demo:org:acme'),
        pg_temp.uid('owner@acme.example.test'))
ON CONFLICT (pool_id, instance_id) DO NOTHING;
INSERT INTO external_hours (engagement_id, person_id, week_start, minutes)
VALUES (pg_temp.sid('demo:eng:acme-4'), pg_temp.sid('person:rhea-s'), '2026-11-02', 300)
ON CONFLICT (engagement_id, person_id, week_start, source) DO NOTHING;
INSERT INTO billing_adjustments (id, org_id, provider_id, borne_by, engagement_id, instance_id, billing_day, kind, minutes,
                                 reason_code, reason_text, status)
VALUES (pg_temp.sid('demo:adjustment:incident'), pg_temp.sid('demo:org:acme'), pg_temp.sid('demo:provider'), 'platform',
        pg_temp.sid('demo:eng:acme-1'), pg_temp.sid('demo:inst:bolt-1'), '2026-11-04', 'minutes_credit', 6, 'incident',
        'Upstream 5xx during INC-2026-0412 kept the agent idle.', 'applied')
ON CONFLICT (id) DO NOTHING;
INSERT INTO billing_disputes (id, org_id, provider_id, instance_id, billing_day, hour_bucket, minutes_disputed, statement,
                              status, operator_response, opened_by, opened_at)
VALUES (pg_temp.sid('demo:dispute:acme'), pg_temp.sid('demo:org:acme'), pg_temp.sid('demo:provider'),
        pg_temp.sid('demo:inst:bolt-1'), '2026-11-02', '2026-11-02 14:00Z', 6, 'Was the agent really working after 14:00?',
        'operator_responded', 'Yes: the diary shows the PR update at 14:09.', pg_temp.uid('owner@acme.example.test'),
        '2026-11-03 09:00Z')
ON CONFLICT (id) DO NOTHING;

INSERT INTO catalog_sync (id, subject_kind, subject_id, target, ever_now_profile_link_id, external_id, external_url, status,
                          last_synced_at)
VALUES (pg_temp.sid('demo:sync:ava'), 'agent', pg_temp.sid('demo:agent:ava'), 'ever_now', pg_temp.sid('demo:link:ava'),
        'acct-demo-ava', 'https://now.ever.co/@demo-ava', 'synced', '2026-11-01 12:00Z'),
       (pg_temp.sid('demo:sync:lee-h'), 'person', pg_temp.sid('demo:person:lee-h'), 'ever_now', pg_temp.sid('demo:link:lee-h'),
        NULL, NULL, 'error', '2026-11-01 12:00Z')
ON CONFLICT (subject_kind, subject_id, target) DO NOTHING;
INSERT INTO listing_push (id, provider_id, ever_now_profile_link_id, values, entered_by, entered_at, status, closed_at,
                          ever_now_response)
VALUES (pg_temp.sid('demo:push:ava'), pg_temp.sid('demo:provider'), pg_temp.sid('demo:link:ava'),
        '{"price_per_hour_minor": 2900, "blocks": [{"hours": 10, "discount_bps": 0}]}',
        pg_temp.uid('owner@demo-agency.example.test'), '2026-11-01 11:00Z', 'accepted', '2026-11-01 12:00Z',
        '{"listing_revision": "rev-1"}')
ON CONFLICT (id) DO NOTHING;
INSERT INTO provider_applications (id, agency_name, website_url, country, contact_name, work_email, team_size,
                                   what_they_sell, integrates_via, consent, email_verified_at, status)
VALUES (pg_temp.sid('demo:application:northwind'), 'Northwind Studio', 'https://northwind.example.test', 'PL',
        'Robin Northwind', 'robin@northwind.example.test', '11-50', '{agents,teams}', 'ever_now_and_direct',
        '{"terms_version": "2026.11"}', '2026-11-03 10:00Z', 'new')
ON CONFLICT (id) DO NOTHING;
INSERT INTO fx_rates (day, base, quote, rate)
VALUES ('2026-11-02', 'USD', 'EUR', 0.92310000)
ON CONFLICT (day, base, quote) DO NOTHING;
INSERT INTO reconciliation_runs (check_code, run_at, period_from, period_to, ok, mismatches)
SELECT c, '2026-11-07 03:00Z', '2026-11-01', '2026-11-06', true, 0
FROM unnest(ARRAY['R1','R2','R7','R8','R9','R11','R12']) AS c
WHERE NOT EXISTS (SELECT 1 FROM reconciliation_runs r WHERE r.check_code = c AND r.run_at = '2026-11-07 03:00Z');
INSERT INTO entity_revisions (entity_type, entity_id, rev, provider_id, data, author_user_id, note, created_at)
VALUES ('agent_profile', pg_temp.sid('demo:agent:ava'), 1, pg_temp.sid('demo:provider'), '{"title": "Virtual Senior Engineer"}',
        pg_temp.uid('owner@demo-agency.example.test'), 'first version', '2026-11-01 10:00Z'),
       ('agent_profile', pg_temp.sid('demo:agent:ava'), 2, pg_temp.sid('demo:provider'),
        '{"title": "Virtual Senior Full Stack Engineer"}', pg_temp.uid('owner@demo-agency.example.test'), 'title',
        '2026-11-01 11:00Z')
ON CONFLICT (entity_type, entity_id, rev) DO NOTHING;
INSERT INTO legal_acceptances (legal_version_id, org_id, provider_id, user_id, accepted_at)
SELECT pg_temp.sid('legal:' || v.kind), v.org, v.prov, pg_temp.uid(v.email), '2026-11-01 09:00Z'
FROM (VALUES ('customer_terms', pg_temp.sid('demo:org:acme'), NULL::uuid, 'owner@acme.example.test'),
             ('customer_terms', pg_temp.sid('demo:org:globex'), NULL::uuid, 'owner@globex.example.test'),
             ('provider_agreement', NULL::uuid, pg_temp.sid('demo:provider'), 'owner@demo-agency.example.test')) AS v(kind, org, prov, email)
WHERE NOT EXISTS (SELECT 1 FROM legal_acceptances a WHERE a.legal_version_id = pg_temp.sid('legal:' || v.kind)
                    AND a.user_id = pg_temp.uid(v.email));
