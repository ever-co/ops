-- SPDX-License-Identifier: Apache-2.0
-- Ever Ops migration #12 (data-model §7): metering (data-model §4.8; billing spec §4, §4A, §4B) — meter events from the
-- Ever One agent runtime, boot anchors, the dirty set, anomalies, working intervals, incidents, billable minutes per
-- UTC hour bucket (6-minute increments, nearest, per instance per day), team-hour buckets for "Billed as a
-- team" (the UNION of the members' activity per day, nearest 6 minutes), billing days, and the views
-- the usage reports read (per-member rollup, weekly minutes, engagement-day minutes). RLS and grants at the end.
--
-- Immutability as constraints (data-model §4.8, billing §4.10): meter events refuse DELETE and every UPDATE but
-- anchoring `effective_at` once; closed billable minutes / team-hour buckets refuse UPDATE except retiring a version
-- (`is_current` true → false) and never DELETE; a closed or reported billing day only moves forward.

CREATE TABLE meter_events (
  event_id text PRIMARY KEY,                           -- ULID from the agent runtime
  instance_id uuid NOT NULL REFERENCES agent_instances(id),
  boot_id uuid NOT NULL, seq bigint NOT NULL CHECK (seq > 0),
  kind meter_event_kind NOT NULL,
  state instance_state NOT NULL, prev_state instance_state, reason meter_reason,
  task_id uuid,
  occurred_at timestamptz NOT NULL,                    -- VM wall clock (diagnostic)
  mono_ms bigint NOT NULL CHECK (mono_ms >= 0),
  received_at timestamptz NOT NULL DEFAULT now(),
  effective_at timestamptz,                            -- anchor + mono_ms; NULL until anchored
  release text NOT NULL, runtime text NOT NULL,
  UNIQUE (instance_id, boot_id, seq));
CREATE INDEX meter_events_fold_idx ON meter_events (instance_id, effective_at);

CREATE TABLE meter_boot_anchors (
  boot_id uuid PRIMARY KEY, instance_id uuid NOT NULL REFERENCES agent_instances(id),
  anchor_at timestamptz NOT NULL, sample_count int NOT NULL CHECK (sample_count > 0), frozen_at timestamptz,
  first_received_at timestamptz NOT NULL);

CREATE TABLE meter_dirty (
  instance_id uuid PRIMARY KEY REFERENCES agent_instances(id),
  from_effective_at timestamptz NOT NULL, marked_at timestamptz NOT NULL DEFAULT now());

CREATE TABLE meter_anomalies (
  id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  instance_id uuid NOT NULL, boot_id uuid, event_id text,
  kind text NOT NULL CHECK (kind IN ('unexpected_transition','heartbeat_state_mismatch','anchor_regression',
    'clock_skew','seq_gap_lost','payload_conflict','identity_mismatch')),
  detail jsonb NOT NULL, at timestamptz NOT NULL DEFAULT now(), resolved_at timestamptz);

CREATE TABLE working_intervals (
  id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  instance_id uuid NOT NULL REFERENCES agent_instances(id),
  started_at timestamptz NOT NULL,
  ended_at timestamptz, provisional_end timestamptz,
  task_id uuid, boot_id uuid NOT NULL,
  close_reason text,                                   -- meter_reason value | 'task_switch' | 'heartbeat_lost' | 'reboot'
  fold_version int NOT NULL DEFAULT 1 CHECK (fold_version > 0),
  CHECK (coalesce(ended_at, provisional_end) IS NULL OR coalesce(ended_at, provisional_end) >= started_at),
  EXCLUDE USING gist (instance_id WITH =, tstzrange(started_at, coalesce(ended_at, provisional_end)) WITH &&));
CREATE INDEX working_intervals_time_idx ON working_intervals (instance_id, started_at);

CREATE TABLE incidents (
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  code text NOT NULL UNIQUE CHECK (code ~ '^INC-[0-9]{4}-[0-9]{4,}$'),
  scope_kind incident_scope NOT NULL, scope_ref text,
  provider_id uuid REFERENCES providers(id),           -- set when the incident concerns one provider only
  started_at timestamptz NOT NULL, ended_at timestamptz,
  billable boolean NOT NULL DEFAULT false,
  cause text NOT NULL, declared_by text NOT NULL, declared_at timestamptz NOT NULL DEFAULT now(),
  updated_at timestamptz NOT NULL DEFAULT now(),
  CHECK (ended_at IS NULL OR ended_at >= started_at),
  CHECK (scope_kind <> 'agency' OR provider_id IS NOT NULL));
