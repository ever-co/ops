-- SPDX-License-Identifier: Apache-2.0
-- Seed set `platform` (data-model §9 items 1, 3, 4, 5, 11 + the §4.13 reference rows): the reference data every
-- Ever Ops instance needs, with no tenant in it. Part of every other set. Deterministic and idempotent: ids are
-- md5-derived from a natural key, timestamps fixed, every insert `ON CONFLICT DO NOTHING`, every update guarded.
-- Runs as ever_ops_worker in one transaction (crates/db/src/seeds.rs).

CREATE OR REPLACE FUNCTION pg_temp.sid(name text) RETURNS uuid LANGUAGE sql IMMUTABLE AS
  $$ SELECT md5('ever-ops-seed:' || name)::uuid $$;

-- the seed epoch's accounting periods (seed rows carry fixed November 2026 dates; billing §6.6)
INSERT INTO accounting_periods (period, status, starts_at, ends_at)
VALUES ('2026-11', 'open', '2026-11-01 00:00Z', '2026-12-01 00:00Z'),
       ('2026-12', 'open', '2026-12-01 00:00Z', '2027-01-01 00:00Z')
ON CONFLICT (period) DO NOTHING;

-- §9 item 4: catalogue facets (platform-wide)
INSERT INTO catalog_categories (slug, kind, position_order, tr)
SELECT c.slug, c.kind, c.pos, jsonb_build_object('en', jsonb_build_object('title', c.title))
FROM (VALUES ('full-stack','agent',1,'Full stack'), ('frontend','agent',2,'Frontend'), ('devops','agent',3,'DevOps'),
             ('qa','agent',4,'QA'), ('product','agent',5,'Product'), ('design','agent',6,'Design'),
             ('engineering','human',1,'Engineering'), ('design-human','human',2,'Design'),
             ('management','human',3,'Management'),
             ('product-pod','team',1,'Product pod'), ('mobile','team',2,'Mobile'), ('devops-team','team',3,'DevOps'))
       AS c(slug, kind, pos, title)
ON CONFLICT (slug) DO NOTHING;

-- §9 item 5: free-mail domains refused for trials (one trial per company per provider)
INSERT INTO trial_blocked_domains (domain)
SELECT d FROM unnest(ARRAY['gmail.com','googlemail.com','outlook.com','hotmail.com','live.com','yahoo.com','icloud.com',
                           'me.com','proton.me','protonmail.com','gmx.com','gmx.de','mail.ru','yandex.ru','aol.com',
                           'zoho.com']) AS d
ON CONFLICT (domain) DO NOTHING;

-- §9 item 3: VAT on at-cost Ever One usage invoices to providers only (to be confirmed by an accountant)
INSERT INTO tax_rules (id, seller_entity, provider_region, requires_valid_vat_id, rate_bp, jurisdiction, note, valid_from)
VALUES (pg_temp.sid('tax:bg-bg'), 'ever-co', 'BG', NULL, 2000, 'bg_vat', 'Domestic VAT', '2026-01-01'),
       (pg_temp.sid('tax:bg-eu-vat'), 'ever-co', 'EU', true, 0, 'eu_reverse_charge',
        'Reverse charge — Art. 196 Directive 2006/112/EC', '2026-01-01'),
       (pg_temp.sid('tax:bg-eu-novat'), 'ever-co', 'EU', false, 2000, 'bg_vat', 'EU customer without a VAT id', '2026-01-01'),
       (pg_temp.sid('tax:bg-non-eu'), 'ever-co', 'NON_EU', NULL, 0, 'outside_scope', 'Outside the scope of EU VAT', '2026-01-01')
ON CONFLICT (id) DO NOTHING;

