-- SPDX-License-Identifier: Apache-2.0
-- Ever Ops migration #9 (data-model §7): leads, hand-off tokens, engagements (channel, kind agent | team | human,
-- `gate_mode` + `trusted_action_kinds`, `deploy_envs`, `retention_days` 7–180 default 30),
-- `waiver_acceptances`, `deploy_consents`, `slot_bookings` and engagement members — data-model §4.3.
-- "Commercial" is only the slot's name: nothing here sells (D13). RLS and grants at the end of the file.
--
-- Deviations (docs/data-model-implementation.md):
--   * `waiver_ref` and `production_deploy_approved` (api-spec §7) are DERIVED in the view
--     `engagement_gate_config` from the current waiver / deploy consent rows — never stored, so they cannot drift.
--   * `engagement_members.hourly_rate_minor` is replaced by `ever_now_mirror_id` (the Ever Now mirror row frozen at
--     start): the rate keeps its Ever Now provenance (`read_at`) instead of being copied (D13).
--   * Gate rules that the data model states in prose are database constraints here: trusted kinds are only
--     class R / G kinds and never `deploy.preview` (agent-repo §3.5); a gate mode other than
--     buyer_approves needs a current waiver of that mode with the same trusted list (checked at commit); waivers
--     and deploy consents are accepted by an owner of the org; deploy consents only under no_gate, only for an
--     enabled environment and only on an engagement with an automated agent; leaving no_gate withdraws them.
--   * The `legal_versions` FKs of waivers / consents come with #16, the `trial_grants` FK of slot bookings with #13.

-- ---------------------------------------------------------------------------------------------------
-- Action-kind classes (agent-repo-spec §3.5, the one closed vocabulary): A auto, R reviewed, G gated,
-- C client-each-time, F platform floor (forbidden).
CREATE FUNCTION action_kind_class(k action_kind) RETURNS char(1) LANGUAGE sql IMMUTABLE PARALLEL SAFE AS $$
  SELECT CASE
    WHEN k IN ('message.ack','message.progress','message.retract','comment.progress','issue.comment.internal',
               'label.add','branch.push','pr.draft') THEN 'A'
    WHEN k IN ('message.reply','message.post','comment.issue','comment.pr','issue.create','issue.update',
               'issue.transition','issue.assign','issue.close','pr.ready','pr.review','deploy.preview') THEN 'R'
    WHEN k IN ('message.external','email.send','branch.delete','dependency.add','migration.run','spend.external',
               'secret.read','repo.create','webhook.create') THEN 'G'
    WHEN k IN ('pr.merge','deploy.production') THEN 'C'
    WHEN k IN ('branch.push_default','branch.force_push','secret.write','repo.delete','repo.settings',
               'member.invite') THEN 'F'
  END $$;

-- Kinds a provider may mark trusted under provider_decides: class R and G only, never a deploy or a merge.
CREATE FUNCTION trusted_kinds_allowed(kinds action_kind[]) RETURNS boolean LANGUAGE sql IMMUTABLE PARALLEL SAFE AS $$
  SELECT coalesce(bool_and(action_kind_class(k) IN ('R','G') AND k <> 'deploy.preview'), true)
  FROM unnest(kinds) AS k $$;

-- ---------------------------------------------------------------------------------------------------
-- Tables

