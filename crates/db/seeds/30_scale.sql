-- SPDX-License-Identifier: Apache-2.0
-- Seed set `scale` (testing-strategy §3.5): the load-test corpus — at factor 1.0: 500 providers, 2,000 teams, 10,000
-- customer orgs, 50,000 instance histories and 10,000,000 meter events. Parameter `ever_ops_seed.scale_factor`
-- (default 1.0; CI proves the set at a small factor). Synthetic data only (example.test); deterministic and idempotent
-- like every other set. Each provider: an operator, a lead, three operated agents and one automated agent (release
-- 1.0.0 available); teams round-robin over the providers (lead + two operated agents, billed as a team); one direct
-- engagement (no money) per instance; meter events spread evenly over the instances.

CREATE OR REPLACE FUNCTION pg_temp.sid(name text) RETURNS uuid LANGUAGE sql IMMUTABLE AS
  $$ SELECT md5('ever-ops-seed:' || name)::uuid $$;

CREATE TEMP TABLE scale_n ON COMMIT DROP AS
SELECT greatest(1, round(500 * f))::int AS providers, greatest(1, round(2000 * f))::int AS teams,
       greatest(2, round(10000 * f))::int AS orgs, greatest(1, round(50000 * f))::int AS instances,
       greatest(10, round(10000000 * f))::bigint AS events
FROM (SELECT coalesce(nullif(current_setting('ever_ops_seed.scale_factor', true), ''), '1.0')::numeric AS f) AS x;

-- providers, their owners (also operators) and people
INSERT INTO users (id, email, display_name)
SELECT pg_temp.sid('scale:user:p' || p), 'owner-' || p || '@scale.example.test', 'Scale Owner ' || p
FROM scale_n, generate_series(1, providers) AS p
ON CONFLICT (email) DO NOTHING;
INSERT INTO providers (id, slug, display_name, legal_name, country, status, website_url, support_email, billing_email,
                       onboarding_source, integrates_via, tr, onboarded_at)
SELECT pg_temp.sid('scale:provider:' || p), 'scale-p-' || p, 'Scale Agency ' || p, 'Scale Agency ' || p || ' Ltd', 'DE',
       'active', 'https://scale-p-' || p || '.example.test', 'owner-' || p || '@scale.example.test',
       'owner-' || p || '@scale.example.test', 'seed', 'ever_now_and_direct', '{"en": {"tagline": "Load-test agency"}}',
       '2026-11-01 00:00Z'
FROM scale_n, generate_series(1, providers) AS p
ON CONFLICT (slug) DO NOTHING;
INSERT INTO people (id, provider_id, slug, first_name, last_name, display_name, kind, human_role, is_operator,
                    publication, moderation, tr)
SELECT pg_temp.sid('scale:person:' || r || ':' || p), pg_temp.sid('scale:provider:' || p), 'scale-' || r || '-' || p,
       initcap(r), 'P' || p, initcap(r) || ' P' || p || '.', 'employee',
       CASE r WHEN 'lead' THEN 'lead_engineer' ELSE 'senior_engineer' END::human_role, r = 'op', 'published', 'approved',
       '{"en": {"title": "Engineer"}}'
FROM scale_n, generate_series(1, providers) AS p, unnest(ARRAY['op','lead']) AS r
ON CONFLICT (slug) DO NOTHING;
INSERT INTO provider_members (provider_id, user_id, role, person_id)
SELECT pg_temp.sid('scale:provider:' || p), pg_temp.sid('scale:user:p' || p), r.role::provider_role,
       CASE WHEN r.role = 'operator' THEN pg_temp.sid('scale:person:op:' || p) END
FROM scale_n, generate_series(1, providers) AS p, (VALUES ('provider_owner'), ('operator')) AS r(role)
ON CONFLICT (provider_id, user_id, role) DO NOTHING;

