-- SPDX-License-Identifier: Apache-2.0
-- Ever Ops migration #10 (data-model §7): fleet — the Ever One machine read-model, agent instances (with
-- `team_member_ref`, the frozen `managed` flag and export → verify → destroy), state transitions, enrollment tokens,
-- operator assignments — and connectivity — client tool connections, their ciphertext secrets and routes
-- (data-model §4.4, §4.5). RLS and grants at the end.
--
-- Constraints beyond the data model's prose (docs/data-model-implementation.md): an instance belongs to its engagement's org
-- and provider, never to a human-only engagement, fills a seat of the engagement's team when it is a team engagement
-- (and only then), starts only on an `available` release of its own agent, and freezes `managed` from that seat or
-- profile at insert; assignments name a certified operator of the provider and never make a lead operator for an
-- automated instance; routes copy their engagement / team / org / provider from the instance and stay immutable.

CREATE TABLE machines (                               -- read-model of Ever One Provisioner records (D11)
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  platform_machine_id text NOT NULL UNIQUE,            -- Ever One's id (the only key Ever Ops uses in API calls)
  backend machine_backend NOT NULL,
  backend_ref text NOT NULL,                           -- staff display only
  region text NOT NULL,
  server_type text NOT NULL,
  image text NOT NULL,
  isolation text NOT NULL DEFAULT 'sandbox' CHECK (isolation IN ('sandbox','vm')),
  tailscale_node_id text, fleet_node_id text,
  cost_minor_per_hour bigint NOT NULL DEFAULT 0 CHECK (cost_minor_per_hour >= 0),   -- Ever One cost (margin report)
  state text NOT NULL CHECK (state IN ('creating','running','stopped','hibernated','unhealthy','quarantined','deleted',
                                       'failed')),
  last_event_at timestamptz,
  created_at timestamptz NOT NULL DEFAULT now(), destroyed_at timestamptz,
  UNIQUE (backend, backend_ref));

CREATE TABLE agent_instances (
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  org_id uuid NOT NULL REFERENCES organizations(id),
  provider_id uuid NOT NULL REFERENCES providers(id),  -- = engagement's provider = profile's provider (trigger)
  engagement_id uuid NOT NULL REFERENCES engagements(id),
  agent_profile_id uuid NOT NULL REFERENCES agent_profiles(id),
  team_member_ref uuid REFERENCES team_members(id),    -- the team seat this instance fills (teams-spec §7)
  release_id uuid NOT NULL REFERENCES agent_releases(id),
  machine_id uuid REFERENCES machines(id),
  inference_registration_ref text,
  managed boolean NOT NULL DEFAULT true,               -- frozen at insert from the seat / profile
  workspace_export_id text,                            -- Ever One export id; the export lives in Ever One
  workspace_export_verified_at timestamptz,            -- Ever One's export.verified — required before destroy
  destroy_approval_refs uuid[] NOT NULL DEFAULT '{}',  -- pending_actions confirmations (two inside retention)
  cert_serial text,
  ordinal int NOT NULL CHECK (ordinal > 0),
  display_name text,
  state instance_state NOT NULL DEFAULT 'requested',
  state_reason meter_reason,
  state_changed_at timestamptz NOT NULL DEFAULT now(),
  runtime text NOT NULL CHECK (runtime IN ('claude-code','codex','openclaw','openhands','ever-zero')),
  openbao_role text,
  last_heartbeat_at timestamptz,
  is_trial boolean NOT NULL DEFAULT false,
  archived_at timestamptz,
  created_at timestamptz NOT NULL DEFAULT now(), updated_at timestamptz NOT NULL DEFAULT now(),
  UNIQUE (org_id, agent_profile_id, ordinal),
  CONSTRAINT agent_instances_destroy_after_export CHECK (state <> 'destroyed' OR workspace_export_verified_at IS NOT NULL),
  CHECK (workspace_export_verified_at IS NULL OR workspace_export_id IS NOT NULL));
CREATE INDEX agent_instances_org_state_idx ON agent_instances (org_id, state);
CREATE INDEX agent_instances_provider_state_idx ON agent_instances (provider_id, state);
CREATE INDEX agent_instances_live_idx ON agent_instances (state) WHERE state IN ('working','waiting','ready');
CREATE INDEX agent_instances_team_idx ON agent_instances (engagement_id, team_member_ref) WHERE team_member_ref IS NOT NULL;