CREATE INDEX incidents_window_idx ON incidents USING gist (tstzrange(started_at, ended_at));

CREATE TABLE billable_minutes (                       -- per instance (or person) per UTC hour bucket, versioned
  instance_id uuid REFERENCES agent_instances(id),
  person_id uuid REFERENCES people(id),
  org_id uuid NOT NULL REFERENCES organizations(id),
  provider_id uuid NOT NULL REFERENCES providers(id),
  billed_via text NOT NULL DEFAULT 'self' CHECK (billed_via IN ('self','team','team_member')),
  team_member_id uuid REFERENCES team_members(id),     -- set for 'team' and 'team_member' rows
  hour_bucket timestamptz NOT NULL CHECK (extract(epoch FROM hour_bucket) % 3600 = 0),
  billing_day date NOT NULL,
  version int NOT NULL DEFAULT 1 CHECK (version > 0),
  working_seconds int NOT NULL CHECK (working_seconds BETWEEN 0 AND 3600),
  excluded_seconds int NOT NULL DEFAULT 0 CHECK (excluded_seconds BETWEEN 0 AND 3600),
  cumulative_seconds int NOT NULL CHECK (cumulative_seconds >= 0),
  billable_minutes int NOT NULL CHECK (billable_minutes >= 0 AND billable_minutes % 6 = 0),   -- 6-minute increments
  status text NOT NULL DEFAULT 'provisional' CHECK (status IN ('provisional','closed')),
  is_current boolean NOT NULL DEFAULT true,
  computed_at timestamptz NOT NULL DEFAULT now(),
  CHECK (num_nonnulls(instance_id, person_id) = 1),
  CHECK ((billed_via = 'self') = (team_member_id IS NULL)),
  CHECK (working_seconds + excluded_seconds <= 3600));
CREATE UNIQUE INDEX billable_minutes_inst_key ON billable_minutes (instance_id, hour_bucket, version) WHERE instance_id IS NOT NULL;
CREATE UNIQUE INDEX billable_minutes_person_key ON billable_minutes (person_id, org_id, hour_bucket, version) WHERE person_id IS NOT NULL;
CREATE UNIQUE INDEX billable_minutes_one_current_inst ON billable_minutes (instance_id, hour_bucket)
  WHERE is_current AND instance_id IS NOT NULL;      -- exactly one current version per bucket
CREATE UNIQUE INDEX billable_minutes_one_current_person ON billable_minutes (person_id, org_id, hour_bucket)
  WHERE is_current AND person_id IS NOT NULL;
CREATE INDEX billable_minutes_day_idx ON billable_minutes (org_id, billing_day) WHERE is_current;

CREATE TABLE team_hour_buckets (                      -- "Billed as a team": one row per team_rate engagement per UTC hour
  engagement_id uuid NOT NULL REFERENCES engagements(id),
  team_id uuid NOT NULL REFERENCES teams(id),
  org_id uuid NOT NULL REFERENCES organizations(id),
  provider_id uuid NOT NULL REFERENCES providers(id),
  hour_bucket timestamptz NOT NULL CHECK (extract(epoch FROM hour_bucket) % 3600 = 0),
  billing_day date NOT NULL,
  version int NOT NULL DEFAULT 1 CHECK (version > 0),
  union_seconds int NOT NULL DEFAULT 0 CHECK (union_seconds BETWEEN 0 AND 3600),   -- the UNION, never the sum
  cumulative_union_seconds int NOT NULL CHECK (cumulative_union_seconds >= 0),
  billable_minutes int NOT NULL CHECK (billable_minutes BETWEEN 0 AND 60 AND billable_minutes % 6 = 0),
  member_minutes jsonb NOT NULL DEFAULT '{}'::jsonb CHECK (jsonb_typeof(member_minutes) = 'object'),
  status text NOT NULL DEFAULT 'provisional' CHECK (status IN ('provisional','closed')),
  is_current boolean NOT NULL DEFAULT true,
  computed_at timestamptz NOT NULL DEFAULT now(),
  PRIMARY KEY (engagement_id, hour_bucket, version));
