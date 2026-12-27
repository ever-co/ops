-- SPDX-License-Identifier: Apache-2.0
-- Ever Ops migration #19 (data-model §7): report views — the margin per instance-hour (billing spec §13.1, grouped by
-- provider too; a materialized view with a unique index for concurrent refresh; staff / reporting only — a
-- materialized view has no RLS, so the app is not granted it) and the catalogue read API's source
-- `provider_catalog_feed` (data-model §11 #23): operational facts and Ever Now links of published profiles — NO prices
-- and NO availability; security_invoker, so the base tables' catalogue RLS decides what a caller sees.

CREATE MATERIALIZED VIEW margin_instance_hour AS
WITH rev AS (
  SELECT instance_id, hour_bucket, SUM(minutes) AS minutes, SUM(amount_minor) AS revenue_minor
  FROM pool_consumptions WHERE status = 'posted' AND pool_id IS NOT NULL AND instance_id IS NOT NULL
  GROUP BY 1, 2),
llm AS (
  SELECT instance_id, hour_bucket, SUM(cost_micro_usd) / 10000.0 AS llm_minor,
         SUM(input_tokens + cache_read_tokens + cache_write_tokens + output_tokens) AS tokens
  FROM llm_usage_hourly GROUP BY 1, 2),
mach AS (
  SELECT ai.id AS instance_id, mc.hour_bucket, mc.cost_minor_per_hour AS machine_minor
  FROM machine_cost_hourly mc JOIN agent_instances ai ON ai.machine_id = mc.machine_id),
op AS (
  SELECT a.instance_id, b.hour_bucket,
         ocr.loaded_cost_minor_per_hour::numeric
           / COUNT(*) OVER (PARTITION BY a.operator_person_id, b.hour_bucket) AS operator_minor
  FROM assignments a
  JOIN billable_minutes b ON b.instance_id = a.instance_id AND b.is_current AND b.billable_minutes > 0
       AND b.hour_bucket <@ a.active_during
  JOIN operator_cost_rates ocr ON ocr.person_id = a.operator_person_id
       AND b.hour_bucket <@ tstzrange(ocr.valid_from, ocr.valid_until)
  WHERE a.role = 'lead_operator')
SELECT ai.org_id, ai.provider_id, ap.tier, rev.instance_id, rev.hour_bucket, rev.minutes, rev.revenue_minor,
       COALESCE(llm.llm_minor, 0) AS llm_minor, COALESCE(mach.machine_minor, 0) AS machine_minor,
       COALESCE(op.operator_minor, 0) AS operator_minor, COALESCE(llm.tokens, 0) AS tokens
FROM rev
JOIN agent_instances ai ON ai.id = rev.instance_id
JOIN agent_profiles ap ON ap.id = ai.agent_profile_id
LEFT JOIN llm  USING (instance_id, hour_bucket)
LEFT JOIN mach USING (instance_id, hour_bucket)
LEFT JOIN op   USING (instance_id, hour_bucket)
WITH NO DATA;
CREATE UNIQUE INDEX margin_instance_hour_key ON margin_instance_hour (instance_id, hour_bucket);
GRANT SELECT ON margin_instance_hour TO ever_ops_worker, ever_ops_ro;

CREATE VIEW provider_catalog_feed WITH (security_invoker = true) AS
SELECT a.provider_id, p.slug AS provider_slug, 'agent'::text AS subject_kind, a.id AS subject_id, a.slug, a.name,
       a.tier::text AS level, CASE WHEN a.managed THEN 'operated' ELSE 'automated' END AS operation,
       a.tr, a.published_locales, a.published_rev, a.featured, a.position_order,
       l.handle AS ever_now_handle, l.profile_url AS ever_now_profile_url, l.badges AS ever_now_badges
FROM agent_profiles a
JOIN providers p ON p.id = a.provider_id
LEFT JOIN ever_now_profile_links l ON l.subject_kind = 'agent' AND l.subject_id = a.id AND l.sync_state = 'active'
WHERE a.publication = 'published' AND a.moderation = 'approved' AND a.archived_at IS NULL AND a.listed
UNION ALL
SELECT t.provider_id, p.slug, 'team', t.id, t.slug, t.name, t.billing_mode::text, NULL, t.tr, t.published_locales,
       t.published_rev, t.featured, t.position_order, l.handle, l.profile_url, l.badges
FROM teams t
JOIN providers p ON p.id = t.provider_id
LEFT JOIN ever_now_profile_links l ON l.subject_kind = 'team' AND l.subject_id = t.id AND l.sync_state = 'active'
WHERE t.publication = 'published' AND t.moderation = 'approved' AND t.archived_at IS NULL AND t.listed
UNION ALL
SELECT h.provider_id, p.slug, 'human', h.id, h.slug, h.display_name, h.human_role::text, NULL, h.tr, h.published_locales,
       h.published_rev, false, h.position_order, l.handle, l.profile_url, l.badges
FROM people h
JOIN providers p ON p.id = h.provider_id
LEFT JOIN ever_now_profile_links l ON l.subject_kind = 'person' AND l.subject_id = h.id AND l.sync_state = 'active'
WHERE h.publication = 'published' AND h.moderation = 'approved' AND h.archived_at IS NULL AND h.human_role IS NOT NULL;
GRANT SELECT ON provider_catalog_feed TO ever_ops_app, ever_ops_worker, ever_ops_ro;