-- agents: a1–a3 operated by the provider's operator, a4 automated
INSERT INTO agent_profiles (id, provider_id, slug, name, tier, repo_full_name, avatar_path, default_operator_person_id,
                            managed, unmanaged_accepted_by, unmanaged_accepted_at, runtimes_supported, runtime_default,
                            tech_list, publication, moderation, tr)
SELECT pg_temp.sid('scale:agent:' || p || ':' || a), pg_temp.sid('scale:provider:' || p), 'scale-a' || a || '-' || p,
       'Agent ' || a || '/' || p, (ARRAY['engineer','senior','lead','engineer'])[a]::tier,
       'scale-' || p || '/agent-' || a, '/media/scale/' || a || '.png',
       CASE WHEN a < 4 THEN pg_temp.sid('scale:person:op:' || p) END, a < 4,
       CASE WHEN a = 4 THEN pg_temp.sid('scale:user:p' || p) END, CASE WHEN a = 4 THEN timestamptz '2026-11-01 00:00Z' END,
       ARRAY['claude-code'], 'claude-code', 'TypeScript', 'published', 'approved', '{"en": {"title": "Virtual Engineer"}}'
FROM scale_n, generate_series(1, providers) AS p, generate_series(1, 4) AS a
ON CONFLICT (slug) DO NOTHING;
INSERT INTO agent_releases (id, agent_profile_id, version, git_tag, git_sha, manifest, eval_report, changelog_md, base_image,
                            released_at)
SELECT pg_temp.sid('scale:release:' || p || ':' || a), pg_temp.sid('scale:agent:' || p || ':' || a), '1.0.0', 'v1.0.0',
       repeat('5', 40), '{}', '{}', 'Scale release.', 'ever-agent-base-2026.11', '2026-11-01 00:00Z'
FROM scale_n, generate_series(1, providers) AS p, generate_series(1, 4) AS a
ON CONFLICT (agent_profile_id, version) DO NOTHING;
UPDATE agent_profiles ap SET current_release_id = r.id
FROM agent_releases r
WHERE r.agent_profile_id = ap.id AND r.version = '1.0.0' AND ap.slug LIKE 'scale-a%' AND ap.current_release_id IS NULL;
INSERT INTO operator_certifications (provider_id, person_id, agent_profile_id, certified_at, certified_by, evidence)
SELECT pg_temp.sid('scale:provider:' || p), pg_temp.sid('scale:person:op:' || p), pg_temp.sid('scale:agent:' || p || ':' || a),
       '2026-11-01 00:00Z', pg_temp.sid('scale:user:p' || p), '{"seed": "scale"}'
FROM scale_n, generate_series(1, providers) AS p, generate_series(1, 3) AS a
ON CONFLICT (person_id, agent_profile_id) DO NOTHING;

-- teams, round-robin over the providers
INSERT INTO teams (id, provider_id, slug, name, lead_operator_person_id, publication, moderation, tr)
SELECT pg_temp.sid('scale:team:' || t), pg_temp.sid('scale:provider:' || (1 + (t - 1) % providers)), 'scale-t-' || t,
       'Scale Team ' || t, pg_temp.sid('scale:person:lead:' || (1 + (t - 1) % providers)), 'published', 'approved',
       '{"en": {"tagline": "Load-test team"}}'
FROM scale_n, generate_series(1, teams) AS t
ON CONFLICT (slug) DO NOTHING;
INSERT INTO team_members (id, team_id, member_kind, person_id, agent_profile_id, role, instances, operator_person_id,
                          active_during)
SELECT pg_temp.sid('scale:tm:' || t || ':' || m), pg_temp.sid('scale:team:' || t),
       CASE WHEN m = 0 THEN 'human' ELSE 'agent' END::team_member_kind,
       CASE WHEN m = 0 THEN pg_temp.sid('scale:person:lead:' || (1 + (t - 1) % providers)) END,
       CASE WHEN m > 0 THEN pg_temp.sid('scale:agent:' || (1 + (t - 1) % providers) || ':' || m) END,
       CASE WHEN m = 0 THEN 'lead' ELSE 'engineer' END::team_member_role, CASE WHEN m = 0 THEN 0 ELSE 1 END,
       CASE WHEN m > 0 THEN pg_temp.sid('scale:person:op:' || (1 + (t - 1) % providers)) END,
       tstzrange('2026-11-01 00:00Z', NULL)
