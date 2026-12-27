-- SPDX-License-Identifier: Apache-2.0
-- Seed set `sample-agency` (data-model §9 items 0, 6, 7, 7a, 10): a made-up agency for local and demo use — the
-- provider row, its owner, the 8 humans, the 25 agents (tiers per data-model §9), a `0.0.0` placeholder release per
-- agent (`blocked`: no instance can start on an unbuilt agent until a real release is published), the operator
-- certifications, the launch teams (all agents operated, billed as a team until Ever Now's mirror says otherwise), the
-- internal dogfooding org and the disabled Gauzy integration (off by default).
-- Every name, handle and e-mail in it is invented.
-- Parameter: `ever_ops_seed.owner_email` — the sign-in e-mail of Rhea S. (provider owner + operator). No other
-- personal e-mail is invented: the other seven humans become operators when they first sign in (identity linking by
-- verified e-mail); until then `is_operator` stays false for them (docs/data-model-implementation.md).
-- No price is stored: rates live in Ever Now and come back through ever_now_price_mirror.

CREATE OR REPLACE FUNCTION pg_temp.sid(name text) RETURNS uuid LANGUAGE sql IMMUTABLE AS
  $$ SELECT md5('ever-ops-seed:' || name)::uuid $$;
CREATE OR REPLACE FUNCTION pg_temp.owner_email() RETURNS citext LANGUAGE sql STABLE AS
  $$ SELECT nullif(current_setting('ever_ops_seed.owner_email', true), '')::citext $$;
CREATE OR REPLACE FUNCTION pg_temp.owner_user() RETURNS uuid LANGUAGE sql STABLE AS
  $$ SELECT id FROM users WHERE email = pg_temp.owner_email() $$;

DO $$ BEGIN
  IF pg_temp.owner_email() IS NULL THEN
    RAISE EXCEPTION 'seed sample-agency needs the owner''s sign-in e-mail (--owner-email / EVER_OPS_SEED_OWNER_EMAIL)';
  END IF;
END $$;

-- §9 item 0: the provider (kind internal = catalogue auto-approval only; same fees as every provider)
INSERT INTO providers (id, slug, display_name, legal_name, country, kind, status, website_url, site_origins, github_org,
                       support_email, billing_email, ever_now_payee, onboarding_source, integrates_via, tr, onboarded_at)
VALUES (pg_temp.sid('provider:sample-agency'), 'sample-agency', 'Sample Agency', 'Sample Agency Ltd', 'BG', 'internal', 'active',
        'https://sample-agency.example.com', '{}', 'sample-agency', pg_temp.owner_email(), pg_temp.owner_email(), 'ever_ops', 'seed',
        'ever_now_only',
        '{"en": {"tagline": "Human engineers, operated AI agents and teams", "about": "Sample Agency is an agency that sells human engineers, human-operated AI agents and teams by the hour."}}',
        '2026-11-01 00:00Z')
ON CONFLICT (slug) DO NOTHING;

INSERT INTO users (id, email, display_name, created_at, updated_at)
VALUES (pg_temp.sid('user:sample-agency-owner'), pg_temp.owner_email(), 'Rhea S.', '2026-11-01 00:00Z', '2026-11-01 00:00Z')
ON CONFLICT (email) DO NOTHING;

-- §9 item 6: the 8 humans, published, each with an Ever Now human profile
INSERT INTO people (id, provider_id, slug, first_name, last_name, display_name, kind, human_role, ever_now_url, email,
                    is_operator, sold_alone_in_ops, publication, moderation, position_order, tr, created_at, updated_at)
SELECT pg_temp.sid('person:' || h.slug), pg_temp.sid('provider:sample-agency'), h.slug, h.first, h.last, h.first || ' ' || h.last,
       'employee', h.role::human_role, 'https://now.ever.co/@' || h.handle,
       CASE WHEN h.slug = 'rhea-s' THEN pg_temp.owner_email() END,
       h.slug = 'rhea-s', true, 'published', 'approved', h.pos,
       jsonb_build_object('en', jsonb_build_object('title', h.title, 'position_label', h.title)),
       '2026-11-01 00:00Z', '2026-11-01 00:00Z'
FROM (VALUES ('rhea-s','Rhea','S.','lead_engineer','rhea-s',1,'Lead Engineer'),
             ('yuna-v','Yuna','V.','designer','yuna-v',2,'Designer'),
             ('aino-t','Aino','T.','senior_engineer','aino-t',3,'Senior Full Stack Engineer'),
             ('otto-w','Otto','W.','senior_engineer','otto-w',4,'Senior Full Stack Engineer'),
             ('musa-e','Musa','E.','senior_engineer','musa-e',5,'Senior Full Stack Engineer'),
             ('arvid-g','Arvid','G.','senior_engineer','arvid-g',6,'Senior Full Stack Engineer & UX/UI Designer'),
             ('cleo-h','Cleo','H.','senior_engineer','cleo-h',7,'Senior Full Stack Engineer'),
             ('remy-d','Remy','D.','senior_engineer','remy-d',8,'Full Stack Engineer'))
       AS h(slug, first, last, role, handle, pos, title)
ON CONFLICT (slug) DO NOTHING;

UPDATE users SET person_id = pg_temp.sid('person:rhea-s')
 WHERE id = pg_temp.owner_user() AND person_id IS DISTINCT FROM pg_temp.sid('person:rhea-s');

INSERT INTO provider_members (provider_id, user_id, role, person_id, created_at, updated_at)
SELECT pg_temp.sid('provider:sample-agency'), pg_temp.owner_user(), r::provider_role, pg_temp.sid('person:rhea-s'),
       '2026-11-01 00:00Z', '2026-11-01 00:00Z'
FROM unnest(ARRAY['provider_owner','operator']) AS r
ON CONFLICT (provider_id, user_id, role) DO NOTHING;

-- §9 item 7: the 25 agents (titles and tech lists as the roster lists them; tiers per data-model §9 — 'specialist' is a
-- label priced at a tier in Ever Now), all operated by their default operator
CREATE TEMP TABLE seed_agents (slug text, name text, tier tier, operator text, featured boolean, category text, title text,
                               tech text, pos int) ON COMMIT DROP;
INSERT INTO seed_agents VALUES
  ('keel-vireo','Keel Vireo','specialist','arvid-g',true,'design','Virtual Senior Full Stack Engineer & UX/UI Designer','TypeScript, React, Next.js, Angular, UX & UI, Figma',1),
  ('jolt-crane','Jolt Crane','senior','rhea-s',true,'full-stack','Virtual Senior Full Stack Engineer','React, PHP, Laravel, ExpressJS, Node.js',2),
  ('talon-rook','Talon Rook','senior','remy-d',false,'full-stack','Virtual Senior Full Stack Engineer','MySQL, Node.js, Angular, Laravel, RESTful API, NestJS, Socket.io',3),
  ('ridge-osprey','Ridge Osprey','engineer','otto-w',false,'full-stack','Virtual Full Stack Engineer','PostgreSQL, JavaScript, Web Application',4),
  ('spruce-newt','Spruce Newt','senior','cleo-h',true,'full-stack','Virtual Senior Full Stack Engineer','React, Node.js, GraphQL, Web Design',5),
  ('onyx-vortex','Onyx Vortex','senior','rhea-s',true,'devops','Virtual Senior Full Stack Engineer / DevOps','Laravel, Symfony, Kubernetes, Golang',6),
  ('marble-sparrow','Marble Sparrow','specialist','rhea-s',false,'product','Virtual Senior Project Manager','Business Analysis, Analytics, Customer Retention',7),
  ('dapple-otter','Dapple Otter','specialist','musa-e',true,'qa','Virtual QA Engineer','Functional Testing, Performance Testing, Mobile App Testing',8),
  ('thistle-vane','Thistle Vane','senior','aino-t',false,'full-stack','Virtual Senior Full Stack Engineer','Mobile App, Node.js, Next.js, MERN Stack',9),
  ('javelin-heron','Javelin Heron','engineer','otto-w',false,'full-stack','Virtual Full Stack Engineer','React.js, Node.js, databases, APIs',10),
  ('inlet-tern','Inlet Tern','specialist','rhea-s',false,'product','Virtual Senior Product Manager','Elixir, Java, Software Design, Agile Project Management',11),
  ('zircon-kestrel','Zircon Kestrel','engineer','musa-e',false,'frontend','Virtual Frontend Engineer','ExpressJS, Java, Flutter, React, Next.js',12),
  ('basalt-shrike','Basalt Shrike','engineer','aino-t',false,'full-stack','Virtual Full Stack Engineer','JavaScript, Front-End Development, Back-End',13),
  ('nutmeg-vole','Nutmeg Vole','senior','otto-w',false,'full-stack','Virtual Senior Full Stack Engineer','ExpressJS, Sails.js, Node.js, PostgreSQL',14),
  ('copper-marten','Copper Marten','engineer','musa-e',false,'frontend','Virtual Frontend Engineer','HTML, JavaScript, Website Content, Web Design',15),
  ('eider-dune','Eider Dune','lead','rhea-s',true,'full-stack','Virtual Lead Full Stack Engineer','Next.js, NestJS, PostgreSQL, MySQL, Scrum',16),
  ('velvet-avocet','Velvet Avocet','senior','aino-t',false,'full-stack','Virtual Senior Full Stack Engineer','JavaScript, TypeScript, PostgreSQL, MongoDB',17),
  ('lantern-quail','Lantern Quail','lead','rhea-s',true,'full-stack','Virtual Lead Full Stack Engineer','TypeScript, NestJS, Angular, PostgreSQL',18),
  ('pebble-alder','Pebble Alder','senior','musa-e',false,'full-stack','Virtual Senior Full Stack Engineer','iOS Development, App Development, Web Application',19),
  ('kiln-thrush','Kiln Thrush','engineer','cleo-h',false,'full-stack','Virtual Full Stack Engineer','MongoDB, JavaScript, Node.js, React',20),
  ('ochre-vale','Ochre Vale','senior','remy-d',false,'full-stack','Virtual Senior Full Stack Engineer','NestJS, TypeScript, JavaScript, Node.js',21),
  ('satin-drake','Satin Drake','senior','arvid-g',true,'full-stack','Virtual Senior Full Stack Engineer','Next.js, React Native, React, Node.js',22),
  ('rattan-magpie','Rattan Magpie','engineer','cleo-h',false,'full-stack','Virtual Full Stack Engineer','JavaScript, React.js, Next.js, PostgreSQL',23),
  ('anvil-torrent','Anvil Torrent','engineer','remy-d',false,'full-stack','Virtual Full Stack Engineer','React.js, Next.js, Node.js, Express.js',24),
  ('topaz-kite','Topaz Kite','engineer','otto-w',false,'full-stack','Virtual Full Stack Engineer','Express.js, Web development, React.js, Node.js',25);

INSERT INTO agent_profiles (id, provider_id, slug, name, tier, category_slug, repo_full_name, repo_public, avatar_path,
                            featured, default_operator_person_id, managed, runtimes_supported, runtime_default, tech_list,
                            publication, moderation, position_order, tr, created_at, updated_at)
SELECT pg_temp.sid('agent:' || a.slug), pg_temp.sid('provider:sample-agency'), a.slug, a.name, a.tier, a.category,
       'sample-agency/agent-' || a.slug, false, '/assets/pages/about-us/agents/' || a.slug || '.png', a.featured,
       pg_temp.sid('person:' || a.operator), true, ARRAY['claude-code','codex'], 'claude-code', a.tech,
       'published', 'approved', a.pos, jsonb_build_object('en', jsonb_build_object('title', a.title)),
       '2026-11-01 00:00Z', '2026-11-01 00:00Z'
FROM seed_agents a
ON CONFLICT (slug) DO NOTHING;

INSERT INTO agent_releases (id, agent_profile_id, version, git_tag, git_sha, manifest, eval_report, changelog_md, base_image,
                            status, released_at)
SELECT pg_temp.sid('release:' || a.slug || ':0.0.0'), pg_temp.sid('agent:' || a.slug), '0.0.0', 'v0.0.0', repeat('0', 40),
       '{}', '{}', 'Placeholder until the first real release is published.', 'ever-agent-base-2026.10', 'blocked',
       '2026-11-01 00:00Z'
FROM seed_agents a
ON CONFLICT (agent_profile_id, version) DO NOTHING;
UPDATE agent_profiles p SET current_release_id = pg_temp.sid('release:' || p.slug || ':0.0.0')
 WHERE p.provider_id = pg_temp.sid('provider:sample-agency') AND p.current_release_id IS NULL;

-- certifications: every default operator for its agent; Yuna V. also for Copper Marten (design)
INSERT INTO operator_certifications (provider_id, person_id, agent_profile_id, certified_at, certified_by, evidence)
SELECT pg_temp.sid('provider:sample-agency'), pg_temp.sid('person:' || c.operator), pg_temp.sid('agent:' || c.slug),
       '2026-11-01 00:00Z', pg_temp.owner_user(), '{"seed": "data-model §9"}'
FROM (SELECT slug, operator FROM seed_agents UNION ALL SELECT 'copper-marten', 'yuna-v') AS c
ON CONFLICT (person_id, agent_profile_id) DO NOTHING;

-- §9 item 7a: the five launch teams (teams-spec §6; Rhea S. leads both Jigsaw Squad and Outpost Crew) — billed as a
-- team, concurrency 1
INSERT INTO teams (id, provider_id, slug, name, category_slug, lead_operator_person_id, billing_mode, concurrency,
                   publication, moderation, position_order, tr, created_at, updated_at)
SELECT pg_temp.sid('team:' || t.slug), pg_temp.sid('provider:sample-agency'), t.slug, t.name, t.category,
       pg_temp.sid('person:' || t.lead), 'team_rate', 1, 'published', 'approved', t.pos,
       jsonb_build_object('en', jsonb_build_object('tagline', t.tagline)), '2026-11-01 00:00Z', '2026-11-01 00:00Z'
FROM (VALUES ('jigsaw-squad','Jigsaw Squad','product-pod','rhea-s',1,'A senior TypeScript team'),
             ('lattice-pod','Lattice Pod','product-pod','aino-t',2,'From idea to a shipped first version'),
             ('mosaic-unit','Mosaic Unit','mobile','musa-e',3,'React Native, iOS and the web app next to them'),
             ('outpost-crew','Outpost Crew','devops-team','rhea-s',4,'Infrastructure, CI and on-call for your product'),
             ('prism-studio','Prism Studio','product-pod','arvid-g',5,'From Figma to web and mobile, in one codebase'))
       AS t(slug, name, category, lead, pos, tagline)
ON CONFLICT (slug) DO NOTHING;

INSERT INTO team_members (id, team_id, member_kind, person_id, role, instances, position_order, active_during)
SELECT pg_temp.sid('team-member:' || t.team || ':lead'), pg_temp.sid('team:' || t.team), 'human',
       pg_temp.sid('person:' || t.lead), 'lead', 0, 0, tstzrange('2026-11-01 00:00Z', NULL)
FROM (VALUES ('jigsaw-squad','rhea-s'), ('lattice-pod','aino-t'), ('mosaic-unit','musa-e'), ('outpost-crew','rhea-s'),
             ('prism-studio','arvid-g'))
       AS t(team, lead)
ON CONFLICT (id) DO NOTHING;
INSERT INTO team_members (id, team_id, member_kind, agent_profile_id, role, instances, operator_person_id, position_order,
                          active_during)
SELECT pg_temp.sid('team-member:' || m.team || ':' || m.agent), pg_temp.sid('team:' || m.team), 'agent',
       pg_temp.sid('agent:' || m.agent), m.role::team_member_role, 1, pg_temp.sid('person:' || m.operator), m.pos,
       tstzrange('2026-11-01 00:00Z', NULL)
FROM (VALUES ('jigsaw-squad','eider-dune','engineer','rhea-s',1), ('jigsaw-squad','lantern-quail','engineer','rhea-s',2),
             ('jigsaw-squad','dapple-otter','qa','musa-e',3),
             ('lattice-pod','jolt-crane','engineer','rhea-s',1), ('lattice-pod','keel-vireo','design','arvid-g',2),
             ('lattice-pod','marble-sparrow','pm','rhea-s',3),
             ('mosaic-unit','satin-drake','engineer','arvid-g',1), ('mosaic-unit','pebble-alder','engineer','musa-e',2),
             ('mosaic-unit','dapple-otter','qa','musa-e',3),
             ('outpost-crew','onyx-vortex','engineer','rhea-s',1), ('outpost-crew','ochre-vale','engineer','remy-d',2),
             ('prism-studio','keel-vireo','design','arvid-g',1), ('prism-studio','satin-drake','engineer','arvid-g',2))
       AS m(team, agent, role, operator, pos)
ON CONFLICT (id) DO NOTHING;

-- §9 item 10: Sample Agency as a customer of itself (dogfooding instances)
INSERT INTO organizations (id, slug, name, kind, internal_of_provider_id, created_via, created_at, updated_at)
VALUES (pg_temp.sid('org:sample-agency-internal'), 'sample-agency-internal', 'Sample Agency (internal)', 'internal',
        pg_temp.sid('provider:sample-agency'), 'staff', '2026-11-01 00:00Z', '2026-11-01 00:00Z')
ON CONFLICT (slug) DO NOTHING;
INSERT INTO memberships (org_id, user_id, role, created_at, updated_at)
VALUES (pg_temp.sid('org:sample-agency-internal'), pg_temp.owner_user(), 'owner', '2026-11-01 00:00Z', '2026-11-01 00:00Z')
ON CONFLICT (org_id, user_id) DO NOTHING;

-- the Gauzy connector for direct engagements — disabled (Ever Now's connector feeds Gauzy)
INSERT INTO provider_integrations (provider_id, kind, settings, enabled, updated_at)
VALUES (pg_temp.sid('provider:sample-agency'), 'gauzy', '{}', false, '2026-11-01 00:00Z')
ON CONFLICT (provider_id, kind) DO NOTHING;