CREATE TABLE instance_state_transitions (             -- control-plane history (meter has its own events); append-only
  id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  instance_id uuid NOT NULL REFERENCES agent_instances(id),
  org_id uuid NOT NULL,                                -- = the instance's (trigger)
  provider_id uuid NOT NULL,                           -- = the instance's (trigger)
  from_state instance_state, to_state instance_state NOT NULL, reason meter_reason,
  actor text NOT NULL CHECK (actor IN ('worker','instance','platform') OR actor ~ '^user:[0-9a-f-]{36}$'),
  at timestamptz NOT NULL DEFAULT now());
CREATE INDEX ist_instance_idx ON instance_state_transitions (instance_id, at DESC);
CREATE TRIGGER ist_append_only BEFORE UPDATE OR DELETE ON instance_state_transitions
  FOR EACH ROW EXECUTE FUNCTION refuse_mutation();

CREATE TABLE enrollment_tokens (
  token_sha256 bytea PRIMARY KEY CHECK (length(token_sha256) = 32),
  instance_id uuid NOT NULL REFERENCES agent_instances(id),
  expires_at timestamptz NOT NULL, used_at timestamptz,
  created_at timestamptz NOT NULL DEFAULT now(),
  CHECK (expires_at > created_at));

CREATE TABLE assignments (                            -- operators ↔ instances over time
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  instance_id uuid NOT NULL REFERENCES agent_instances(id),
  org_id uuid NOT NULL,                                -- = the instance's (trigger)
  provider_id uuid NOT NULL,                           -- = the instance's (trigger)
  operator_person_id uuid NOT NULL REFERENCES people(id),   -- a certified operator of this provider (trigger)
  role assignment_role NOT NULL,
  active_during tstzrange NOT NULL CHECK (NOT isempty(active_during) AND NOT lower_inf(active_during)),
  assigned_by uuid REFERENCES users(id),
  EXCLUDE USING gist (instance_id WITH =, role WITH =, active_during WITH &&) WHERE (role = 'lead_operator'));
CREATE INDEX assignments_operator_idx ON assignments USING gist (operator_person_id, active_during);

CREATE TABLE connections (                            -- client tool installs, per org
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  org_id uuid NOT NULL REFERENCES organizations(id),
  kind connection_kind NOT NULL,
  external_account_id text NOT NULL,
  display_name text NOT NULL,
  provider_app_id uuid,                                -- gateway.provider_apps (plugin schema; no core FK)
  owner_provider_id uuid REFERENCES providers(id),     -- provider-branded connections only (gateway §0A)
  audience text NOT NULL DEFAULT 'customer' CHECK (audience IN ('customer','provider_internal')),
  scopes text[] NOT NULL DEFAULT '{}',
  status text NOT NULL DEFAULT 'active' CHECK (status IN ('pending','active','revoked','error')),
  installed_by uuid REFERENCES users(id),
  created_at timestamptz NOT NULL DEFAULT now(), updated_at timestamptz NOT NULL DEFAULT now(),
  revoked_at timestamptz,
  UNIQUE (kind, external_account_id, org_id),
  CHECK ((status = 'revoked') = (revoked_at IS NOT NULL)));

CREATE TABLE connection_secrets (                     -- one model: ciphertext under a KEK held in OpenBao
  connection_id uuid PRIMARY KEY REFERENCES connections(id),
  ciphertext bytea NOT NULL, nonce bytea NOT NULL,
  wrapped_dek bytea NOT NULL, kek_version int NOT NULL CHECK (kek_version > 0),
  expires_at timestamptz, refresh_after timestamptz, updated_at timestamptz NOT NULL DEFAULT now());

CREATE TABLE routes (                                 -- connection target ↔ instance (one provider per route)
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  org_id uuid NOT NULL,                                -- = the instance's = the connection's (trigger)
  provider_id uuid NOT NULL,                           -- = the instance's (trigger)
  connection_id uuid NOT NULL REFERENCES connections(id),
  instance_id uuid NOT NULL REFERENCES agent_instances(id),
  engagement_id uuid NOT NULL REFERENCES engagements(id), team_id uuid REFERENCES teams(id),   -- denormalised, immutable
  is_primary boolean NOT NULL DEFAULT false,
  target text NOT NULL,
  filters jsonb NOT NULL DEFAULT '{}'::jsonb CHECK (jsonb_typeof(filters) = 'object'),
  active boolean NOT NULL DEFAULT true,
  created_at timestamptz NOT NULL DEFAULT now(),
  UNIQUE (connection_id, target, instance_id));