FROM scale_n, generate_series(1, teams) AS t, generate_series(0, 2) AS m
ON CONFLICT (id) DO NOTHING;

-- customer orgs and their owners
INSERT INTO users (id, email, display_name)
SELECT pg_temp.sid('scale:user:o' || o), 'buyer-' || o || '@scale.example.test', 'Scale Buyer ' || o
FROM scale_n, generate_series(1, orgs) AS o
ON CONFLICT (email) DO NOTHING;
INSERT INTO organizations (id, slug, name, created_via)
SELECT pg_temp.sid('scale:org:' || o), 'scale-o-' || o, 'Scale Customer ' || o, 'direct'
FROM scale_n, generate_series(1, orgs) AS o
ON CONFLICT (slug) DO NOTHING;
INSERT INTO memberships (org_id, user_id, role)
SELECT pg_temp.sid('scale:org:' || o), pg_temp.sid('scale:user:o' || o), 'owner'
FROM scale_n, generate_series(1, orgs) AS o
ON CONFLICT (org_id, user_id) DO NOTHING;

-- one direct engagement (no money in Ever Ops) and one instance per instance history
INSERT INTO engagements (id, org_id, provider_id, kind, code, channel, direct_source, state, started_at)
SELECT pg_temp.sid('scale:eng:' || i), pg_temp.sid('scale:org:' || (1 + (i - 1) % orgs)),
       pg_temp.sid('scale:provider:' || (1 + (i - 1) % providers)), 'agent', 'S-' || i, 'direct', 'offline', 'active',
       '2026-11-02 08:00Z'
FROM scale_n, generate_series(1, instances) AS i
ON CONFLICT (org_id, code) DO NOTHING;
INSERT INTO agent_instances (id, engagement_id, agent_profile_id, release_id, ordinal, runtime, state)
SELECT pg_temp.sid('scale:inst:' || i), pg_temp.sid('scale:eng:' || i),
       pg_temp.sid('scale:agent:' || (1 + (i - 1) % providers) || ':' || (1 + (i - 1) % 4)),
       pg_temp.sid('scale:release:' || (1 + (i - 1) % providers) || ':' || (1 + (i - 1) % 4)), i, 'claude-code', 'working'
FROM scale_n, generate_series(1, instances) AS i
ON CONFLICT (id) DO NOTHING;

-- meter events: alternating working / waiting, one per minute per instance from Monday 2026-11-02 09:00 UTC
INSERT INTO meter_events (event_id, instance_id, boot_id, seq, kind, state, prev_state, reason, occurred_at, mono_ms,
                          effective_at, release, runtime, received_at)
SELECT 'scale-' || e, pg_temp.sid('scale:inst:' || (1 + (e - 1) % instances)),
       pg_temp.sid('scale:boot:' || (1 + (e - 1) % instances)), 1 + (e - 1) / instances,
       CASE WHEN (e - 1) / instances % 60 = 0 THEN 'state_change' ELSE 'heartbeat' END::meter_event_kind,
       CASE WHEN ((e - 1) / instances / 60) % 2 = 0 THEN 'working' ELSE 'waiting' END::instance_state, NULL, NULL,
       timestamptz '2026-11-02 09:00Z' + make_interval(mins => ((e - 1) / instances)::int),
       ((e - 1) / instances) * 60000, timestamptz '2026-11-02 09:00Z' + make_interval(mins => ((e - 1) / instances)::int),
       '1.0.0', 'claude-code', timestamptz '2026-11-02 09:00Z' + make_interval(mins => ((e - 1) / instances)::int)
FROM scale_n, generate_series(1::bigint, events) AS e
ON CONFLICT (event_id) DO NOTHING;
