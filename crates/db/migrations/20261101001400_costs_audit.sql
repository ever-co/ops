-- SPDX-License-Identifier: Apache-2.0
-- Ever Ops migration #15 (data-model §7): costs — LLM usage per instance-hour (from Ever One's Inference API), Ever
-- One's hourly cost-report rows (EVIDENCE only, never booked: only the signed CostStatement is booked), the
-- machine-cost view, operators' loaded cost rates (provider-entered) — and the audit trail (data-model §4.10).
-- RLS and grants at the end.

CREATE TABLE llm_usage_hourly (                       -- filled hourly from Ever One's Inference API usage read
  instance_id uuid NOT NULL REFERENCES agent_instances(id),
  provider_id uuid NOT NULL,                           -- the agency (for its margin report); = the instance's (trigger)
  hour_bucket timestamptz NOT NULL CHECK (extract(epoch FROM hour_bucket) % 3600 = 0),
  model text NOT NULL, vendor text NOT NULL,
  requests int NOT NULL CHECK (requests >= 0), input_tokens bigint NOT NULL CHECK (input_tokens >= 0),
  cache_read_tokens bigint NOT NULL CHECK (cache_read_tokens >= 0),
  cache_write_tokens bigint NOT NULL CHECK (cache_write_tokens >= 0), output_tokens bigint NOT NULL CHECK (output_tokens >= 0),
  cost_micro_usd bigint NOT NULL CHECK (cost_micro_usd >= 0),
  PRIMARY KEY (instance_id, hour_bucket, model));

CREATE TABLE platform_cost_hours (                   -- EVIDENCE only: Ever One's hourly cost-report rows
  instance_id uuid NOT NULL REFERENCES agent_instances(id),
  provider_id uuid NOT NULL REFERENCES providers(id),
  hour_bucket timestamptz NOT NULL CHECK (extract(epoch FROM hour_bucket) % 3600 = 0),
  compute_minor bigint NOT NULL DEFAULT 0, volume_minor bigint NOT NULL DEFAULT 0, ipv4_minor bigint NOT NULL DEFAULT 0,
  object_storage_minor bigint NOT NULL DEFAULT 0, traffic_minor bigint NOT NULL DEFAULT 0, inference_minor bigint NOT NULL DEFAULT 0,
  currency char(3) NOT NULL DEFAULT 'EUR',             -- Ever One reports est_cost_eur
  fetched_at timestamptz NOT NULL DEFAULT now(),
  PRIMARY KEY (instance_id, hour_bucket));

CREATE VIEW machine_cost_hourly WITH (security_invoker = true) AS
SELECT m.id AS machine_id, g.hour_bucket, m.cost_minor_per_hour
FROM machines m
CROSS JOIN LATERAL generate_series(date_trunc('hour', m.created_at),
                                   date_trunc('hour', coalesce(m.destroyed_at, now())),
                                   interval '1 hour') AS g(hour_bucket);

CREATE TABLE operator_cost_rates (                    -- provider-entered; that provider and Ever Ops finance only
  provider_id uuid NOT NULL REFERENCES providers(id),
  person_id uuid NOT NULL REFERENCES people(id),
  valid_from timestamptz NOT NULL, valid_until timestamptz,
  loaded_cost_minor_per_hour bigint NOT NULL CHECK (loaded_cost_minor_per_hour >= 0),
  PRIMARY KEY (person_id, valid_from),
  CHECK (valid_until IS NULL OR valid_until > valid_from),
  EXCLUDE USING gist (person_id WITH =, tstzrange(valid_from, valid_until) WITH &&));

CREATE TABLE audit_events (
  id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  at timestamptz NOT NULL DEFAULT now(),
  org_id uuid,                                         -- NULL for platform-level events
  provider_id uuid,                                    -- set when the event concerns a provider
  actor_kind text NOT NULL CHECK (actor_kind IN ('user','staff','operator','provider_member','instance','worker',
                                                 'webhook','platform','system')),
  actor_id text NOT NULL,
  scope text,
  action text NOT NULL,
  target_kind text NOT NULL, target_id text NOT NULL,
  before jsonb, after jsonb, reason text,
  severity text NOT NULL DEFAULT 'info' CHECK (severity IN ('info','notice','high')),
  request_id text, ip inet);