CREATE INDEX routes_lookup_idx ON routes (connection_id, target) WHERE active;

-- ---------------------------------------------------------------------------------------------------
-- Guards

CREATE TRIGGER t_upd BEFORE UPDATE ON agent_instances FOR EACH ROW EXECUTE FUNCTION set_updated_at();
CREATE TRIGGER t_upd BEFORE UPDATE ON connections FOR EACH ROW EXECUTE FUNCTION set_updated_at();
CREATE TRIGGER t_upd BEFORE UPDATE ON connection_secrets FOR EACH ROW EXECUTE FUNCTION set_updated_at();

CREATE FUNCTION agent_instances_guard() RETURNS trigger
  LANGUAGE plpgsql SECURITY DEFINER SET search_path = public, pg_temp AS $$
DECLARE
  e engagements%ROWTYPE;
  seat team_members%ROWTYPE;
  rel agent_releases%ROWTYPE;
BEGIN
  IF TG_OP = 'UPDATE' THEN
    IF (NEW.org_id, NEW.provider_id, NEW.engagement_id, NEW.agent_profile_id, NEW.team_member_ref, NEW.managed,
        NEW.ordinal, NEW.is_trial)
       IS DISTINCT FROM (OLD.org_id, OLD.provider_id, OLD.engagement_id, OLD.agent_profile_id, OLD.team_member_ref,
        OLD.managed, OLD.ordinal, OLD.is_trial) THEN
      RAISE EXCEPTION 'an instance never changes its engagement, agent, team seat, managed flag or ordinal';
    END IF;
    IF NEW.release_id IS DISTINCT FROM OLD.release_id
       AND NOT EXISTS (SELECT 1 FROM agent_releases r WHERE r.id = NEW.release_id
                         AND r.agent_profile_id = NEW.agent_profile_id AND r.status = 'available') THEN
      RAISE EXCEPTION 'an instance upgrades only to an available release of its own agent';
    END IF;
    IF NEW.state IS DISTINCT FROM OLD.state THEN
      NEW.state_changed_at := now();
    END IF;
    RETURN NEW;
  END IF;
  SELECT * INTO e FROM engagements WHERE id = NEW.engagement_id;
  IF NOT FOUND THEN
    RAISE EXCEPTION 'engagement % does not exist', NEW.engagement_id;
  END IF;
  NEW.org_id := coalesce(NEW.org_id, e.org_id);
  NEW.provider_id := coalesce(NEW.provider_id, e.provider_id);
  IF NEW.org_id IS DISTINCT FROM e.org_id OR NEW.provider_id IS DISTINCT FROM e.provider_id THEN
    RAISE EXCEPTION 'instance names another org / provider than engagement %', e.code;
  END IF;
  IF e.kind = 'human' THEN
    RAISE EXCEPTION 'engagement % is human-only: it has no instances (Q-M7)', e.code;
  END IF;
  PERFORM assert_same_provider(NEW.provider_id, catalogue_subject_provider('agent', NEW.agent_profile_id),
                               'agent ' || NEW.agent_profile_id);
  SELECT * INTO rel FROM agent_releases WHERE id = NEW.release_id;
  IF rel.agent_profile_id IS DISTINCT FROM NEW.agent_profile_id THEN
    RAISE EXCEPTION 'release % is not a release of agent %', NEW.release_id, NEW.agent_profile_id;
  END IF;
  IF rel.status <> 'available' THEN
    RAISE EXCEPTION 'release % is %: no instance starts on an unbuilt or blocked agent', rel.version, rel.status;
  END IF;
  IF e.kind = 'team' THEN
    SELECT * INTO seat FROM team_members WHERE id = NEW.team_member_ref;
    IF NOT FOUND OR seat.team_id IS DISTINCT FROM e.team_id OR seat.agent_profile_id IS DISTINCT FROM NEW.agent_profile_id THEN
      RAISE EXCEPTION 'a team engagement''s instance fills an agent seat of its team (team_member_ref)';
    END IF;
    NEW.managed := seat.managed;
  ELSE
    IF NEW.team_member_ref IS NOT NULL THEN
      RAISE EXCEPTION 'only a team engagement''s instance names a team seat';
    END IF;
    SELECT managed INTO NEW.managed FROM agent_profiles WHERE id = NEW.agent_profile_id;
  END IF;
  RETURN NEW;
