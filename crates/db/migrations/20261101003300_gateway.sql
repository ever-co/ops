-- SPDX-License-Identifier: Apache-2.0
-- Ever Ops migration (after slot #19): the connector gateway's tables — the plugin set `gateway` of data-model §4.5
-- (connector-gateway-spec §3.1), kept in `public` under their spec names so the tenancy and isolation gates cover
-- them — plus what the core tables of §4.5 need for it.
--
-- * `provider_apps`: the tool apps (shared "· Ever" apps owned by Ever Ops, or a provider's branded ones); their
--   credentials are ciphertext under the connectors key, never returned by any API.
-- * `agent_identities`: which app identity an agent answers with in a tool.
-- * `connection_states`: a customer owner's single-use OAuth `state` (its SHA-256 only; 10 minutes).
-- * `actor_identities`: tool users mapped to customer members, operators, agents, the system.
-- * `thread_bindings`: a conversation thread bound to an instance's task (thread ownership, the disclosure once).
-- * `gw_events` / `gw_event_deliveries`: normalised, redacted events and their deliveries to instances (with the
--   routing stamp: provider, engagement, team).
-- * `gw_actions`: every action through the policy gate (op, its §3.5 kind, the decision, the approval, the result).
-- * `provider_freezes`: the per-provider kill switch the gate reads.
-- * `raw_payloads`: the encrypted raw delivery for 72 h; `gw_dead_letters`: what exhausted its retries.
-- * `connections` gain the app user of the workspace, settings and health; their uniqueness now includes the app
--   (two agents' apps can be installed in one workspace), and an app's active install in a workspace is one
--   customer's; `routes` gain the listen mode and scope kind.
--
-- The gateway and instance roles read and write these through the system pool (like the hooks role's inbox); the
-- app role may read only an app's public face (id, tool, key, name — never its sealed credentials, column grant) to
-- name a connection's app; the provider and customer reads of the gateway's rows (console, portal) arrive with their
-- surfaces, and the policies below are already the ones they will run under.

CREATE TABLE provider_apps (
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  tool text NOT NULL CHECK (tool IN ('slack','telegram','discord','github','linear','plane','email','everworks')),
  app_key text NOT NULL CHECK (app_key ~ '^[a-z0-9][a-z0-9-]{1,62}$'),
  agent_profile_id uuid REFERENCES agent_profiles(id),       -- NULL = one app for many agents (the Slack app)
  identity_mode text NOT NULL DEFAULT 'shared' CHECK (identity_mode IN ('shared','provider_branded')),
  owner_provider_id uuid REFERENCES providers(id),           -- set = a provider's branded app
  display_name text NOT NULL CHECK (length(display_name) BETWEEN 1 AND 120 AND position('Ever Ops' IN display_name) = 0),
  external_app_id text CHECK (external_app_id IS NULL OR length(external_app_id) <= 128),
  bot_user_ref text CHECK (bot_user_ref IS NULL OR length(bot_user_ref) <= 128),   -- the app's own user (echoes)
  secrets_ct text, secrets_nonce text,                       -- sealed JSON of the app's credentials
  status text NOT NULL DEFAULT 'active' CHECK (status IN ('active','disabled','permission_drift')),
  created_at timestamptz NOT NULL DEFAULT now(), updated_at timestamptz NOT NULL DEFAULT now(),
  UNIQUE (tool, app_key),
  CHECK ((identity_mode = 'provider_branded') = (owner_provider_id IS NOT NULL)),
  CHECK (num_nulls(secrets_ct, secrets_nonce) IN (0, 2)));

CREATE TABLE agent_identities (
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  agent_profile_id uuid NOT NULL REFERENCES agent_profiles(id),
  provider_id uuid NOT NULL REFERENCES providers(id),        -- the agent's provider (trigger)
  tool text NOT NULL CHECK (tool IN ('slack','telegram','discord','github','linear','plane','email','everworks')),
  provider_app_id uuid NOT NULL REFERENCES provider_apps(id),
  mode text NOT NULL DEFAULT 'customize' CHECK (mode IN ('own_app','customize','shared_app')),
  display_name text NOT NULL CHECK (length(display_name) BETWEEN 1 AND 120 AND position('Ever Ops' IN display_name) = 0),
  avatar_url text CHECK (avatar_url IS NULL OR avatar_url ~ '^https://'),
  external_handle text CHECK (external_handle IS NULL OR length(external_handle) <= 128),
  created_at timestamptz NOT NULL DEFAULT now(), updated_at timestamptz NOT NULL DEFAULT now(),
  UNIQUE (agent_profile_id, tool));

CREATE TABLE connection_states (
  state_sha256 bytea PRIMARY KEY CHECK (length(state_sha256) = 32),
  org_id uuid NOT NULL REFERENCES organizations(id),
  user_id uuid NOT NULL REFERENCES users(id),               -- the owner who started it (and alone may complete it)
  tool text NOT NULL,
  provider_app_id uuid NOT NULL REFERENCES provider_apps(id),
  redirect_uri text NOT NULL CHECK (length(redirect_uri) BETWEEN 1 AND 2000),
  created_at timestamptz NOT NULL DEFAULT now(),
  expires_at timestamptz NOT NULL,
  used_at timestamptz,
  CHECK (expires_at > created_at));
CREATE INDEX connection_states_expiry_idx ON connection_states (expires_at);

ALTER TABLE connections
  ADD COLUMN app_user_ref text CHECK (app_user_ref IS NULL OR length(app_user_ref) <= 128),
  ADD COLUMN settings jsonb NOT NULL DEFAULT '{}'::jsonb CHECK (jsonb_typeof(settings) = 'object'),
  ADD COLUMN last_verified_at timestamptz,
  ADD COLUMN last_error text CHECK (last_error IS NULL OR length(last_error) <= 500),
  ADD CONSTRAINT connections_provider_app_fk FOREIGN KEY (provider_app_id) REFERENCES provider_apps(id);
ALTER TABLE connections DROP CONSTRAINT connections_kind_external_account_id_org_id_key;
CREATE UNIQUE INDEX connections_app_workspace_key
  ON connections (kind, external_account_id, org_id, coalesce(provider_app_id, '00000000-0000-0000-0000-000000000000'::uuid));
-- an app's active install in a workspace is one customer's: ingress resolves a delivery's org from (app, workspace)
CREATE UNIQUE INDEX connections_app_workspace_active_key
  ON connections (provider_app_id, external_account_id, kind) WHERE status = 'active';

ALTER TABLE routes
  ADD COLUMN listen text NOT NULL DEFAULT 'addressed' CHECK (listen IN ('addressed','ambient')),
  ADD COLUMN scope_kind text NOT NULL DEFAULT 'conversation'
    CHECK (scope_kind IN ('workspace','conversation','repository','project','team','alias'));

CREATE TABLE actor_identities (
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  connection_id uuid NOT NULL REFERENCES connections(id),
  org_id uuid NOT NULL REFERENCES organizations(id),         -- the connection's (trigger)
  external_user_id text NOT NULL CHECK (length(external_user_id) BETWEEN 1 AND 128),
  kind text NOT NULL CHECK (kind IN ('client','operator','agent','system')),
  user_id uuid REFERENCES users(id),                         -- a customer member (kind client)
  person_id uuid REFERENCES people(id),                      -- an operator (kind operator)
  provider_id uuid REFERENCES providers(id),                 -- the operator's provider
  display_name text NOT NULL CHECK (length(display_name) BETWEEN 1 AND 200),
  created_at timestamptz NOT NULL DEFAULT now(), updated_at timestamptz NOT NULL DEFAULT now(),
  UNIQUE (connection_id, external_user_id),
  CHECK ((kind = 'operator') = (person_id IS NOT NULL AND provider_id IS NOT NULL)),
  CHECK (kind <> 'client' OR (person_id IS NULL AND provider_id IS NULL)));

CREATE TABLE thread_bindings (
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  connection_id uuid NOT NULL REFERENCES connections(id),
  conversation_ref text NOT NULL CHECK (length(conversation_ref) BETWEEN 1 AND 256),
  thread_ref text NOT NULL CHECK (length(thread_ref) BETWEEN 1 AND 256),
  instance_id uuid NOT NULL REFERENCES agent_instances(id),
  task_id uuid REFERENCES tasks(id),
  org_id uuid NOT NULL, provider_id uuid NOT NULL, team_id uuid,   -- the instance's (trigger)
  disclosed boolean NOT NULL DEFAULT false,
  last_activity_at timestamptz NOT NULL DEFAULT now(),
  created_at timestamptz NOT NULL DEFAULT now(),
  UNIQUE (connection_id, conversation_ref, thread_ref, instance_id));

CREATE TABLE raw_payloads (
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  tool text NOT NULL,
  app_key text NOT NULL,
  ct text NOT NULL, nonce text NOT NULL,                      -- sealed under the connectors key
  received_at timestamptz NOT NULL DEFAULT now(),
  expires_at timestamptz NOT NULL DEFAULT now() + interval '72 hours');
CREATE INDEX raw_payloads_expiry_idx ON raw_payloads (expires_at);

CREATE TABLE gw_events (
  id uuid PRIMARY KEY,                                       -- UUIDv7, gateway-assigned
  org_id uuid NOT NULL REFERENCES organizations(id),
  connection_id uuid NOT NULL REFERENCES connections(id),
  tool text NOT NULL,
  kind text NOT NULL CHECK (kind ~ '^(chat|tracker|code|email|system)\.[a-z_]+$'),
  idempotency_key text NOT NULL CHECK (length(idempotency_key) BETWEEN 1 AND 256),
  provider_event_id text,
  conversation_key text NOT NULL,                            -- "{tool}:{workspace}:{conversation}[:{thread}]"
  actor jsonb NOT NULL, conversation jsonb NOT NULL,
  payload jsonb NOT NULL,                                    -- redacted
  addressed text[] NOT NULL DEFAULT '{}',
  redactions text[] NOT NULL DEFAULT '{}',
  raw_id uuid REFERENCES raw_payloads(id) ON DELETE SET NULL,
  occurred_at timestamptz,
  received_at timestamptz NOT NULL DEFAULT now(),
  routed_at timestamptz,
  UNIQUE (tool, idempotency_key));
CREATE INDEX gw_events_unrouted_idx ON gw_events (received_at) WHERE routed_at IS NULL;
CREATE INDEX gw_events_raw_idx ON gw_events (raw_id) WHERE raw_id IS NOT NULL;   -- the sweep's ON DELETE SET NULL
CREATE INDEX gw_events_conversation_idx ON gw_events (conversation_key, received_at);
CREATE INDEX gw_events_connection_idx ON gw_events (connection_id, received_at DESC);

CREATE TABLE gw_event_deliveries (
  event_id uuid NOT NULL REFERENCES gw_events(id),
  instance_id uuid NOT NULL REFERENCES agent_instances(id),
  org_id uuid NOT NULL, provider_id uuid NOT NULL, engagement_id uuid NOT NULL, team_id uuid,   -- from the instance
  role text NOT NULL CHECK (role IN ('instruction','context')),
  trigger_kind text,                                         -- direct_address | thread_ownership | ambient | system
  task_id uuid REFERENCES tasks(id),
  status text NOT NULL DEFAULT 'queued' CHECK (status IN ('queued','delivered','acked','expired','dead')),
  frame_id text, frame_topic text, frame_seq bigint,         -- the link frame it travelled in
  created_at timestamptz NOT NULL DEFAULT now(), delivered_at timestamptz, acked_at timestamptz,
  PRIMARY KEY (event_id, instance_id));
CREATE INDEX gw_event_deliveries_provider_idx ON gw_event_deliveries (provider_id, created_at DESC);
CREATE INDEX gw_event_deliveries_queued_idx ON gw_event_deliveries (instance_id, created_at) WHERE status = 'queued';

CREATE TABLE gw_actions (
  id uuid PRIMARY KEY,                                       -- UUIDv7
  instance_id uuid NOT NULL REFERENCES agent_instances(id),
  org_id uuid NOT NULL, provider_id uuid NOT NULL, engagement_id uuid NOT NULL, team_id uuid,   -- from the instance
  connection_id uuid NOT NULL REFERENCES connections(id),
  op text NOT NULL CHECK (op ~ '^(chat|tracker|code|pr|deploy|email|system)\.[a-z_]+$'),
  kind action_kind,                                          -- its §3.5 kind (NULL only for system.disclose)
  idempotency_key text NOT NULL CHECK (length(idempotency_key) BETWEEN 1 AND 128),
  target jsonb NOT NULL CHECK (jsonb_typeof(target) = 'object'),
  payload jsonb NOT NULL, final_payload jsonb,
  decision text NOT NULL,                                    -- execute:<basis> | approve:<approver> | block:<reason>
  approval_id uuid REFERENCES approvals(id),
  status text NOT NULL CHECK (status IN ('blocked','awaiting_approval','executing','succeeded','failed','dead',
                                         'rejected','withdrawn','expired','superseded')),
  result jsonb,
  attempts int NOT NULL DEFAULT 0 CHECK (attempts >= 0),
  next_attempt_at timestamptz, last_error text CHECK (last_error IS NULL OR length(last_error) <= 500),
  posted_as text NOT NULL CHECK (posted_as IN ('agent','operator_as_agent','system')),
  operator_person_id uuid REFERENCES people(id),
  task_id uuid REFERENCES tasks(id),
  runtime_action_id text CHECK (runtime_action_id IS NULL OR length(runtime_action_id) <= 128),
  in_reply_to_event uuid REFERENCES gw_events(id),
  created_at timestamptz NOT NULL DEFAULT now(), updated_at timestamptz NOT NULL DEFAULT now(),
  UNIQUE (instance_id, idempotency_key),
  CHECK ((kind IS NULL) = (op = 'system.disclose')),
  CHECK ((status = 'awaiting_approval') <= (approval_id IS NOT NULL)),
  CHECK (posted_as <> 'operator_as_agent' OR operator_person_id IS NOT NULL),
  CHECK (kind IS NULL OR action_kind_class(kind) <> 'F' OR status = 'blocked'));
CREATE INDEX gw_actions_due_idx ON gw_actions (next_attempt_at) WHERE status = 'executing';
CREATE INDEX gw_actions_approval_idx ON gw_actions (approval_id) WHERE status = 'awaiting_approval';
CREATE INDEX gw_actions_provider_idx ON gw_actions (provider_id, created_at DESC);

CREATE TABLE provider_freezes (                               -- the per-provider kill switch (§14); active while unreleased
  provider_id uuid PRIMARY KEY REFERENCES providers(id),
  mode text NOT NULL CHECK (mode IN ('freeze','isolate')),
  reason text NOT NULL CHECK (length(reason) BETWEEN 1 AND 500),
  incident_id uuid REFERENCES incidents(id),
  engaged_by uuid REFERENCES users(id),
  engaged_at timestamptz NOT NULL DEFAULT now(),
  released_at timestamptz);

CREATE TABLE gw_dead_letters (
  id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  direction text NOT NULL CHECK (direction IN ('in','out')),
  ref_id uuid NOT NULL,                                      -- gw_events.id / gw_actions.id
  tool text NOT NULL,
  error_code text NOT NULL, error_detail text CHECK (error_detail IS NULL OR length(error_detail) <= 500),
  created_at timestamptz NOT NULL DEFAULT now(), redriven_at timestamptz);

-- ---------------------------------------------------------------------------------------------------
-- Guards: rows carry the org / provider / engagement / team of what they hang off, never what a caller says

CREATE TRIGGER t_upd BEFORE UPDATE ON provider_apps FOR EACH ROW EXECUTE FUNCTION set_updated_at();
CREATE TRIGGER t_upd BEFORE UPDATE ON agent_identities FOR EACH ROW EXECUTE FUNCTION set_updated_at();
CREATE TRIGGER t_upd BEFORE UPDATE ON actor_identities FOR EACH ROW EXECUTE FUNCTION set_updated_at();
CREATE TRIGGER t_upd BEFORE UPDATE ON gw_actions FOR EACH ROW EXECUTE FUNCTION set_updated_at();

CREATE FUNCTION agent_identities_guard() RETURNS trigger
  LANGUAGE plpgsql SECURITY DEFINER SET search_path = public, pg_temp AS $$
DECLARE
  app provider_apps%ROWTYPE;
BEGIN
  SELECT provider_id INTO NEW.provider_id FROM agent_profiles WHERE id = NEW.agent_profile_id;
  SELECT * INTO app FROM provider_apps WHERE id = NEW.provider_app_id;
  IF app.tool IS DISTINCT FROM NEW.tool THEN
    RAISE EXCEPTION 'agent identity on % uses an app of %', NEW.tool, app.tool;
  END IF;
  IF app.owner_provider_id IS NOT NULL AND app.owner_provider_id IS DISTINCT FROM NEW.provider_id THEN
    RAISE EXCEPTION 'an agent answers only with its own provider''s branded app';
  END IF;
  IF app.agent_profile_id IS NOT NULL AND app.agent_profile_id IS DISTINCT FROM NEW.agent_profile_id THEN
    RAISE EXCEPTION 'app % is another agent''s', app.app_key;
  END IF;
  RETURN NEW;
END $$;
CREATE TRIGGER t_guard BEFORE INSERT OR UPDATE ON agent_identities FOR EACH ROW EXECUTE FUNCTION agent_identities_guard();

CREATE FUNCTION actor_identities_guard() RETURNS trigger
  LANGUAGE plpgsql SECURITY DEFINER SET search_path = public, pg_temp AS $$
BEGIN
  SELECT org_id INTO NEW.org_id FROM connections WHERE id = NEW.connection_id;
  IF NEW.kind = 'operator' THEN
    PERFORM assert_same_provider(NEW.provider_id, catalogue_subject_provider('person', NEW.person_id),
                                 'operator ' || NEW.person_id);
  END IF;
  RETURN NEW;
END $$;
CREATE TRIGGER t_guard BEFORE INSERT OR UPDATE ON actor_identities FOR EACH ROW EXECUTE FUNCTION actor_identities_guard();

-- bindings, deliveries and actions copy the instance's org / provider / engagement / team (immutable)
CREATE FUNCTION gateway_instance_stamp() RETURNS trigger
  LANGUAGE plpgsql SECURITY DEFINER SET search_path = public, pg_temp AS $$
DECLARE
  i agent_instances%ROWTYPE;
  e engagements%ROWTYPE;
  j jsonb := to_jsonb(NEW);
  c connections%ROWTYPE;
BEGIN
  SELECT * INTO i FROM agent_instances WHERE id = NEW.instance_id;
  IF NOT FOUND THEN
    RAISE EXCEPTION 'instance % does not exist', NEW.instance_id;
  END IF;
  SELECT * INTO e FROM engagements WHERE id = i.engagement_id;
  IF TG_OP = 'UPDATE' AND (j ->> 'org_id', j ->> 'provider_id', j ->> 'instance_id')
       IS DISTINCT FROM (to_jsonb(OLD) ->> 'org_id', to_jsonb(OLD) ->> 'provider_id', to_jsonb(OLD) ->> 'instance_id') THEN
    RAISE EXCEPTION '% rows never change their instance, org or provider', TG_TABLE_NAME;
  END IF;
  NEW.org_id := i.org_id;
  NEW.provider_id := i.provider_id;
  NEW.team_id := e.team_id;
  IF TG_TABLE_NAME IN ('gw_event_deliveries', 'gw_actions') THEN
    NEW.engagement_id := i.engagement_id;
  END IF;
  IF j ? 'connection_id' THEN
    SELECT * INTO c FROM connections WHERE id = (j ->> 'connection_id')::uuid;
    IF c.org_id IS DISTINCT FROM i.org_id THEN
      RAISE EXCEPTION '% row: the connection is another customer''s than the instance''s', TG_TABLE_NAME;
    END IF;
    IF c.owner_provider_id IS NOT NULL AND c.owner_provider_id IS DISTINCT FROM i.provider_id THEN
      RAISE EXCEPTION '% row: a branded connection of another provider', TG_TABLE_NAME;
    END IF;
  END IF;
  RETURN NEW;
END $$;
CREATE TRIGGER t_stamp BEFORE INSERT OR UPDATE ON thread_bindings FOR EACH ROW EXECUTE FUNCTION gateway_instance_stamp();
CREATE TRIGGER t_stamp BEFORE INSERT OR UPDATE ON gw_event_deliveries FOR EACH ROW EXECUTE FUNCTION gateway_instance_stamp();
CREATE TRIGGER t_stamp BEFORE INSERT OR UPDATE ON gw_actions FOR EACH ROW EXECUTE FUNCTION gateway_instance_stamp();

-- an action's kind and target never change once written; a decided action only moves forward
CREATE FUNCTION gw_actions_guard() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
  IF TG_OP = 'DELETE' THEN
    RAISE EXCEPTION 'gw_actions rows are never deleted (audit)';
  END IF;
  IF (NEW.op, NEW.kind, NEW.target, NEW.payload, NEW.idempotency_key, NEW.connection_id, NEW.posted_as)
       IS DISTINCT FROM (OLD.op, OLD.kind, OLD.target, OLD.payload, OLD.idempotency_key, OLD.connection_id, OLD.posted_as) THEN
    RAISE EXCEPTION 'an action never changes its operation, kind, target, payload or poster';
  END IF;
  IF OLD.status IN ('blocked','succeeded','dead','rejected','withdrawn','expired','superseded')
     AND NEW.status IS DISTINCT FROM OLD.status THEN
    RAISE EXCEPTION 'action % is %: final', OLD.id, OLD.status;
  END IF;
  RETURN NEW;
END $$;
CREATE TRIGGER t_guard BEFORE UPDATE OR DELETE ON gw_actions FOR EACH ROW EXECUTE FUNCTION gw_actions_guard();

-- the gateway's transients (§11.5): raw deliveries past their 72 h, connect states past their 10 minutes. The worker's
-- sweep calls this; the worker role itself holds no DELETE.
CREATE FUNCTION gateway_sweep(OUT raw_deleted bigint, OUT states_deleted bigint)
  LANGUAGE sql SECURITY DEFINER SET search_path = public, pg_temp AS $$
  WITH raw AS (DELETE FROM raw_payloads WHERE expires_at < now() RETURNING 1),
       states AS (DELETE FROM connection_states WHERE expires_at < now() RETURNING 1)
  SELECT (SELECT count(*) FROM raw), (SELECT count(*) FROM states)
$$;
REVOKE ALL ON FUNCTION gateway_sweep() FROM PUBLIC;
GRANT EXECUTE ON FUNCTION gateway_sweep() TO ever_ops_worker;

-- an app's public face only (a connection names its app); its credentials stay with the system role
GRANT SELECT (id, tool, app_key, display_name) ON provider_apps TO ever_ops_app;

-- ---------------------------------------------------------------------------------------------------
-- Row-level security (the provider console and the customer portal read through these when they arrive)

ALTER TABLE connection_states ENABLE ROW LEVEL SECURITY;
CREATE POLICY customer_isolation ON connection_states FOR SELECT TO ever_ops_app
  USING (org_id = ANY (app_org_ids()));
ALTER TABLE agent_identities ENABLE ROW LEVEL SECURITY;
CREATE POLICY provider_isolation ON agent_identities FOR SELECT TO ever_ops_app
  USING (provider_id = ANY (app_provider_ids()));
ALTER TABLE actor_identities ENABLE ROW LEVEL SECURITY;
CREATE POLICY shared_isolation ON actor_identities FOR SELECT TO ever_ops_app
  USING (org_id = ANY (app_org_ids()) OR provider_id = ANY (app_provider_ids()));
ALTER TABLE thread_bindings ENABLE ROW LEVEL SECURITY;
CREATE POLICY shared_isolation ON thread_bindings FOR SELECT TO ever_ops_app
  USING (org_id = ANY (app_org_ids()) OR provider_id = ANY (app_provider_ids()));
ALTER TABLE gw_events ENABLE ROW LEVEL SECURITY;
CREATE POLICY customer_isolation ON gw_events FOR SELECT TO ever_ops_app
  USING (org_id = ANY (app_org_ids()));
ALTER TABLE gw_event_deliveries ENABLE ROW LEVEL SECURITY;
CREATE POLICY shared_isolation ON gw_event_deliveries FOR SELECT TO ever_ops_app
  USING (org_id = ANY (app_org_ids()) OR provider_id = ANY (app_provider_ids()));
ALTER TABLE gw_actions ENABLE ROW LEVEL SECURITY;
CREATE POLICY shared_isolation ON gw_actions FOR SELECT TO ever_ops_app
  USING (org_id = ANY (app_org_ids()) OR provider_id = ANY (app_provider_ids()));
ALTER TABLE provider_freezes ENABLE ROW LEVEL SECURITY;
CREATE POLICY provider_isolation ON provider_freezes FOR SELECT TO ever_ops_app
  USING (provider_id = ANY (app_provider_ids()));
