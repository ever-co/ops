-- SPDX-License-Identifier: Apache-2.0
-- Ever Ops migration #11 (data-model §7): work — tasks, task events, operator sessions, approvals (the gate:
-- operator for operated agents, the BUYER per the engagement's gate mode) — and the
-- work diary with daily reports (data-model §4.6, §4.7). RLS and grants at the end.
--
-- The gate rules are database constraints here (docs/data-model-implementation.md):
--   * one state machine: pending → approved | rejected | withdrawn | expired | superseded; a decided
--     approval never changes again; `gate_mode` is frozen from the engagement when the action is requested;
--   * class F kinds are never approvable; `pr.merge` needs "agent may merge" on the engagement and the client's
--     approval every time; `deploy.production` goes only to an enabled environment and is approved only by the
--     client (operated agents: after the operator's review) or — automated agents under no_gate only — by the
--     client's standing deploy consent for that environment;
--   * an operated instance's actions are approved by its operator in every gate mode (class C by the client after
--     the operator's review); an automated instance's by the buyer, or passed without a human decision only as a
--     provider-trusted kind under provider_decides or anything but class C under no_gate;
--   * a buyer decision comes from an owner of the org, or a member when the engagement lets members approve;
--     an operator decision from a person of the engagement's provider.

CREATE TABLE tasks (
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  org_id uuid NOT NULL,                                -- = the instance's (trigger)
  provider_id uuid NOT NULL,                           -- = the instance's (trigger)
  instance_id uuid NOT NULL REFERENCES agent_instances(id),
  source task_source NOT NULL,
  external_ref text,
  title text NOT NULL,
  state task_state NOT NULL DEFAULT 'queued',
  priority int NOT NULL DEFAULT 0,
  definition_of_done text,
  created_by text NOT NULL CHECK (created_by = 'connector' OR created_by ~ '^(client|operator):[0-9a-f-]{36}$'),
  started_at timestamptz, finished_at timestamptz,
  created_at timestamptz NOT NULL DEFAULT now(), updated_at timestamptz NOT NULL DEFAULT now());
CREATE INDEX tasks_instance_state_idx ON tasks (instance_id, state);
CREATE UNIQUE INDEX tasks_external_key ON tasks (instance_id, external_ref) WHERE external_ref IS NOT NULL;

CREATE TABLE task_events (
  id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  task_id uuid REFERENCES tasks(id),                   -- NULL for instance-level events
  instance_id uuid NOT NULL REFERENCES agent_instances(id),
  org_id uuid NOT NULL,
  provider_id uuid NOT NULL,
  kind event_kind NOT NULL,
  action action_kind,                                  -- for action.* kinds
  actor text NOT NULL,
  payload jsonb NOT NULL,                              -- redacted (gateway) before insert
  external_event_id text,
  occurred_at timestamptz NOT NULL, recorded_at timestamptz NOT NULL DEFAULT now(),
  CHECK ((kind::text LIKE 'action.%') = (action IS NOT NULL)));
CREATE INDEX task_events_task_idx ON task_events (task_id, occurred_at);
CREATE INDEX task_events_instance_time_idx ON task_events (instance_id, occurred_at DESC);
CREATE UNIQUE INDEX task_events_external_key ON task_events (instance_id, external_event_id)
  WHERE external_event_id IS NOT NULL;
CREATE TRIGGER task_events_append_only BEFORE UPDATE OR DELETE ON task_events
  FOR EACH ROW EXECUTE FUNCTION refuse_mutation();

CREATE TABLE sessions (                               -- operator attaches, brokered by Ever Ops over the Ever One mesh
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  instance_id uuid NOT NULL REFERENCES agent_instances(id),
  org_id uuid NOT NULL,
  provider_id uuid NOT NULL,
  operator_person_id uuid REFERENCES people(id),       -- a person of the instance's provider (trigger)
  staff_user_id uuid REFERENCES users(id),             -- Ever Ops staff break-glass (platform.instances.attach)
  kind text NOT NULL CHECK (kind IN ('web_terminal','ssh','tmux','vscode_tunnel')),
  reason text NOT NULL CHECK (length(reason) > 0),
  started_at timestamptz NOT NULL DEFAULT now(), ended_at timestamptz,
  recording_object_key text,
  takeover boolean NOT NULL DEFAULT false,
  CHECK (num_nonnulls(operator_person_id, staff_user_id) = 1),
  CHECK (ended_at IS NULL OR ended_at >= started_at));
CREATE INDEX sessions_instance_idx ON sessions (instance_id, started_at DESC);

CREATE TABLE approvals (                              -- the gate (see the header)
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  instance_id uuid REFERENCES agent_instances(id),     -- NULL for engagement-level subjects (plan, …)
  engagement_id uuid NOT NULL REFERENCES engagements(id),
  org_id uuid NOT NULL,
  provider_id uuid NOT NULL,
  task_id uuid REFERENCES tasks(id),
  subject approval_subject NOT NULL DEFAULT 'action',
  action action_kind,                                  -- required iff subject = 'action' (agent-repo §3.5)
  proposed_payload jsonb NOT NULL, final_payload jsonb,
  edited boolean NOT NULL DEFAULT false,
  state approval_state NOT NULL DEFAULT 'pending',
  requested_at timestamptz NOT NULL DEFAULT now(),
  created_at timestamptz NOT NULL DEFAULT now(),
  decided_at timestamptz,
  approver_kind approver_kind NOT NULL DEFAULT 'operator',
  gate_mode gate_mode NOT NULL DEFAULT 'buyer_approves',   -- frozen from the engagement at insert (trigger)
  auto_decision text CHECK (auto_decision IN ('trusted_action_kind','no_gate','deploy_consent')),
  operator_reviewed_by_person_id uuid REFERENCES people(id),
  decided_by_person_id uuid REFERENCES people(id),     -- operator
  decided_by_user_id uuid REFERENCES users(id),        -- client
  decision_note text,
  expires_at timestamptz NOT NULL,                     -- requested_at + 24 h (action) / 7 days (plan), platform_settings
  deploy_consent_id uuid REFERENCES deploy_consents(id),
  CHECK (state = 'pending' OR approver_kind <> 'buyer' OR decided_by_person_id IS NULL),
  CHECK (auto_decision IS NULL OR (state = 'approved' AND decided_by_person_id IS NULL AND decided_by_user_id IS NULL)),
  CHECK ((subject = 'action') = (action IS NOT NULL)),
  CHECK (action IS DISTINCT FROM 'deploy.production' OR auto_decision IS NULL
         OR (auto_decision = 'deploy_consent' AND deploy_consent_id IS NOT NULL)),
  CHECK (action IS DISTINCT FROM 'pr.merge' OR auto_decision IS NULL),
  CHECK (action IS NULL OR action NOT IN ('branch.push_default','branch.force_push','repo.delete','repo.settings',
                                          'member.invite','secret.write')),
  CHECK (expires_at > requested_at),
  CHECK ((state = 'pending') = (decided_at IS NULL)),
  CONSTRAINT approvals_client_decides_class_c CHECK (     -- a deploy or a merge is approved by the client,
    state <> 'approved' OR action IS NULL OR action NOT IN ('deploy.production','pr.merge')   -- in every mode
    OR (approver_kind = 'buyer' AND decided_by_user_id IS NOT NULL)
    OR auto_decision IS NOT DISTINCT FROM 'deploy_consent'),   -- null-safe: a NULL here would pass the CHECK
  CONSTRAINT approvals_decision_names_decider CHECK (
    state NOT IN ('approved','rejected') OR auto_decision IS NOT NULL
    OR (approver_kind = 'operator' AND decided_by_person_id IS NOT NULL)
    OR (approver_kind = 'buyer' AND decided_by_user_id IS NOT NULL)));
CREATE INDEX approvals_queue_idx ON approvals (provider_id, state, requested_at) WHERE state = 'pending' AND approver_kind = 'operator';
CREATE INDEX approvals_buyer_queue_idx ON approvals (org_id, state, requested_at) WHERE state = 'pending' AND approver_kind = 'buyer';
CREATE INDEX approvals_instance_idx ON approvals (instance_id, created_at DESC);

CREATE TABLE work_diary_entries (                     -- one row per instance per hour bucket with activity
  instance_id uuid NOT NULL REFERENCES agent_instances(id),
  hour_bucket timestamptz NOT NULL CHECK (extract(epoch FROM hour_bucket) % 3600 = 0),
  org_id uuid NOT NULL,
  provider_id uuid NOT NULL,
  team_id uuid,                                        -- copied from the engagement (trigger)
  task_ids uuid[] NOT NULL DEFAULT '{}',
  commits jsonb NOT NULL DEFAULT '[]'::jsonb CHECK (jsonb_typeof(commits) = 'array'),
  pull_requests jsonb NOT NULL DEFAULT '[]'::jsonb CHECK (jsonb_typeof(pull_requests) = 'array'),
  messages_sent int NOT NULL DEFAULT 0 CHECK (messages_sent >= 0),
  files_touched int NOT NULL DEFAULT 0 CHECK (files_touched >= 0),
  operator_notes jsonb NOT NULL DEFAULT '[]'::jsonb CHECK (jsonb_typeof(operator_notes) = 'array'),
  screenshots jsonb NOT NULL DEFAULT '[]'::jsonb CHECK (jsonb_typeof(screenshots) = 'array'),
  summary text,
  updated_at timestamptz NOT NULL DEFAULT now(),
  PRIMARY KEY (instance_id, hour_bucket));
CREATE INDEX work_diary_org_time_idx ON work_diary_entries (org_id, hour_bucket DESC);
CREATE INDEX work_diary_team_time_idx ON work_diary_entries (team_id, hour_bucket DESC) WHERE team_id IS NOT NULL;

CREATE TABLE daily_reports (                          -- one per engagement per day
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  org_id uuid NOT NULL REFERENCES organizations(id),
  provider_id uuid NOT NULL REFERENCES providers(id),
  engagement_id uuid NOT NULL REFERENCES engagements(id),
  team_id uuid REFERENCES teams(id),                   -- = the engagement's team (trigger)
  report_date date NOT NULL,
  draft_md text NOT NULL, final_md text,
  sent_by_person_id uuid REFERENCES people(id), sent_at timestamptz,
  channels jsonb NOT NULL DEFAULT '[]'::jsonb CHECK (jsonb_typeof(channels) = 'array'),
  UNIQUE (engagement_id, report_date),
  CHECK ((sent_at IS NULL) OR (final_md IS NOT NULL)));

-- ---------------------------------------------------------------------------------------------------
-- Guards

CREATE TRIGGER t_upd BEFORE UPDATE ON tasks FOR EACH ROW EXECUTE FUNCTION set_updated_at();
CREATE TRIGGER t_upd BEFORE UPDATE ON work_diary_entries FOR EACH ROW EXECUTE FUNCTION set_updated_at();
CREATE TRIGGER t_child BEFORE INSERT OR UPDATE ON tasks FOR EACH ROW EXECUTE FUNCTION instance_child_guard();
CREATE TRIGGER t_child BEFORE INSERT ON task_events FOR EACH ROW EXECUTE FUNCTION instance_child_guard();
CREATE TRIGGER t_child BEFORE INSERT OR UPDATE ON sessions FOR EACH ROW EXECUTE FUNCTION instance_child_guard();
CREATE TRIGGER t_child BEFORE INSERT OR UPDATE ON work_diary_entries FOR EACH ROW EXECUTE FUNCTION instance_child_guard();
CREATE TRIGGER t_child BEFORE INSERT OR UPDATE ON daily_reports FOR EACH ROW EXECUTE FUNCTION engagement_child_guard();

CREATE FUNCTION task_events_guard() RETURNS trigger
  LANGUAGE plpgsql SECURITY DEFINER SET search_path = public, pg_temp AS $$
BEGIN
  IF NEW.task_id IS NOT NULL AND NOT EXISTS (SELECT 1 FROM tasks t WHERE t.id = NEW.task_id AND t.instance_id = NEW.instance_id) THEN
    RAISE EXCEPTION 'task % is not a task of instance %', NEW.task_id, NEW.instance_id;
  END IF;
  RETURN NEW;
END $$;
CREATE TRIGGER t_guard BEFORE INSERT ON task_events FOR EACH ROW EXECUTE FUNCTION task_events_guard();

CREATE FUNCTION sessions_guard() RETURNS trigger
  LANGUAGE plpgsql SECURITY DEFINER SET search_path = public, pg_temp AS $$
BEGIN
  IF NEW.operator_person_id IS NOT NULL THEN
    PERFORM assert_same_provider(NEW.provider_id, catalogue_subject_provider('person', NEW.operator_person_id),
                                 'operator ' || NEW.operator_person_id);
  END IF;
  RETURN NEW;
END $$;
CREATE TRIGGER t_guard BEFORE INSERT OR UPDATE ON sessions FOR EACH ROW EXECUTE FUNCTION sessions_guard();

CREATE FUNCTION diary_team_guard() RETURNS trigger
  LANGUAGE plpgsql SECURITY DEFINER SET search_path = public, pg_temp AS $$
DECLARE
  team uuid;
BEGIN
  IF TG_TABLE_NAME = 'work_diary_entries' THEN
    SELECT e.team_id INTO team FROM agent_instances i JOIN engagements e ON e.id = i.engagement_id WHERE i.id = NEW.instance_id;
  ELSE
    SELECT e.team_id INTO team FROM engagements e WHERE e.id = NEW.engagement_id;
  END IF;
  IF TG_OP = 'INSERT' THEN
    NEW.team_id := coalesce(NEW.team_id, team);
  END IF;
  IF NEW.team_id IS DISTINCT FROM team THEN
    RAISE EXCEPTION '% names team %, but its engagement''s team is %', TG_TABLE_NAME, NEW.team_id, team;
  END IF;
  RETURN NEW;
END $$;
CREATE TRIGGER t_team BEFORE INSERT OR UPDATE ON work_diary_entries FOR EACH ROW EXECUTE FUNCTION diary_team_guard();
CREATE TRIGGER t_team BEFORE INSERT OR UPDATE ON daily_reports FOR EACH ROW EXECUTE FUNCTION diary_team_guard();

CREATE FUNCTION approvals_guard() RETURNS trigger
  LANGUAGE plpgsql SECURITY DEFINER SET search_path = public, pg_temp AS $$
DECLARE
  e engagements%ROWTYPE;
  i agent_instances%ROWTYPE;
  c deploy_consents%ROWTYPE;
  cls char(1);
  env text;
BEGIN
  IF TG_OP = 'UPDATE' THEN
    IF OLD.state <> 'pending' THEN
      RAISE EXCEPTION 'approval % is already % — a decided approval never changes (J26)', OLD.id, OLD.state;
    END IF;
    IF (NEW.instance_id, NEW.engagement_id, NEW.org_id, NEW.provider_id, NEW.task_id, NEW.subject, NEW.action,
        NEW.proposed_payload, NEW.requested_at, NEW.approver_kind, NEW.gate_mode, NEW.expires_at)
       IS DISTINCT FROM (OLD.instance_id, OLD.engagement_id, OLD.org_id, OLD.provider_id, OLD.task_id, OLD.subject,
        OLD.action, OLD.proposed_payload, OLD.requested_at, OLD.approver_kind, OLD.gate_mode, OLD.expires_at) THEN
      RAISE EXCEPTION 'an approval request is immutable; only its decision may be recorded';
    END IF;
  END IF;

  SELECT * INTO e FROM engagements WHERE id = NEW.engagement_id;
  IF NOT FOUND THEN
    RAISE EXCEPTION 'engagement % does not exist', NEW.engagement_id;
  END IF;
  IF TG_OP = 'INSERT' THEN
    NEW.org_id := coalesce(NEW.org_id, e.org_id);
    NEW.provider_id := coalesce(NEW.provider_id, e.provider_id);
    NEW.gate_mode := e.gate_mode;                     -- frozen from the engagement when requested
  END IF;
  IF NEW.org_id IS DISTINCT FROM e.org_id OR NEW.provider_id IS DISTINCT FROM e.provider_id THEN
    RAISE EXCEPTION 'approval names another org / provider than engagement %', e.code;
  END IF;
  IF NEW.instance_id IS NOT NULL THEN
    SELECT * INTO i FROM agent_instances WHERE id = NEW.instance_id;
    IF i.engagement_id IS DISTINCT FROM e.id THEN
      RAISE EXCEPTION 'instance % is not an instance of engagement %', NEW.instance_id, e.code;
    END IF;
  END IF;
  IF NEW.task_id IS NOT NULL AND NOT EXISTS (
       SELECT 1 FROM tasks t WHERE t.id = NEW.task_id AND t.instance_id IS NOT DISTINCT FROM NEW.instance_id) THEN
    RAISE EXCEPTION 'task % is not a task of the approval''s instance', NEW.task_id;
  END IF;
  IF NEW.approver_kind = 'operator' AND (NEW.instance_id IS NULL OR NOT i.managed) THEN
    RAISE EXCEPTION 'only an operated instance has an operator to approve (automated instances: the buyer, Q-T5)';
  END IF;

  IF NEW.action IS NOT NULL THEN
    cls := action_kind_class(NEW.action);
    IF NEW.instance_id IS NOT NULL AND i.managed AND cls IN ('R','G') AND NEW.approver_kind <> 'operator' THEN
      RAISE EXCEPTION 'an operated agent''s % action is approved by its operator in every gate mode (Q-T5)', NEW.action;
    END IF;
    IF NEW.action = 'pr.merge' AND NOT e.merge_enabled THEN
      RAISE EXCEPTION 'engagement % has not enabled "agent may merge" (pr.merge)', e.code;
    END IF;
    IF NEW.action = 'deploy.production' THEN
      env := NEW.proposed_payload ->> 'env';
      IF env IS NULL OR NOT (env = ANY (e.deploy_envs)) THEN
        RAISE EXCEPTION 'deploys to % are not enabled on engagement % (Q13)', coalesce(env, '<no env>'), e.code;
      END IF;
    END IF;
    IF NEW.auto_decision IS NOT NULL THEN
      IF NEW.instance_id IS NULL OR i.managed THEN
        RAISE EXCEPTION 'only an automated instance''s action can pass without a human decision';
      END IF;
      IF NEW.auto_decision = 'trusted_action_kind'
         AND NOT (NEW.gate_mode = 'provider_decides' AND NEW.action = ANY (e.trusted_action_kinds) AND cls IN ('R','G')) THEN
        RAISE EXCEPTION '% is not a provider-trusted kind of engagement % under provider_decides', NEW.action, e.code;
      END IF;
      IF NEW.auto_decision = 'no_gate' AND NOT (NEW.gate_mode = 'no_gate' AND cls IN ('A','R','G')) THEN
        RAISE EXCEPTION '% cannot pass on no_gate (class %; deploys need the standing consent, merges the client)', NEW.action, cls;
      END IF;
      IF NEW.auto_decision = 'deploy_consent' THEN
        SELECT * INTO c FROM deploy_consents WHERE id = NEW.deploy_consent_id;
        IF NOT FOUND OR c.engagement_id <> e.id OR c.withdrawn_at IS NOT NULL OR NEW.gate_mode <> 'no_gate'
           OR c.env IS DISTINCT FROM env THEN
          RAISE EXCEPTION 'deploy to % has no current standing consent of engagement % under no_gate (H1)', env, e.code;
        END IF;
      END IF;
    ELSIF NEW.instance_id IS NOT NULL AND NOT i.managed AND NEW.approver_kind <> 'buyer' THEN
      RAISE EXCEPTION 'an automated instance''s action is decided by the buyer (Q-T5)';
    END IF;
    IF NEW.action = 'deploy.production' AND NEW.state = 'approved' AND NEW.instance_id IS NOT NULL AND i.managed
       AND NEW.operator_reviewed_by_person_id IS NULL THEN
      RAISE EXCEPTION 'an operated agent''s production deploy is reviewed by the operator before the client decides (Q13)';
    END IF;
  END IF;

  IF NEW.state IN ('approved','rejected') AND NEW.auto_decision IS NULL THEN
    IF NEW.approver_kind = 'buyer' AND NOT org_member_has_role(e.org_id, NEW.decided_by_user_id,
         CASE WHEN e.members_can_approve THEN ARRAY['owner','member']::role[] ELSE ARRAY['owner']::role[] END) THEN
      RAISE EXCEPTION 'buyer approvals of engagement % are decided by an owner%', e.code,
        CASE WHEN e.members_can_approve THEN ' or member' ELSE '' END;
    END IF;
    IF NEW.decided_by_person_id IS NOT NULL THEN
      PERFORM assert_same_provider(e.provider_id, catalogue_subject_provider('person', NEW.decided_by_person_id),
                                   'deciding operator ' || NEW.decided_by_person_id);
    END IF;
  END IF;
  IF NEW.operator_reviewed_by_person_id IS NOT NULL THEN
    PERFORM assert_same_provider(e.provider_id, catalogue_subject_provider('person', NEW.operator_reviewed_by_person_id),
                                 'reviewing operator ' || NEW.operator_reviewed_by_person_id);
  END IF;
  RETURN NEW;
END $$;
CREATE TRIGGER t_guard BEFORE INSERT OR UPDATE ON approvals FOR EACH ROW EXECUTE FUNCTION approvals_guard();
CREATE TRIGGER approvals_no_delete BEFORE DELETE ON approvals FOR EACH ROW EXECUTE FUNCTION refuse_mutation();

-- ---------------------------------------------------------------------------------------------------
-- Row-level security (shared: the engagement's customer and provider) and grants

ALTER TABLE tasks ENABLE ROW LEVEL SECURITY;
CREATE POLICY shared_isolation ON tasks FOR ALL TO ever_ops_app
  USING (org_id = ANY (app_org_ids()) OR provider_id = ANY (app_provider_ids()))
  WITH CHECK (org_id = ANY (app_org_ids()) OR provider_id = ANY (app_provider_ids()));
ALTER TABLE task_events ENABLE ROW LEVEL SECURITY;
CREATE POLICY shared_isolation ON task_events FOR ALL TO ever_ops_app
  USING (org_id = ANY (app_org_ids()) OR provider_id = ANY (app_provider_ids()))
  WITH CHECK (org_id = ANY (app_org_ids()) OR provider_id = ANY (app_provider_ids()));
ALTER TABLE sessions ENABLE ROW LEVEL SECURITY;
CREATE POLICY shared_isolation ON sessions FOR ALL TO ever_ops_app
  USING (org_id = ANY (app_org_ids()) OR provider_id = ANY (app_provider_ids()))
  WITH CHECK (provider_id = ANY (app_provider_ids()));   -- operators attach; staff break-glass runs on the system pool
ALTER TABLE approvals ENABLE ROW LEVEL SECURITY;
CREATE POLICY shared_isolation ON approvals FOR ALL TO ever_ops_app
  USING (org_id = ANY (app_org_ids()) OR provider_id = ANY (app_provider_ids()))
  WITH CHECK (org_id = ANY (app_org_ids()) OR provider_id = ANY (app_provider_ids()));
ALTER TABLE work_diary_entries ENABLE ROW LEVEL SECURITY;
CREATE POLICY shared_isolation ON work_diary_entries FOR ALL TO ever_ops_app
  USING (org_id = ANY (app_org_ids()) OR provider_id = ANY (app_provider_ids()))
  WITH CHECK (provider_id = ANY (app_provider_ids()));
ALTER TABLE daily_reports ENABLE ROW LEVEL SECURITY;
CREATE POLICY shared_isolation ON daily_reports FOR ALL TO ever_ops_app
  USING (org_id = ANY (app_org_ids()) OR provider_id = ANY (app_provider_ids()))
  WITH CHECK (provider_id = ANY (app_provider_ids()));   -- the lead operator writes and sends the report

GRANT SELECT, INSERT, UPDATE ON tasks, sessions, approvals, work_diary_entries, daily_reports TO ever_ops_app;
GRANT SELECT, INSERT ON task_events TO ever_ops_app;