END $$;
CREATE TRIGGER t_guard BEFORE INSERT OR UPDATE ON agent_instances FOR EACH ROW EXECUTE FUNCTION agent_instances_guard();

-- Rows hanging off an instance carry the instance's org and provider (filled on insert, checked always).
CREATE FUNCTION instance_child_guard() RETURNS trigger
  LANGUAGE plpgsql SECURITY DEFINER SET search_path = public, pg_temp AS $$
DECLARE
  i agent_instances%ROWTYPE;
BEGIN
  SELECT * INTO i FROM agent_instances WHERE id = NEW.instance_id;
  IF NOT FOUND THEN
    RAISE EXCEPTION 'instance % does not exist', NEW.instance_id;
  END IF;
  IF TG_OP = 'INSERT' THEN
    NEW.org_id := coalesce(NEW.org_id, i.org_id);
    NEW.provider_id := coalesce(NEW.provider_id, i.provider_id);
  END IF;
  IF NEW.org_id IS DISTINCT FROM i.org_id OR NEW.provider_id IS DISTINCT FROM i.provider_id THEN
    RAISE EXCEPTION '% row names org % / provider %, but instance % is org % / provider %',
      TG_TABLE_NAME, NEW.org_id, NEW.provider_id, i.id, i.org_id, i.provider_id;
  END IF;
  RETURN NEW;
END $$;
CREATE TRIGGER t_child BEFORE INSERT OR UPDATE ON instance_state_transitions
  FOR EACH ROW EXECUTE FUNCTION instance_child_guard();
CREATE TRIGGER t_child BEFORE INSERT OR UPDATE ON assignments FOR EACH ROW EXECUTE FUNCTION instance_child_guard();

CREATE FUNCTION assignments_guard() RETURNS trigger
  LANGUAGE plpgsql SECURITY DEFINER SET search_path = public, pg_temp AS $$
DECLARE
  i agent_instances%ROWTYPE;
BEGIN
  SELECT * INTO i FROM agent_instances WHERE id = NEW.instance_id;
  IF NEW.role = 'lead_operator' AND NOT i.managed THEN
    RAISE EXCEPTION 'instance % is automated: it has no lead operator (Q-T1)', i.id;
  END IF;
  PERFORM assert_same_provider(NEW.provider_id, catalogue_subject_provider('person', NEW.operator_person_id),
                               'operator ' || NEW.operator_person_id);
  IF NOT EXISTS (SELECT 1 FROM operator_certifications c
                  WHERE c.person_id = NEW.operator_person_id AND c.agent_profile_id = i.agent_profile_id
                    AND c.provider_id = NEW.provider_id AND c.revoked_at IS NULL) THEN
    RAISE EXCEPTION 'operator % holds no live certification for this agent', NEW.operator_person_id;
  END IF;
  RETURN NEW;
END $$;
CREATE TRIGGER t_guard BEFORE INSERT OR UPDATE ON assignments FOR EACH ROW EXECUTE FUNCTION assignments_guard();

CREATE FUNCTION connections_guard() RETURNS trigger
  LANGUAGE plpgsql AS $$
BEGIN
  IF TG_OP = 'UPDATE' AND (NEW.org_id, NEW.kind, NEW.external_account_id)
       IS DISTINCT FROM (OLD.org_id, OLD.kind, OLD.external_account_id) THEN
    RAISE EXCEPTION 'a connection never changes its org, tool or external account';
  END IF;
  RETURN NEW;
END $$;
CREATE TRIGGER t_guard BEFORE INSERT OR UPDATE ON connections FOR EACH ROW EXECUTE FUNCTION connections_guard();

CREATE FUNCTION routes_guard() RETURNS trigger
  LANGUAGE plpgsql SECURITY DEFINER SET search_path = public, pg_temp AS $$