CREATE TABLE leads (                                  -- trial requests and hand-offs that reach Ever Ops (never from an `ever_now_only` provider's site)
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  provider_id uuid REFERENCES providers(id),           -- NULL = Ever Ops direct, unassigned (staff only)
  source text NOT NULL CHECK (source IN ('trial_form','contact_form','diagnosis_call','ever_now','ever_works','upwork',
                                         'referral','agency_site','ever_ops_direct')),
  source_site text,
  name text NOT NULL, email citext NOT NULL, company text, website text,
  company_key citext,                                  -- registrable domain (billing spec §9.2)
  wants text NOT NULL CHECK (wants IN ('agents','humans','both','team')),
  description text, repo_urls text[] NOT NULL DEFAULT '{}',
  chat_tool text, tracker text, budget_range text,
  desired_agent_profile_id uuid REFERENCES agent_profiles(id),
  desired_team_id uuid REFERENCES teams(id),
  org_id uuid REFERENCES organizations(id),            -- set on conversion
  status text NOT NULL DEFAULT 'new'
    CHECK (status IN ('new','contacted','diagnosis_booked','plan_sent','won','lost','spam')),
  consent jsonb NOT NULL CHECK (jsonb_typeof(consent) = 'object'),   -- {terms_version, privacy_version, marketing}
  email_verified_at timestamptz,                       -- honeypot + rate limits + e-mail verification, no captcha
  utm jsonb, ip inet,
  anonymised_at timestamptz,                           -- applicant PII overwritten 12 months after close (D16)
  created_at timestamptz NOT NULL DEFAULT now(), updated_at timestamptz NOT NULL DEFAULT now());
CREATE INDEX leads_status_idx ON leads (status, created_at DESC);
CREATE INDEX leads_company_key_idx ON leads (company_key);
CREATE INDEX leads_provider_idx ON leads (provider_id, status, created_at DESC);

CREATE TABLE handoff_tokens (                         -- the three onboarding doors + agency-site trial leads
  token_sha256 bytea PRIMARY KEY CHECK (length(token_sha256) = 32),   -- only the hash of the 256-bit token
  kind handoff_kind NOT NULL,
  provider_id uuid NOT NULL REFERENCES providers(id),
  intent text NOT NULL CHECK (intent IN ('trial','hire','activate')),
  agent_profile_id uuid REFERENCES agent_profiles(id), team_id uuid REFERENCES teams(id),
  lead_id uuid REFERENCES leads(id),
  org_id uuid REFERENCES organizations(id),            -- the pending_claim org an Ever Now order created
  engagement_id uuid,                                  -- FK below
  external_ref text,                                   -- Ever Now slot id, Ever Works workspace id
  payload jsonb NOT NULL DEFAULT '{}'::jsonb CHECK (jsonb_typeof(payload) = 'object'),   -- prefill, never secrets
  email_hint citext,
  expires_at timestamptz NOT NULL,                     -- 14 days
  redeemed_at timestamptz, redeemed_by uuid REFERENCES users(id),
  created_at timestamptz NOT NULL DEFAULT now(),
  CHECK (num_nonnulls(agent_profile_id, team_id) <= 1),
  CHECK ((redeemed_at IS NULL) = (redeemed_by IS NULL)),
  CHECK (expires_at > created_at));

CREATE TABLE engagements (                            -- exactly one customer org × exactly one provider (D5, D10)
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  org_id uuid NOT NULL REFERENCES organizations(id),
  provider_id uuid NOT NULL REFERENCES providers(id),
  team_id uuid REFERENCES teams(id),                   -- team engagements; the team's provider = provider (trigger)
  kind engagement_kind NOT NULL DEFAULT 'agent',       -- 'agent' | 'team' | 'human' (human hours, no instances)
  team_billing_mode team_billing_mode,                 -- frozen from the mirrored teams.billing_mode at start
  code text NOT NULL CHECK (code ~ '^[A-Z0-9][A-Z0-9-]{1,31}$'),   -- 'ACME-01', unique per org
  channel channel_kind NOT NULL,                       -- 'ever_now' | 'ever_works' | 'direct' (no money in Ever Ops, D13)
  direct_source text CHECK (direct_source IN ('provider_site','upwork','offline')),
  external_contract_ref text,
  state engagement_state NOT NULL DEFAULT 'draft',
  lead_operator_person_id uuid REFERENCES people(id),  -- same provider (trigger)
  account_lead_user_id uuid REFERENCES users(id),
  plan jsonb NOT NULL DEFAULT '{}'::jsonb CHECK (jsonb_typeof(plan) = 'object'),
  ever_now_profile_link_id uuid REFERENCES ever_now_profile_links(id),   -- the profile bought; same provider (trigger)
  external_ref text,
  external_buyer_ref text,
  gate_mode gate_mode NOT NULL DEFAULT 'buyer_approves',   -- other modes need a current waiver
  trusted_action_kinds action_kind[] NOT NULL DEFAULT '{}',   -- provider_decides only; class R / G, never deploy or merge
  deploy_envs text[] NOT NULL DEFAULT '{}',            -- environments a client owner enabled; default none
  members_can_approve boolean NOT NULL DEFAULT false,
  merge_enabled boolean NOT NULL DEFAULT false,        -- "agent may merge" (pr.merge, class C): each merge still approved
  notify_thresholds_pct int[] NOT NULL DEFAULT '{80,100}',
  legal_hold boolean NOT NULL DEFAULT false,           -- stops the retention wipe in Ever One until released
  retention_days int NOT NULL DEFAULT 30 CHECK (retention_days BETWEEN 7 AND 180),
  starts_at timestamptz,                               -- booked start (slot_bookings)
  kickoff_brief_at timestamptz,
  started_at timestamptz, ended_at timestamptz,
  retention_until timestamptz,                         -- = ended_at + retention_days (trigger)
  archived_at timestamptz,
  created_at timestamptz NOT NULL DEFAULT now(), updated_at timestamptz NOT NULL DEFAULT now(),
  UNIQUE (org_id, code),
  CHECK ((kind = 'team') = (team_id IS NOT NULL)),
  CHECK ((kind = 'team') = (team_billing_mode IS NOT NULL)),
  CHECK (gate_mode = 'provider_decides' OR cardinality(trusted_action_kinds) = 0),
  CONSTRAINT engagements_trusted_kinds_allowed CHECK (trusted_kinds_allowed(trusted_action_kinds)),
  CHECK ((channel = 'direct') = (direct_source IS NOT NULL)),
  CONSTRAINT engagements_deploy_envs_named CHECK (
    array_position(deploy_envs, NULL) IS NULL AND array_position(deploy_envs, '') IS NULL),
  CHECK (ended_at IS NULL OR started_at IS NULL OR ended_at >= started_at),
  CONSTRAINT engagements_retention_until CHECK (
    (ended_at IS NULL AND retention_until IS NULL)
    OR (ended_at IS NOT NULL AND retention_until = ended_at + make_interval(days => retention_days))),
  CHECK (state <> 'ended' OR ended_at IS NOT NULL));
CREATE INDEX engagements_org_idx ON engagements (org_id, state);
CREATE INDEX engagements_provider_idx ON engagements (provider_id, state);
CREATE INDEX engagements_team_idx ON engagements (team_id) WHERE team_id IS NOT NULL;
ALTER TABLE handoff_tokens ADD CONSTRAINT handoff_tokens_engagement_fk FOREIGN KEY (engagement_id) REFERENCES engagements(id);

CREATE TABLE waiver_acceptances (                     -- the versioned waiver behind provider_decides / no_gate
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  engagement_id uuid NOT NULL REFERENCES engagements(id),
  org_id uuid NOT NULL REFERENCES organizations(id),   -- = the engagement's (trigger)
  provider_id uuid NOT NULL REFERENCES providers(id),  -- = the engagement's (trigger)
  gate_mode gate_mode NOT NULL CHECK (gate_mode IN ('provider_decides','no_gate')),
  legal_version_id uuid NOT NULL,                      -- FK legal_versions (#16): 'gate_waiver_provider_decides' | 'gate_waiver_no_gate'
  waiver_text_sha256 bytea NOT NULL CHECK (length(waiver_text_sha256) = 32),
  trusted_action_kinds action_kind[] NOT NULL DEFAULT '{}',   -- provider_decides: the trusted list the customer saw
  accepted_by uuid NOT NULL REFERENCES users(id),      -- an owner of the org (trigger)
  accepted_at timestamptz NOT NULL DEFAULT now(), ip_hash bytea,
  withdrawn_at timestamptz, withdrawn_by uuid REFERENCES users(id),
  CHECK (gate_mode = 'provider_decides' OR cardinality(trusted_action_kinds) = 0),
  CONSTRAINT waiver_acceptances_trusted_kinds_allowed CHECK (trusted_kinds_allowed(trusted_action_kinds)),
  CHECK (withdrawn_at IS NULL OR withdrawn_at >= accepted_at));
  -- a waiver NEVER covers production deploys or merges (class C): see approvals (#11) and deploy_consents
CREATE UNIQUE INDEX waiver_acceptances_current ON waiver_acceptances (engagement_id) WHERE withdrawn_at IS NULL;

CREATE TABLE deploy_consents (                        -- the client's STANDING approval of production deploys to
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(),      --   one environment — only under no_gate, only for automated agents,
  engagement_id uuid NOT NULL REFERENCES engagements(id),   -- a separate explicit opt-in (never implied by the waiver)
  org_id uuid NOT NULL REFERENCES organizations(id),
  provider_id uuid NOT NULL REFERENCES providers(id),
  env text NOT NULL CHECK (length(env) > 0),           -- must be in engagements.deploy_envs (trigger)
  gate_mode gate_mode NOT NULL CHECK (gate_mode = 'no_gate'),
  legal_version_id uuid NOT NULL,                      -- FK legal_versions (#16): 'deploy_consent'
  consent_text_sha256 bytea NOT NULL CHECK (length(consent_text_sha256) = 32),
  accepted_by uuid NOT NULL REFERENCES users(id),      -- an owner of the org (trigger)
  accepted_at timestamptz NOT NULL DEFAULT now(), ip_hash bytea,
  withdrawn_at timestamptz, withdrawn_by uuid REFERENCES users(id),
  CHECK (withdrawn_at IS NULL OR withdrawn_at >= accepted_at));
CREATE UNIQUE INDEX deploy_consents_current ON deploy_consents (engagement_id, env) WHERE withdrawn_at IS NULL;

CREATE TABLE slot_bookings (                          -- trials and hires booked into the next free operator slot
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  provider_id uuid NOT NULL REFERENCES providers(id),
  org_id uuid NOT NULL REFERENCES organizations(id),
  engagement_id uuid REFERENCES engagements(id),       -- same org / provider (trigger)
  trial_grant_id uuid,                                 -- FK trial_grants (#13)
  kind text NOT NULL CHECK (kind IN ('trial','hire','team_trial','team_hire','instant')),   -- instant = automated agent
  agent_profile_id uuid REFERENCES agent_profiles(id), team_id uuid REFERENCES teams(id),
  operator_slot_ids uuid[] NOT NULL DEFAULT '{}',      -- the operator_slots held / booked (same provider, trigger)
  operator_person_id uuid REFERENCES people(id),       -- the operator assigned from the slot (same provider)
  starts_at timestamptz NOT NULL, ends_at timestamptz,
  ever_now_slot_id text,
  state text NOT NULL DEFAULT 'held' CHECK (state IN ('held','confirmed','started','completed','rescheduled','cancelled')),
  rescheduled_from uuid REFERENCES slot_bookings(id), reason text,
  created_at timestamptz NOT NULL DEFAULT now(), updated_at timestamptz NOT NULL DEFAULT now(),
  CHECK (num_nonnulls(agent_profile_id, team_id) = 1),
  CHECK (kind <> 'instant' OR cardinality(operator_slot_ids) = 0),
  CHECK ((kind IN ('team_trial','team_hire')) = (team_id IS NOT NULL)),
  CHECK (ends_at IS NULL OR ends_at > starts_at));
CREATE INDEX slot_bookings_provider_idx ON slot_bookings (provider_id, starts_at) WHERE state IN ('held','confirmed');

CREATE TABLE engagement_members (                     -- humans contracted on the engagement (agents are instances)
  engagement_id uuid NOT NULL REFERENCES engagements(id),
  person_id uuid NOT NULL REFERENCES people(id),
  org_id uuid NOT NULL REFERENCES organizations(id),   -- = the engagement's (trigger)
  provider_id uuid NOT NULL REFERENCES providers(id),  -- = the engagement's = the person's (trigger)
  team_member_id uuid REFERENCES team_members(id),     -- a team engagement's human member (same team, trigger)
  human_role human_role NOT NULL,
  billing text NOT NULL CHECK (billing IN ('pool','upwork_record','team_hour','team_member','human_hours')),
  ever_now_mirror_id uuid REFERENCES ever_now_price_mirror(id),   -- the Ever Now mirror row frozen at start (team_member /
                                                       --   human_hours on Ever Now engagements); deviation: no copied rate
  started_at timestamptz NOT NULL, ended_at timestamptz,
  PRIMARY KEY (engagement_id, person_id, started_at),
  CHECK (ended_at IS NULL OR ended_at > started_at));

-- What the agent runtime reads from Ever Ops for one engagement (api-spec §7): derived, never stored.
CREATE VIEW engagement_gate_config WITH (security_invoker = true) AS
SELECT e.id AS engagement_id, e.org_id, e.provider_id, e.gate_mode, e.trusted_action_kinds, e.deploy_envs,
       e.merge_enabled, e.members_can_approve, e.retention_days, e.legal_hold,
       (SELECT w.id FROM waiver_acceptances w
         WHERE w.engagement_id = e.id AND w.withdrawn_at IS NULL AND w.gate_mode = e.gate_mode) AS waiver_ref,
       EXISTS (SELECT 1 FROM deploy_consents d
                WHERE d.engagement_id = e.id AND d.withdrawn_at IS NULL AND d.env = 'production'
                  AND e.gate_mode = 'no_gate' AND 'production' = ANY (e.deploy_envs)) AS production_deploy_approved,
       ARRAY(SELECT d.env FROM deploy_consents d
              WHERE d.engagement_id = e.id AND d.withdrawn_at IS NULL AND e.gate_mode = 'no_gate'
                AND d.env = ANY (e.deploy_envs) ORDER BY d.env) AS standing_deploy_envs
FROM engagements e;

-- ---------------------------------------------------------------------------------------------------
-- Guards

CREATE TRIGGER t_upd BEFORE UPDATE ON leads FOR EACH ROW EXECUTE FUNCTION set_updated_at();
CREATE TRIGGER t_upd BEFORE UPDATE ON engagements FOR EACH ROW EXECUTE FUNCTION set_updated_at();
CREATE TRIGGER t_upd BEFORE UPDATE ON slot_bookings FOR EACH ROW EXECUTE FUNCTION set_updated_at();

-- Whether `uid` holds a live membership with one of `roles` in `org`.
CREATE FUNCTION org_member_has_role(org uuid, uid uuid, roles role[]) RETURNS boolean
  LANGUAGE sql STABLE SECURITY DEFINER SET search_path = public, pg_temp AS $$
  SELECT EXISTS (SELECT 1 FROM memberships m WHERE m.org_id = org AND m.user_id = uid
                   AND m.archived_at IS NULL AND m.role = ANY (roles)) $$;

CREATE FUNCTION leads_guard() RETURNS trigger
  LANGUAGE plpgsql SECURITY DEFINER SET search_path = public, pg_temp AS $$
BEGIN
  IF NEW.desired_agent_profile_id IS NOT NULL THEN
    PERFORM assert_same_provider(NEW.provider_id, catalogue_subject_provider('agent', NEW.desired_agent_profile_id),
                                 'desired agent ' || NEW.desired_agent_profile_id);
  END IF;
  IF NEW.desired_team_id IS NOT NULL THEN
    PERFORM assert_same_provider(NEW.provider_id, catalogue_subject_provider('team', NEW.desired_team_id),
                                 'desired team ' || NEW.desired_team_id);
  END IF;
  RETURN NEW;
END $$;
CREATE TRIGGER t_guard BEFORE INSERT OR UPDATE ON leads FOR EACH ROW EXECUTE FUNCTION leads_guard();

CREATE FUNCTION handoff_tokens_guard() RETURNS trigger
  LANGUAGE plpgsql SECURITY DEFINER SET search_path = public, pg_temp AS $$
BEGIN
  IF NEW.agent_profile_id IS NOT NULL THEN
    PERFORM assert_same_provider(NEW.provider_id, catalogue_subject_provider('agent', NEW.agent_profile_id),
                                 'agent ' || NEW.agent_profile_id);
  END IF;
  IF NEW.team_id IS NOT NULL THEN
    PERFORM assert_same_provider(NEW.provider_id, catalogue_subject_provider('team', NEW.team_id), 'team ' || NEW.team_id);
  END IF;
  IF NEW.engagement_id IS NOT NULL THEN
    PERFORM assert_same_provider(NEW.provider_id, (SELECT provider_id FROM engagements WHERE id = NEW.engagement_id),
                                 'engagement ' || NEW.engagement_id);
  END IF;
  IF TG_OP = 'UPDATE' AND (NEW.token_sha256, NEW.kind, NEW.provider_id, NEW.intent, NEW.expires_at)
       IS DISTINCT FROM (OLD.token_sha256, OLD.kind, OLD.provider_id, OLD.intent, OLD.expires_at) THEN
    RAISE EXCEPTION 'a hand-off token is immutable (only its redemption and links may be set)';
  END IF;
  IF TG_OP = 'UPDATE' AND OLD.redeemed_at IS NOT NULL AND NEW.redeemed_at IS DISTINCT FROM OLD.redeemed_at THEN
    RAISE EXCEPTION 'hand-off token already redeemed';
  END IF;
  RETURN NEW;
END $$;
CREATE TRIGGER t_guard BEFORE INSERT OR UPDATE ON handoff_tokens FOR EACH ROW EXECUTE FUNCTION handoff_tokens_guard();

-- engagements: same provider everywhere; the team mode freezes when the engagement leaves draft; retention_until
-- follows ended_at; leaving no_gate withdraws the standing deploy consents.
CREATE FUNCTION engagements_guard() RETURNS trigger
  LANGUAGE plpgsql SECURITY DEFINER SET search_path = public, pg_temp AS $$
DECLARE
  link_provider uuid;
BEGIN
  IF TG_OP = 'UPDATE' AND (NEW.org_id, NEW.provider_id, NEW.kind, NEW.channel)
       IS DISTINCT FROM (OLD.org_id, OLD.provider_id, OLD.kind, OLD.channel) THEN
    RAISE EXCEPTION 'an engagement never changes its customer, provider, kind or channel (D10)';
  END IF;
  IF NEW.team_id IS NOT NULL THEN
    PERFORM assert_same_provider(NEW.provider_id, catalogue_subject_provider('team', NEW.team_id), 'team ' || NEW.team_id);
  END IF;
  IF NEW.lead_operator_person_id IS NOT NULL THEN
    PERFORM assert_same_provider(NEW.provider_id, catalogue_subject_provider('person', NEW.lead_operator_person_id),
                                 'lead operator ' || NEW.lead_operator_person_id);
  END IF;
  IF NEW.ever_now_profile_link_id IS NOT NULL THEN
    SELECT provider_id INTO link_provider FROM ever_now_profile_links WHERE id = NEW.ever_now_profile_link_id;
    PERFORM assert_same_provider(NEW.provider_id, link_provider, 'Ever Now profile link ' || NEW.ever_now_profile_link_id);
  END IF;
  IF TG_OP = 'UPDATE' AND OLD.state <> 'draft' AND NEW.team_billing_mode IS DISTINCT FROM OLD.team_billing_mode THEN
    RAISE EXCEPTION 'the team billing mode is frozen once the engagement started (an Ever Now change applies to new purchases)';
  END IF;
  IF NEW.ended_at IS NOT NULL THEN
    NEW.retention_until := NEW.ended_at + make_interval(days => NEW.retention_days);
  ELSE
    NEW.retention_until := NULL;
  END IF;
  RETURN NEW;
END $$;
CREATE TRIGGER t_guard BEFORE INSERT OR UPDATE ON engagements FOR EACH ROW EXECUTE FUNCTION engagements_guard();

CREATE FUNCTION engagements_after_mode_change() RETURNS trigger
  LANGUAGE plpgsql SECURITY DEFINER SET search_path = public, pg_temp AS $$
BEGIN
  IF OLD.gate_mode = 'no_gate' AND NEW.gate_mode <> 'no_gate' THEN
    UPDATE deploy_consents SET withdrawn_at = greatest(now(), accepted_at)
     WHERE engagement_id = NEW.id AND withdrawn_at IS NULL;
  END IF;
  RETURN NULL;
END $$;
CREATE TRIGGER t_mode_change AFTER UPDATE OF gate_mode ON engagements
  FOR EACH ROW EXECUTE FUNCTION engagements_after_mode_change();

-- Checked at commit: a gate mode other than buyer_approves has a current waiver of that mode with the same trusted
-- list; a team engagement that is running stays within the team's concurrency.
CREATE FUNCTION engagements_waiver_guard() RETURNS trigger
  LANGUAGE plpgsql SECURITY DEFINER SET search_path = public, pg_temp AS $$
DECLARE
  e engagements%ROWTYPE;
  w waiver_acceptances%ROWTYPE;
  eid uuid;
  running int;
  cap int;
BEGIN
  IF TG_TABLE_NAME = 'engagements' THEN
    eid := NEW.id;
  ELSE
    eid := NEW.engagement_id;
  END IF;
  SELECT * INTO e FROM engagements WHERE id = eid;
  IF e.gate_mode <> 'buyer_approves' THEN
    SELECT * INTO w FROM waiver_acceptances WHERE engagement_id = e.id AND withdrawn_at IS NULL;
    IF NOT FOUND OR w.gate_mode <> e.gate_mode THEN
      RAISE EXCEPTION 'engagement % is in gate mode % without a current waiver of that mode (Q-T5)', e.code, e.gate_mode;
    END IF;
    IF e.gate_mode = 'provider_decides'
       AND NOT (e.trusted_action_kinds @> w.trusted_action_kinds AND w.trusted_action_kinds @> e.trusted_action_kinds) THEN
      RAISE EXCEPTION 'engagement % trusts kinds the customer''s waiver does not list: a change needs a new waiver', e.code;
    END IF;
  END IF;
  IF e.team_id IS NOT NULL AND e.state IN ('trial','active') THEN
    SELECT concurrency INTO cap FROM teams WHERE id = e.team_id;
    SELECT count(*) INTO running FROM engagements x
     WHERE x.team_id = e.team_id AND x.state IN ('trial','active') AND x.archived_at IS NULL;
    IF running > cap THEN
      RAISE EXCEPTION 'team % runs % engagements, its concurrency is % (Q-N6)', e.team_id, running, cap;
    END IF;
  END IF;
  RETURN NULL;
END $$;
CREATE CONSTRAINT TRIGGER t_waiver_guard AFTER INSERT OR UPDATE ON engagements
  DEFERRABLE INITIALLY DEFERRED FOR EACH ROW EXECUTE FUNCTION engagements_waiver_guard();

CREATE FUNCTION engagement_child_guard() RETURNS trigger
  LANGUAGE plpgsql SECURITY DEFINER SET search_path = public, pg_temp AS $$
DECLARE
  e engagements%ROWTYPE;
BEGIN
  SELECT * INTO e FROM engagements WHERE id = NEW.engagement_id;
  IF NOT FOUND THEN
    RAISE EXCEPTION 'engagement % does not exist', NEW.engagement_id;
  END IF;
  IF TG_OP = 'INSERT' THEN
    NEW.org_id := coalesce(NEW.org_id, e.org_id);
    NEW.provider_id := coalesce(NEW.provider_id, e.provider_id);
  END IF;
  IF NEW.org_id IS DISTINCT FROM e.org_id OR NEW.provider_id IS DISTINCT FROM e.provider_id THEN
    RAISE EXCEPTION '% row names org % / provider %, but engagement % is org % / provider %',
      TG_TABLE_NAME, NEW.org_id, NEW.provider_id, e.code, e.org_id, e.provider_id;
  END IF;
  RETURN NEW;
END $$;

-- waivers and consents: owner-accepted, withdraw-only after insert
CREATE FUNCTION acceptance_guard() RETURNS trigger
  LANGUAGE plpgsql SECURITY DEFINER SET search_path = public, pg_temp AS $$
DECLARE
  e engagements%ROWTYPE;
BEGIN
  IF TG_OP = 'INSERT' THEN
    IF NOT org_member_has_role(NEW.org_id, NEW.accepted_by, ARRAY['owner']::role[]) THEN
      RAISE EXCEPTION '% must be accepted by an owner of the org (step-up)', TG_TABLE_NAME;
    END IF;
    IF TG_TABLE_NAME = 'deploy_consents' THEN
      SELECT * INTO e FROM engagements WHERE id = NEW.engagement_id;
      IF e.gate_mode <> 'no_gate' THEN
        RAISE EXCEPTION 'a standing deploy consent exists only under no_gate (H1); engagement % is %', e.code, e.gate_mode;
      END IF;
      IF NOT (NEW.env = ANY (e.deploy_envs)) THEN
        RAISE EXCEPTION 'environment % is not enabled for deploys on engagement % (Q13)', NEW.env, e.code;
      END IF;
      IF NOT engagement_has_automated_agent(e.id) THEN
        RAISE EXCEPTION 'engagement % has no automated agent: operated agents ask the client for every deploy (H1)', e.code;
      END IF;
    END IF;
    RETURN NEW;
  END IF;
  IF (to_jsonb(NEW) - 'withdrawn_at' - 'withdrawn_by') IS DISTINCT FROM (to_jsonb(OLD) - 'withdrawn_at' - 'withdrawn_by') THEN
    RAISE EXCEPTION '% is append-only: only withdrawn_at / withdrawn_by may be set', TG_TABLE_NAME;
  END IF;
  IF OLD.withdrawn_at IS NOT NULL THEN
    RAISE EXCEPTION '% % is already withdrawn', TG_TABLE_NAME, OLD.id;
  END IF;
  RETURN NEW;
END $$;
CREATE TRIGGER t_child BEFORE INSERT OR UPDATE ON waiver_acceptances FOR EACH ROW EXECUTE FUNCTION engagement_child_guard();
CREATE TRIGGER t_guard BEFORE INSERT OR UPDATE ON waiver_acceptances FOR EACH ROW EXECUTE FUNCTION acceptance_guard();
CREATE TRIGGER waiver_acceptances_no_delete BEFORE DELETE ON waiver_acceptances FOR EACH ROW EXECUTE FUNCTION refuse_mutation();
CREATE CONSTRAINT TRIGGER t_waiver_guard AFTER INSERT OR UPDATE ON waiver_acceptances
  DEFERRABLE INITIALLY DEFERRED FOR EACH ROW EXECUTE FUNCTION engagements_waiver_guard();
CREATE TRIGGER t_child BEFORE INSERT OR UPDATE ON deploy_consents FOR EACH ROW EXECUTE FUNCTION engagement_child_guard();
CREATE TRIGGER t_guard BEFORE INSERT OR UPDATE ON deploy_consents FOR EACH ROW EXECUTE FUNCTION acceptance_guard();
CREATE TRIGGER deploy_consents_no_delete BEFORE DELETE ON deploy_consents FOR EACH ROW EXECUTE FUNCTION refuse_mutation();

-- Whether an engagement includes an automated (managed = false) agent: one of its instances, its team's current
-- members, or the agent its Ever Now profile link names. Instances come with #10 (plpgsql resolves at call time).
CREATE FUNCTION engagement_has_automated_agent(eng uuid) RETURNS boolean
  LANGUAGE plpgsql STABLE SECURITY DEFINER SET search_path = public, pg_temp AS $$
BEGIN
  RETURN EXISTS (SELECT 1 FROM agent_instances ai WHERE ai.engagement_id = eng AND NOT ai.managed)
      OR EXISTS (SELECT 1 FROM engagements e JOIN team_members tm ON tm.team_id = e.team_id
                  WHERE e.id = eng AND tm.member_kind = 'agent' AND tm.managed IS FALSE AND upper_inf(tm.active_during))
      OR EXISTS (SELECT 1 FROM engagements e JOIN ever_now_profile_links l ON l.id = e.ever_now_profile_link_id
                   JOIN agent_profiles a ON l.subject_kind = 'agent' AND a.id = l.subject_id
                  WHERE e.id = eng AND NOT a.managed);
END $$;

CREATE FUNCTION slot_bookings_guard() RETURNS trigger
  LANGUAGE plpgsql SECURITY DEFINER SET search_path = public, pg_temp AS $$
DECLARE
  e engagements%ROWTYPE;
BEGIN
  IF NEW.engagement_id IS NOT NULL THEN
    SELECT * INTO e FROM engagements WHERE id = NEW.engagement_id;
    IF NEW.org_id IS DISTINCT FROM e.org_id OR NEW.provider_id IS DISTINCT FROM e.provider_id THEN
      RAISE EXCEPTION 'slot booking names another org / provider than engagement %', e.code;
    END IF;
  END IF;
  IF NEW.agent_profile_id IS NOT NULL THEN
    PERFORM assert_same_provider(NEW.provider_id, catalogue_subject_provider('agent', NEW.agent_profile_id),
                                 'agent ' || NEW.agent_profile_id);
  END IF;
  IF NEW.team_id IS NOT NULL THEN
    PERFORM assert_same_provider(NEW.provider_id, catalogue_subject_provider('team', NEW.team_id), 'team ' || NEW.team_id);
  END IF;
  IF NEW.operator_person_id IS NOT NULL THEN
    PERFORM assert_same_provider(NEW.provider_id, catalogue_subject_provider('person', NEW.operator_person_id),
                                 'operator ' || NEW.operator_person_id);
  END IF;
  IF EXISTS (SELECT 1 FROM unnest(NEW.operator_slot_ids) AS s(id)
              WHERE NOT EXISTS (SELECT 1 FROM operator_slots o WHERE o.id = s.id AND o.provider_id = NEW.provider_id)) THEN
    RAISE EXCEPTION 'slot booking holds operator slots that are not slots of provider %', NEW.provider_id;
  END IF;
  RETURN NEW;
END $$;
CREATE TRIGGER t_guard BEFORE INSERT OR UPDATE ON slot_bookings FOR EACH ROW EXECUTE FUNCTION slot_bookings_guard();

CREATE FUNCTION engagement_members_guard() RETURNS trigger
  LANGUAGE plpgsql SECURITY DEFINER SET search_path = public, pg_temp AS $$
DECLARE
  e engagements%ROWTYPE;
  m ever_now_price_mirror%ROWTYPE;
BEGIN
  SELECT * INTO e FROM engagements WHERE id = NEW.engagement_id;
  PERFORM assert_same_provider(e.provider_id, catalogue_subject_provider('person', NEW.person_id), 'person ' || NEW.person_id);
  IF NEW.team_member_id IS NOT NULL AND NOT EXISTS (
       SELECT 1 FROM team_members tm WHERE tm.id = NEW.team_member_id AND tm.team_id = e.team_id
         AND tm.person_id = NEW.person_id) THEN
    RAISE EXCEPTION 'team member % is not this person''s seat in the engagement''s team', NEW.team_member_id;
  END IF;
  IF NEW.ever_now_mirror_id IS NOT NULL THEN
    SELECT * INTO m FROM ever_now_price_mirror WHERE id = NEW.ever_now_mirror_id;
    IF m.provider_id IS DISTINCT FROM e.provider_id THEN
      RAISE EXCEPTION 'price mirror % belongs to another provider', NEW.ever_now_mirror_id;
    END IF;
  END IF;
  RETURN NEW;
END $$;
CREATE TRIGGER t_child BEFORE INSERT OR UPDATE ON engagement_members FOR EACH ROW EXECUTE FUNCTION engagement_child_guard();
CREATE TRIGGER t_guard BEFORE INSERT OR UPDATE ON engagement_members FOR EACH ROW EXECUTE FUNCTION engagement_members_guard();

-- ---------------------------------------------------------------------------------------------------
-- Row-level security (§3.4, §8) and grants

-- leads and hand-off tokens: provider (a NULL provider = Ever Ops direct, staff only)
ALTER TABLE leads ENABLE ROW LEVEL SECURITY;
CREATE POLICY provider_isolation ON leads FOR ALL TO ever_ops_app
  USING (provider_id = ANY (app_provider_ids())) WITH CHECK (provider_id = ANY (app_provider_ids()));
ALTER TABLE handoff_tokens ENABLE ROW LEVEL SECURITY;
CREATE POLICY provider_isolation ON handoff_tokens FOR ALL TO ever_ops_app
  USING (provider_id = ANY (app_provider_ids())) WITH CHECK (provider_id = ANY (app_provider_ids()));

-- (b) shared: the customer org and the provider of the engagement see it, nobody else
ALTER TABLE engagements ENABLE ROW LEVEL SECURITY;
CREATE POLICY shared_isolation ON engagements FOR ALL TO ever_ops_app
  USING (org_id = ANY (app_org_ids()) OR provider_id = ANY (app_provider_ids()))
  WITH CHECK (org_id = ANY (app_org_ids()) OR provider_id = ANY (app_provider_ids()));
ALTER TABLE waiver_acceptances ENABLE ROW LEVEL SECURITY;
CREATE POLICY shared_isolation ON waiver_acceptances FOR ALL TO ever_ops_app
  USING (org_id = ANY (app_org_ids()) OR provider_id = ANY (app_provider_ids()))
  WITH CHECK (org_id = ANY (app_org_ids()));          -- only the customer accepts or withdraws a waiver
ALTER TABLE deploy_consents ENABLE ROW LEVEL SECURITY;
CREATE POLICY shared_isolation ON deploy_consents FOR ALL TO ever_ops_app
  USING (org_id = ANY (app_org_ids()) OR provider_id = ANY (app_provider_ids()))
  WITH CHECK (org_id = ANY (app_org_ids()));          -- only the customer gives or withdraws a consent
ALTER TABLE slot_bookings ENABLE ROW LEVEL SECURITY;
CREATE POLICY shared_isolation ON slot_bookings FOR ALL TO ever_ops_app
  USING (org_id = ANY (app_org_ids()) OR provider_id = ANY (app_provider_ids()))
  WITH CHECK (org_id = ANY (app_org_ids()) OR provider_id = ANY (app_provider_ids()));
ALTER TABLE engagement_members ENABLE ROW LEVEL SECURITY;
CREATE POLICY shared_isolation ON engagement_members FOR ALL TO ever_ops_app
  USING (org_id = ANY (app_org_ids()) OR provider_id = ANY (app_provider_ids()))
  WITH CHECK (provider_id = ANY (app_provider_ids()));   -- the provider assigns its people

GRANT SELECT, INSERT, UPDATE ON leads, handoff_tokens, engagements, waiver_acceptances, deploy_consents,
  slot_bookings, engagement_members TO ever_ops_app;
GRANT SELECT ON engagement_gate_config TO ever_ops_app, ever_ops_worker, ever_ops_ro;