CREATE INDEX audit_events_org_time_idx ON audit_events (org_id, at DESC);
CREATE INDEX audit_events_provider_time_idx ON audit_events (provider_id, at DESC) WHERE provider_id IS NOT NULL;
CREATE INDEX audit_events_target_idx ON audit_events (target_kind, target_id, at DESC);
CREATE TRIGGER audit_events_append_only BEFORE UPDATE OR DELETE ON audit_events
  FOR EACH ROW EXECUTE FUNCTION refuse_mutation();

-- cost rows carry their instance's provider; an operator's rate is entered by that operator's provider
CREATE FUNCTION cost_rows_guard() RETURNS trigger
  LANGUAGE plpgsql SECURITY DEFINER SET search_path = public, pg_temp AS $$
DECLARE
  j jsonb := to_jsonb(NEW);
BEGIN
  IF j ? 'instance_id' THEN
    PERFORM assert_same_provider(NEW.provider_id,
      (SELECT provider_id FROM agent_instances WHERE id = (j ->> 'instance_id')::uuid), 'instance');
  END IF;
  IF j ? 'person_id' THEN
    PERFORM assert_same_provider(NEW.provider_id, catalogue_subject_provider('person', (j ->> 'person_id')::uuid), 'person');
  END IF;
  RETURN NEW;
END $$;
CREATE TRIGGER t_guard BEFORE INSERT OR UPDATE ON llm_usage_hourly FOR EACH ROW EXECUTE FUNCTION cost_rows_guard();
CREATE TRIGGER t_guard BEFORE INSERT OR UPDATE ON platform_cost_hours FOR EACH ROW EXECUTE FUNCTION cost_rows_guard();
CREATE TRIGGER t_guard BEFORE INSERT OR UPDATE ON operator_cost_rates FOR EACH ROW EXECUTE FUNCTION cost_rows_guard();

-- ---------------------------------------------------------------------------------------------------
-- Row-level security and grants: margins are the provider's own (+ staff); audit is read by the customer for its org
-- and by the provider for itself; the app appends audit rows only inside its own scope (platform events: system pool).

ALTER TABLE llm_usage_hourly ENABLE ROW LEVEL SECURITY;
CREATE POLICY provider_isolation ON llm_usage_hourly FOR SELECT TO ever_ops_app USING (provider_id = ANY (app_provider_ids()));
ALTER TABLE platform_cost_hours ENABLE ROW LEVEL SECURITY;
CREATE POLICY provider_isolation ON platform_cost_hours FOR SELECT TO ever_ops_app USING (provider_id = ANY (app_provider_ids()));
ALTER TABLE operator_cost_rates ENABLE ROW LEVEL SECURITY;
CREATE POLICY provider_isolation ON operator_cost_rates FOR ALL TO ever_ops_app
  USING (provider_id = ANY (app_provider_ids())) WITH CHECK (provider_id = ANY (app_provider_ids()));
ALTER TABLE audit_events ENABLE ROW LEVEL SECURITY;
CREATE POLICY shared_isolation ON audit_events FOR SELECT TO ever_ops_app
  USING (org_id = ANY (app_org_ids()) OR provider_id = ANY (app_provider_ids()));
CREATE POLICY shared_isolation_append ON audit_events FOR INSERT TO ever_ops_app
  WITH CHECK (org_id = ANY (app_org_ids()) OR provider_id = ANY (app_provider_ids()));

GRANT SELECT ON llm_usage_hourly, platform_cost_hours TO ever_ops_app;
GRANT SELECT, INSERT, UPDATE ON operator_cost_rates TO ever_ops_app;
GRANT SELECT, INSERT ON audit_events TO ever_ops_app;