CREATE UNIQUE INDEX team_hour_one_current ON team_hour_buckets (engagement_id, hour_bucket) WHERE is_current;
CREATE INDEX team_hour_day_idx ON team_hour_buckets (org_id, billing_day) WHERE is_current;

CREATE TABLE billing_days (
  instance_id uuid REFERENCES agent_instances(id),
  person_id uuid REFERENCES people(id),
  team_engagement_id uuid REFERENCES engagements(id),  -- team engagements bill one day line for the team
  org_id uuid NOT NULL REFERENCES organizations(id),
  provider_id uuid NOT NULL REFERENCES providers(id),
  billing_day date NOT NULL,
  status billing_day_status NOT NULL DEFAULT 'open',
  version int NOT NULL DEFAULT 1 CHECK (version > 0),
  working_seconds int NOT NULL DEFAULT 0 CHECK (working_seconds >= 0),
  total_minutes int NOT NULL DEFAULT 0 CHECK (total_minutes >= 0 AND total_minutes % 6 = 0),   -- nearest 6 min per day
  closed_at timestamptz, reported_in uuid,             -- FK usage_reports (#13)
  CHECK (num_nonnulls(instance_id, person_id, team_engagement_id) = 1),
  CHECK ((status = 'open') = (closed_at IS NULL)),
  CHECK (status <> 'reported' OR reported_in IS NOT NULL));
CREATE UNIQUE INDEX billing_days_inst_key ON billing_days (instance_id, billing_day) WHERE instance_id IS NOT NULL;
CREATE UNIQUE INDEX billing_days_person_key ON billing_days (person_id, org_id, billing_day) WHERE person_id IS NOT NULL;
CREATE UNIQUE INDEX billing_days_team_key ON billing_days (team_engagement_id, billing_day) WHERE team_engagement_id IS NOT NULL;
CREATE INDEX billing_days_open_idx ON billing_days (org_id, billing_day) WHERE status = 'open';

-- ---------------------------------------------------------------------------------------------------
-- Views (security_invoker: the caller's RLS applies)

CREATE VIEW team_member_day_minutes WITH (security_invoker = true) AS   -- "Billed per member": minutes per member per day
SELECT bm.org_id, bm.provider_id, e.id AS engagement_id, e.team_id, bm.team_member_id, bm.billing_day,
       SUM(bm.billable_minutes) AS minutes
FROM billable_minutes bm JOIN agent_instances ai ON ai.id = bm.instance_id JOIN engagements e ON e.id = ai.engagement_id
WHERE bm.is_current AND bm.billed_via = 'team_member' GROUP BY 1, 2, 3, 4, 5, 6
UNION ALL
SELECT bm.org_id, bm.provider_id, em.engagement_id, e.team_id, bm.team_member_id, bm.billing_day, SUM(bm.billable_minutes)
FROM billable_minutes bm JOIN engagement_members em ON em.person_id = bm.person_id AND em.team_member_id = bm.team_member_id
JOIN engagements e ON e.id = em.engagement_id
WHERE bm.is_current AND bm.billed_via = 'team_member' AND bm.person_id IS NOT NULL GROUP BY 1, 2, 3, 4, 5, 6;

CREATE VIEW weekly_instance_minutes WITH (security_invoker = true) AS   -- R5 (billing spec §6.7)
SELECT bm.instance_id, (date_trunc('week', bm.billing_day::timestamp))::date AS week_start,
       SUM(bm.billable_minutes) AS minutes
FROM billable_minutes bm WHERE bm.is_current AND bm.instance_id IS NOT NULL GROUP BY 1, 2;

CREATE VIEW engagement_day_minutes WITH (security_invoker = true) AS    -- what a usage report must carry (billing §10.2)
SELECT ai.engagement_id, bm.billing_day, SUM(bm.billable_minutes) AS minutes, 'instance_minutes'::text AS unit
FROM billable_minutes bm JOIN agent_instances ai ON ai.id = bm.instance_id
JOIN engagements e ON e.id = ai.engagement_id AND e.team_id IS NULL
WHERE bm.is_current GROUP BY 1, 2
UNION ALL                                             -- team_rate teams: team-minutes
SELECT t.engagement_id, t.billing_day, SUM(t.billable_minutes), 'team_minutes'
FROM team_hour_buckets t WHERE t.is_current GROUP BY 1, 2
UNION ALL                                             -- per_member teams: member minutes
SELECT m.engagement_id, m.billing_day, SUM(m.minutes), 'member_minutes'
FROM team_member_day_minutes m JOIN engagements e ON e.id = m.engagement_id AND e.team_billing_mode = 'per_member'
GROUP BY 1, 2
UNION ALL                                             -- human engagements: approved human minutes
SELECT em.engagement_id, bm.billing_day, SUM(bm.billable_minutes), 'human_minutes'
FROM billable_minutes bm JOIN engagement_members em ON em.person_id = bm.person_id
JOIN engagements e ON e.id = em.engagement_id AND e.kind = 'human'
WHERE bm.is_current AND bm.person_id IS NOT NULL GROUP BY 1, 2;

-- ---------------------------------------------------------------------------------------------------
-- Guards

CREATE TRIGGER t_upd BEFORE UPDATE ON incidents FOR EACH ROW EXECUTE FUNCTION set_updated_at();

CREATE FUNCTION meter_events_guard() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  IF TG_OP = 'DELETE' THEN
    RAISE EXCEPTION 'meter_events is append-only: DELETE refused';
  END IF;
  IF (to_jsonb(NEW) - 'effective_at') IS DISTINCT FROM (to_jsonb(OLD) - 'effective_at')
     OR (OLD.effective_at IS NOT NULL AND NEW.effective_at IS DISTINCT FROM OLD.effective_at) THEN
    RAISE EXCEPTION 'a meter event is immutable; only effective_at is set, once, when its boot is anchored';
  END IF;
  RETURN NEW;
END $$;
CREATE TRIGGER meter_events_append_only BEFORE UPDATE OR DELETE ON meter_events
  FOR EACH ROW EXECUTE FUNCTION meter_events_guard();

-- closed rollup rows refuse every change but retiring the version; no row is ever deleted
CREATE FUNCTION rollup_rows_immutable() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  IF TG_OP = 'DELETE' THEN
    RAISE EXCEPTION '% rows are never deleted (billing evidence)', TG_TABLE_NAME;
  END IF;
  IF OLD.status = 'closed' AND ((to_jsonb(NEW) - 'is_current') IS DISTINCT FROM (to_jsonb(OLD) - 'is_current')
                                OR (OLD.is_current = false AND NEW.is_current = true)) THEN
    RAISE EXCEPTION 'a closed % row is immutable: post a new version (only is_current true → false is allowed)',
      TG_TABLE_NAME;
  END IF;
  RETURN NEW;
END $$;
CREATE TRIGGER billable_minutes_immutable BEFORE UPDATE OR DELETE ON billable_minutes
  FOR EACH ROW EXECUTE FUNCTION rollup_rows_immutable();
CREATE TRIGGER team_hour_buckets_immutable BEFORE UPDATE OR DELETE ON team_hour_buckets
  FOR EACH ROW EXECUTE FUNCTION rollup_rows_immutable();

-- billing days only move forward: open → closed → reported (a late event reopens nothing: it becomes a new version)
CREATE FUNCTION billing_days_forward() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  IF TG_OP = 'DELETE' THEN
    RAISE EXCEPTION 'billing_days rows are never deleted';
  END IF;
  IF (OLD.status = 'closed' AND NEW.status = 'open') OR (OLD.status = 'reported' AND NEW.status <> 'reported') THEN
    RAISE EXCEPTION 'billing day % cannot go back from % to %', OLD.billing_day, OLD.status, NEW.status;
  END IF;
  IF OLD.status <> 'open' AND (NEW.total_minutes, NEW.working_seconds, NEW.version)
       IS DISTINCT FROM (OLD.total_minutes, OLD.working_seconds, OLD.version) THEN
    RAISE EXCEPTION 'a closed billing day keeps its minutes; late events become an adjustment version';
  END IF;
  RETURN NEW;
END $$;
CREATE TRIGGER billing_days_forward BEFORE UPDATE OR DELETE ON billing_days
  FOR EACH ROW EXECUTE FUNCTION billing_days_forward();

-- rollup rows carry the org and provider of their instance / engagement / person
CREATE FUNCTION metering_owner_guard() RETURNS trigger
  LANGUAGE plpgsql SECURITY DEFINER SET search_path = public, pg_temp AS $$
DECLARE
  j jsonb := to_jsonb(NEW);
  o uuid;
  p uuid;
BEGIN
  IF j ->> 'instance_id' IS NOT NULL THEN
    SELECT org_id, provider_id INTO o, p FROM agent_instances WHERE id = (j ->> 'instance_id')::uuid;
  ELSIF coalesce(j ->> 'team_engagement_id', j ->> 'engagement_id') IS NOT NULL THEN
    SELECT org_id, provider_id INTO o, p FROM engagements
     WHERE id = coalesce(j ->> 'team_engagement_id', j ->> 'engagement_id')::uuid;
  ELSIF j ->> 'person_id' IS NOT NULL THEN
    p := catalogue_subject_provider('person', (j ->> 'person_id')::uuid);
    o := NEW.org_id;
  END IF;
  IF NEW.org_id IS DISTINCT FROM o OR NEW.provider_id IS DISTINCT FROM p THEN
    RAISE EXCEPTION '% row names org % / provider %, but its subject belongs to org % / provider %',
      TG_TABLE_NAME, NEW.org_id, NEW.provider_id, o, p;
  END IF;
  RETURN NEW;
END $$;
CREATE TRIGGER t_owner BEFORE INSERT ON billable_minutes FOR EACH ROW EXECUTE FUNCTION metering_owner_guard();
CREATE TRIGGER t_owner BEFORE INSERT ON team_hour_buckets FOR EACH ROW EXECUTE FUNCTION metering_owner_guard();
CREATE TRIGGER t_owner BEFORE INSERT ON billing_days FOR EACH ROW EXECUTE FUNCTION metering_owner_guard();

-- team-hour buckets exist only for "Billed as a team" engagements of that team (one mode per engagement)
CREATE FUNCTION team_hour_buckets_mode_guard() RETURNS trigger
  LANGUAGE plpgsql SECURITY DEFINER SET search_path = public, pg_temp AS $$
BEGIN
  IF NOT EXISTS (SELECT 1 FROM engagements e WHERE e.id = NEW.engagement_id AND e.team_id = NEW.team_id
                   AND e.team_billing_mode = 'team_rate') THEN
    RAISE EXCEPTION 'team-hour buckets belong to a team_rate engagement of that team (Q-T2)';
  END IF;
  RETURN NEW;
END $$;
CREATE TRIGGER t_mode BEFORE INSERT ON team_hour_buckets FOR EACH ROW EXECUTE FUNCTION team_hour_buckets_mode_guard();

-- ---------------------------------------------------------------------------------------------------
-- Row-level security and grants. meter_events, anchors, dirty set, anomalies and working intervals carry no
-- tenant key (data-model §8: "via instance → app checks"): the instance role may only append meter events.

ALTER TABLE incidents ENABLE ROW LEVEL SECURITY;
CREATE POLICY provider_isolation ON incidents FOR SELECT TO ever_ops_app   -- provider-scoped incidents, read only
  USING (provider_id = ANY (app_provider_ids()));
ALTER TABLE billable_minutes ENABLE ROW LEVEL SECURITY;
CREATE POLICY shared_isolation ON billable_minutes FOR SELECT TO ever_ops_app
  USING (org_id = ANY (app_org_ids()) OR provider_id = ANY (app_provider_ids()));
ALTER TABLE team_hour_buckets ENABLE ROW LEVEL SECURITY;
CREATE POLICY shared_isolation ON team_hour_buckets FOR SELECT TO ever_ops_app
  USING (org_id = ANY (app_org_ids()) OR provider_id = ANY (app_provider_ids()));
ALTER TABLE billing_days ENABLE ROW LEVEL SECURITY;
CREATE POLICY shared_isolation ON billing_days FOR SELECT TO ever_ops_app
  USING (org_id = ANY (app_org_ids()) OR provider_id = ANY (app_provider_ids()));

GRANT INSERT ON meter_events TO ever_ops_app;
GRANT SELECT ON incidents, billable_minutes, team_hour_buckets, billing_days TO ever_ops_app;
GRANT SELECT ON team_member_day_minutes, weekly_instance_minutes, engagement_day_minutes TO ever_ops_app, ever_ops_worker, ever_ops_ro;