-- §4.13: tiers (prices are Ever Now's), every tier trial-eligible
INSERT INTO tiers (tier, label, trial_eligible, operator_ratio_target, updated_at)
VALUES ('engineer', '{"en": "Engineer"}', true, 4, '2026-11-01 00:00Z'),
       ('senior', '{"en": "Senior"}', true, 3, '2026-11-01 00:00Z'),
       ('lead', '{"en": "Lead"}', true, 2, '2026-11-01 00:00Z'),
       ('specialist', '{"en": "Specialist"}', true, 3, '2026-11-01 00:00Z')
ON CONFLICT (tier) DO NOTHING;

-- SLAs per tier (Engineer: review ≤ 1 business day / answers ≤ 4 h · Senior: same day / 2 h · Lead: ≤ 4 h / 1 h)
INSERT INTO slas (id, tier, provider_id, chat_ack_s, review_window_min, response_min, business_hours, updated_at)
VALUES (pg_temp.sid('sla:engineer'), 'engineer', NULL, 60, 480, 240, '{"provider_hours": true}', '2026-11-01 00:00Z'),
       (pg_temp.sid('sla:senior'), 'senior', NULL, 60, 240, 120, '{"provider_hours": true}', '2026-11-01 00:00Z'),
       (pg_temp.sid('sla:lead'), 'lead', NULL, 60, 240, 60, '{"provider_hours": true}', '2026-11-01 00:00Z'),
       (pg_temp.sid('sla:specialist'), 'specialist', NULL, 60, 240, 120, '{"provider_hours": true}', '2026-11-01 00:00Z')
ON CONFLICT (id) DO NOTHING;

-- §4.13: moderation (prices are never moderated)
INSERT INTO moderation_rules (key, enabled, auto_approve_internal, turnaround_hours, updated_at)
VALUES ('first_publication', true, true, 16, '2026-11-01 00:00Z'),
       ('title_change', true, true, 16, '2026-11-01 00:00Z'),
       ('team_composition', true, true, 16, '2026-11-01 00:00Z'),
       ('switch_to_automated', true, false, 16, '2026-11-01 00:00Z')
ON CONFLICT (key) DO NOTHING;

-- flags: the Gauzy push and the staff break-glass magic link stay off
INSERT INTO flags (key, description, owner, updated_at)
VALUES ('gauzy.sync', 'Ever Ops → Gauzy for direct engagements (off by default)', 'platform', '2026-11-01 00:00Z'),
       ('auth.staff_magic_link', 'Staff break-glass magic link (off by default)', 'security', '2026-11-01 00:00Z')
ON CONFLICT (key) DO NOTHING;

-- one set of constants for every provider (Sample Agency included), staff-editable with audit
INSERT INTO platform_settings (key, value, updated_at)
VALUES ('payout.schedule', '{"cadence": "monthly", "day": 15, "net_days": 15}', '2026-11-01 00:00Z'),
       ('payout.min_minor', '5000', '2026-11-01 00:00Z'),
       ('holdback', '{"bps": 1000, "days": 60}', '2026-11-01 00:00Z'),
       ('approvals.expiry', '{"action_hours": 24, "plan_days": 7}', '2026-11-01 00:00Z'),
       ('retention.default_days', '30', '2026-11-01 00:00Z'),
       ('slots.horizon_days', '28', '2026-11-01 00:00Z'),
       ('trial.minutes', '240', '2026-11-01 00:00Z')
ON CONFLICT (key) DO NOTHING;

-- §9 item 11: Ever Ops's own documents (operations terms; commerce terms are Ever Now's). Package refs point at the
-- legal package; a self-hosted instance replaces them with its own.
INSERT INTO legal_versions (id, kind, version, effective_at, package_ref, material, publication)
SELECT pg_temp.sid('legal:' || k), k, '2026.11', '2026-11-01 00:00Z', 'legal-pack/2026.11/' || k, true, 'published'
FROM unnest(ARRAY['platform_terms','customer_terms','dpa','subprocessors','privacy','trial_terms',
                  'operated_agents_addendum','provider_agreement','gate_waiver_provider_decides','gate_waiver_no_gate',
                  'deploy_consent']) AS k
ON CONFLICT (kind, version) DO NOTHING;

-- The provider agreement's summary until the final agreement text exists: marked PLACEHOLDER, so the provider
-- portal says it is one. Guarded: a summary set by staff (or a later legal version) is never overwritten.
UPDATE legal_versions
   SET summary_md = 'PLACEHOLDER pending the final provider agreement. Ever Ops operations terms for providers: you operate '
                    'your agents through Ever Ops (operators, certification, the operator gate and gate modes); you stay '
                    'responsible for your automated agents; Ever Ops pays you what Ever Now remits for your sales, minus '
                    'Ever One usage at cost; selling terms, prices and fees are Ever Now''s seller terms.'
 WHERE kind = 'provider_agreement' AND version = '2026.11' AND summary_md IS NULL;