DECLARE
  i agent_instances%ROWTYPE;
  team uuid;
BEGIN
  IF TG_OP = 'UPDATE' THEN
    IF (NEW.org_id, NEW.provider_id, NEW.connection_id, NEW.instance_id, NEW.engagement_id, NEW.team_id, NEW.target)
       IS DISTINCT FROM (OLD.org_id, OLD.provider_id, OLD.connection_id, OLD.instance_id, OLD.engagement_id,
                         OLD.team_id, OLD.target) THEN
      RAISE EXCEPTION 'a route is immutable except is_primary, filters and active (gateway §3.1)';
    END IF;
    RETURN NEW;
  END IF;
  SELECT * INTO i FROM agent_instances WHERE id = NEW.instance_id;
  SELECT team_id INTO team FROM engagements WHERE id = i.engagement_id;
  NEW.org_id := coalesce(NEW.org_id, i.org_id);
  NEW.provider_id := coalesce(NEW.provider_id, i.provider_id);
  NEW.engagement_id := coalesce(NEW.engagement_id, i.engagement_id);
  NEW.team_id := coalesce(NEW.team_id, team);
  IF (NEW.org_id, NEW.provider_id, NEW.engagement_id) IS DISTINCT FROM (i.org_id, i.provider_id, i.engagement_id)
     OR NEW.team_id IS DISTINCT FROM team THEN
    RAISE EXCEPTION 'route names another org / provider / engagement / team than instance %', i.id;
  END IF;
  IF NOT EXISTS (SELECT 1 FROM connections c WHERE c.id = NEW.connection_id AND c.org_id = i.org_id) THEN
    RAISE EXCEPTION 'connection % is not a connection of the instance''s customer', NEW.connection_id;
  END IF;
  RETURN NEW;
END $$;
CREATE TRIGGER t_guard BEFORE INSERT OR UPDATE ON routes FOR EACH ROW EXECUTE FUNCTION routes_guard();

-- ---------------------------------------------------------------------------------------------------
-- Row-level security and grants. machines, enrollment_tokens and connection_secrets have no tenant key and
-- no app grant (worker / gateway only; connection_secrets: "none for ever_ops_app", data-model §8).

ALTER TABLE agent_instances ENABLE ROW LEVEL SECURITY;
CREATE POLICY shared_isolation ON agent_instances FOR ALL TO ever_ops_app
  USING (org_id = ANY (app_org_ids()) OR provider_id = ANY (app_provider_ids()))
  WITH CHECK (org_id = ANY (app_org_ids()) OR provider_id = ANY (app_provider_ids()));
ALTER TABLE instance_state_transitions ENABLE ROW LEVEL SECURITY;
CREATE POLICY shared_isolation ON instance_state_transitions FOR ALL TO ever_ops_app
  USING (org_id = ANY (app_org_ids()) OR provider_id = ANY (app_provider_ids()))
  WITH CHECK (org_id = ANY (app_org_ids()) OR provider_id = ANY (app_provider_ids()));
ALTER TABLE assignments ENABLE ROW LEVEL SECURITY;
CREATE POLICY shared_isolation ON assignments FOR ALL TO ever_ops_app
  USING (org_id = ANY (app_org_ids()) OR provider_id = ANY (app_provider_ids()))
  WITH CHECK (provider_id = ANY (app_provider_ids()));   -- the provider assigns its operators
ALTER TABLE connections ENABLE ROW LEVEL SECURITY;
CREATE POLICY customer_isolation ON connections FOR ALL TO ever_ops_app
  USING (org_id = ANY (app_org_ids())) WITH CHECK (org_id = ANY (app_org_ids()));
ALTER TABLE routes ENABLE ROW LEVEL SECURITY;
CREATE POLICY shared_isolation ON routes FOR ALL TO ever_ops_app
  USING (org_id = ANY (app_org_ids()) OR provider_id = ANY (app_provider_ids()))
  WITH CHECK (org_id = ANY (app_org_ids()) OR provider_id = ANY (app_provider_ids()));

GRANT SELECT, INSERT, UPDATE ON agent_instances, assignments, connections, routes TO ever_ops_app;
GRANT SELECT, INSERT ON instance_state_transitions TO ever_ops_app;
