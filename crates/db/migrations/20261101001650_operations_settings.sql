-- SPDX-License-Identifier: Apache-2.0
-- Ever Ops migration #17a (data-model §7): the tables the console, customer app, admin and provider portal screens
-- need (data-model §4.13) — needs-a-look items, on-call shifts, report schedules, engagement
-- notes, operator availability (feeds operator_slots), notification preferences and the in-app bell, support
-- requests, exports, the own-DB analytics copy, outbound webhook endpoints and deliveries, instance instructions,
-- provider applications, tiers, SLAs, moderation rules, flags, platform settings, two-person pending
-- actions, the "List on Ever Now" push log and per-provider integrations; then FK providers.application_id.
-- RLS and grants at the end. Tables with a tenant column that the app never reads are listed, with their reason,
-- in tools/tenancy-exempt.txt.

-- operator console ---------------------------------------------------------------------------------------------
CREATE TABLE needs_a_look_items (
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  provider_id uuid NOT NULL REFERENCES providers(id),
  kind text NOT NULL, subkind text,
  dedupe_key text NOT NULL,
  engagement_id uuid REFERENCES engagements(id), org_id uuid REFERENCES organizations(id), team_id uuid REFERENCES teams(id),
  instance_id uuid REFERENCES agent_instances(id), task_id uuid REFERENCES tasks(id), approval_id uuid REFERENCES approvals(id),
  owner_operator_person_id uuid REFERENCES people(id),
  priority text NOT NULL CHECK (priority IN ('P0','P1','P2','P3')),
  severity text NOT NULL CHECK (severity IN ('critical','warn','info')),
  title text NOT NULL CHECK (length(title) <= 120), detail text CHECK (length(detail) <= 600),
  payload jsonb NOT NULL DEFAULT '{}'::jsonb CHECK (jsonb_typeof(payload) = 'object'),
  raised_at timestamptz NOT NULL DEFAULT now(), last_seen_at timestamptz NOT NULL DEFAULT now(),
  sla_policy text, sla_due_at timestamptz, sla_paused_ms bigint NOT NULL DEFAULT 0 CHECK (sla_paused_ms >= 0),
  state text NOT NULL DEFAULT 'open' CHECK (state IN ('open','in_progress','pending_cosign','waiting_client','snoozed',
                                                      'resolved','superseded')),
  claimed_by uuid REFERENCES users(id), claimed_at timestamptz, snoozed_until timestamptz, snooze_reason text,
  resolution text CHECK (resolution IN ('approved','edited_approved','rejected','taken_over','asked_client','auto_cleared',
                                        'superseded','dismissed')),
  resolution_reason text, resolved_by uuid REFERENCES users(id), resolved_at timestamptz,
  source_event_id text,
  CHECK ((state IN ('resolved','superseded')) = (resolved_at IS NOT NULL)));
CREATE UNIQUE INDEX needs_a_look_open_key ON needs_a_look_items (provider_id, dedupe_key)
  WHERE state IN ('open','in_progress','pending_cosign','waiting_client','snoozed');
CREATE INDEX needs_a_look_queue_idx ON needs_a_look_items (provider_id, state, priority, sla_due_at);

CREATE TABLE oncall_shifts (                          -- weekly rotation per provider (provider_id NULL = Ever Ops's own)
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  provider_id uuid REFERENCES providers(id),
  person_id uuid REFERENCES people(id), staff_user_id uuid REFERENCES users(id),
  role text NOT NULL CHECK (role IN ('primary','secondary')),
  shift tstzrange NOT NULL CHECK (NOT isempty(shift)),
  CHECK (num_nonnulls(person_id, staff_user_id) = 1),
  CHECK ((provider_id IS NULL) = (staff_user_id IS NOT NULL)),
  EXCLUDE USING gist (provider_id WITH =, role WITH =, shift WITH &&));

CREATE TABLE report_schedules (                       -- daily report per engagement: send time and channels
  engagement_id uuid PRIMARY KEY REFERENCES engagements(id),
  provider_id uuid NOT NULL REFERENCES providers(id), org_id uuid NOT NULL REFERENCES organizations(id),
  send_at_local time NOT NULL DEFAULT '18:00', timezone text NOT NULL,
  channels jsonb NOT NULL DEFAULT '[]'::jsonb CHECK (jsonb_typeof(channels) = 'array'),
  enabled boolean NOT NULL DEFAULT true, updated_at timestamptz NOT NULL DEFAULT now());

CREATE TABLE engagement_notes (                       -- operators' internal notes; never shown to customers
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  engagement_id uuid NOT NULL REFERENCES engagements(id),
  provider_id uuid NOT NULL REFERENCES providers(id), org_id uuid NOT NULL REFERENCES organizations(id),
  instance_id uuid REFERENCES agent_instances(id),
  author_user_id uuid NOT NULL REFERENCES users(id), body_md text NOT NULL CHECK (length(body_md) > 0),
  pinned boolean NOT NULL DEFAULT false,
  created_at timestamptz NOT NULL DEFAULT now(), archived_at timestamptz);

CREATE TABLE operator_availability (                  -- leave and coverage (console §8.3); feeds operator_slots
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  provider_id uuid NOT NULL REFERENCES providers(id),
  person_id uuid NOT NULL REFERENCES people(id),
  period tstzrange NOT NULL CHECK (NOT isempty(period) AND NOT lower_inf(period) AND NOT upper_inf(period)),
  kind text NOT NULL CHECK (kind IN ('leave','sick','training','other')),
  coverage_operator_person_id uuid REFERENCES people(id), engagement_id uuid REFERENCES engagements(id),
  note text, created_by uuid REFERENCES users(id), created_at timestamptz NOT NULL DEFAULT now(),
  CHECK (coverage_operator_person_id IS DISTINCT FROM person_id),
  EXCLUDE USING gist (person_id WITH =, period WITH &&));

CREATE TABLE notification_prefs (                     -- per user: event × channel, quiet hours (no tenant key)
  user_id uuid PRIMARY KEY REFERENCES users(id),
  events jsonb NOT NULL DEFAULT '{}'::jsonb CHECK (jsonb_typeof(events) = 'object'),
  daily_report jsonb NOT NULL DEFAULT '{"enabled": true}'::jsonb,
  quiet_hours jsonb, updated_at timestamptz NOT NULL DEFAULT now());

-- customer app and API -------------------------------------------------------------------------------------------
CREATE TABLE notifications (                          -- the in-app bell (per user; org / provider are context only)
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  user_id uuid NOT NULL REFERENCES users(id), org_id uuid REFERENCES organizations(id), provider_id uuid REFERENCES providers(id),
  kind text NOT NULL, title text NOT NULL, body text, url text,
  dedupe_key text, created_at timestamptz NOT NULL DEFAULT now(), read_at timestamptz);
CREATE INDEX notifications_unread_idx ON notifications (user_id, created_at DESC) WHERE read_at IS NULL;
CREATE UNIQUE INDEX notifications_dedupe_key ON notifications (user_id, dedupe_key) WHERE dedupe_key IS NOT NULL;

CREATE TABLE support_requests (                       -- "Request a change" / "Contact Ever Ops"
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  org_id uuid NOT NULL REFERENCES organizations(id), provider_id uuid REFERENCES providers(id),
  engagement_id uuid REFERENCES engagements(id),
  kind text NOT NULL CHECK (kind IN ('staff_change','memory_export','platform','other')),
  routed_to text NOT NULL CHECK (routed_to IN ('provider','ever_ops')),
  message text NOT NULL CHECK (length(message) > 0),
  status text NOT NULL DEFAULT 'open' CHECK (status IN ('open','in_progress','done','declined')),
  owner_user_id uuid REFERENCES users(id), created_by uuid NOT NULL REFERENCES users(id),
  created_at timestamptz NOT NULL DEFAULT now(), updated_at timestamptz NOT NULL DEFAULT now(),
  CHECK ((routed_to = 'provider') = (provider_id IS NOT NULL)));

CREATE TABLE exports (                                -- customer data and diary exports (not the Ever One workspace export)
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  org_id uuid NOT NULL REFERENCES organizations(id), instance_id uuid REFERENCES agent_instances(id),
  kind text NOT NULL CHECK (kind IN ('org_full','diary')),
  params jsonb NOT NULL DEFAULT '{}'::jsonb CHECK (jsonb_typeof(params) = 'object'),
  status text NOT NULL DEFAULT 'queued' CHECK (status IN ('queued','building','ready','failed','expired')),
  progress_pct int NOT NULL DEFAULT 0 CHECK (progress_pct BETWEEN 0 AND 100), object_key text, expires_at timestamptz,
  requested_by uuid NOT NULL REFERENCES users(id), created_at timestamptz NOT NULL DEFAULT now(), ready_at timestamptz,
  CHECK (status <> 'ready' OR object_key IS NOT NULL));

CREATE TABLE analytics_events (                       -- own-DB copy before PostHog (13-month retention); worker only
  id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  distinct_id uuid,                                    -- NULL after an opt-out
  anon_id text, org_id uuid, name text NOT NULL,
  props jsonb NOT NULL DEFAULT '{}'::jsonb CHECK (jsonb_typeof(props) = 'object'),   -- allow-listed, no PII
  path text, locale locale_code, at timestamptz NOT NULL, forwarded_at timestamptz);
CREATE INDEX analytics_events_unforwarded_idx ON analytics_events (id) WHERE forwarded_at IS NULL;

CREATE TABLE webhook_endpoints (                      -- outbound Standard Webhooks of customers and providers
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  org_id uuid REFERENCES organizations(id), provider_id uuid REFERENCES providers(id),
  url text NOT NULL CHECK (url LIKE 'https://%'), events text[] NOT NULL CHECK (cardinality(events) > 0),
  secret_ciphertext bytea NOT NULL, kek_version int NOT NULL CHECK (kek_version > 0),   -- under the connectors KEK
  status text NOT NULL DEFAULT 'active' CHECK (status IN ('active','disabled')),
  consecutive_failures int NOT NULL DEFAULT 0 CHECK (consecutive_failures >= 0),
  created_by uuid NOT NULL REFERENCES users(id), created_at timestamptz NOT NULL DEFAULT now(), disabled_at timestamptz,
  CHECK (num_nonnulls(org_id, provider_id) = 1),
  CHECK ((status = 'disabled') = (disabled_at IS NOT NULL)));

CREATE TABLE webhook_deliveries (                     -- worker only (no tenant key; the endpoint carries it)
  id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  endpoint_id uuid NOT NULL REFERENCES webhook_endpoints(id), outbox_id text NOT NULL,
  event_type text NOT NULL, attempts int NOT NULL DEFAULT 0 CHECK (attempts >= 0), next_attempt_at timestamptz,
  last_status int, delivered_at timestamptz, given_up_at timestamptz,
  UNIQUE (endpoint_id, outbox_id));

CREATE TABLE instance_instructions (                  -- the customer's extra instructions (operator reviews before use)
  instance_id uuid NOT NULL REFERENCES agent_instances(id),
  version int NOT NULL CHECK (version > 0),
  org_id uuid NOT NULL REFERENCES organizations(id), provider_id uuid NOT NULL REFERENCES providers(id),
  text text NOT NULL CHECK (length(text) <= 4000),
  status text NOT NULL DEFAULT 'pending_review' CHECK (status IN ('pending_review','active','rejected','superseded')),
  authored_by uuid NOT NULL REFERENCES users(id), reviewed_by_person_id uuid REFERENCES people(id),
  created_at timestamptz NOT NULL DEFAULT now(), reviewed_at timestamptz,
  PRIMARY KEY (instance_id, version),
  CHECK ((status IN ('active','rejected')) <= (reviewed_by_person_id IS NOT NULL)));
CREATE UNIQUE INDEX instance_instructions_one_active ON instance_instructions (instance_id) WHERE status = 'active';

-- staff admin ----------------------------------------------------------------------------------------------------
CREATE TABLE provider_applications (                  -- the public application form; its own table
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  agency_name text NOT NULL, website_url text NOT NULL, country char(2) NOT NULL,
  contact_name text NOT NULL, work_email citext NOT NULL, team_size text,
  what_they_sell text[] NOT NULL CHECK (cardinality(what_they_sell) > 0
                                        AND what_they_sell <@ ARRAY['agents','humans','teams']::text[]),
  integrates_via text NOT NULL CHECK (integrates_via IN ('ever_now_only','direct_only','ever_now_and_direct')),
  consent jsonb NOT NULL, email_verified_at timestamptz,
  status text NOT NULL DEFAULT 'new' CHECK (status IN ('new','invited','declined','withdrawn')),
  decided_by uuid REFERENCES users(id), decided_at timestamptz, decline_reason text,
  provider_id uuid REFERENCES providers(id),           -- set by "Invite to onboard"
  anonymised_at timestamptz,                           -- contact PII overwritten 12 months after close (D16)
  created_at timestamptz NOT NULL DEFAULT now(), updated_at timestamptz NOT NULL DEFAULT now(),
  CHECK ((status = 'invited') = (provider_id IS NOT NULL)));
ALTER TABLE providers ADD CONSTRAINT providers_application_fk FOREIGN KEY (application_id) REFERENCES provider_applications(id);

CREATE TABLE tiers (                                  -- platform tiers; prices are Ever Now's
  tier tier PRIMARY KEY, label jsonb NOT NULL, trial_eligible boolean NOT NULL DEFAULT true,   -- every tier
  default_token_budget_usd_per_hour numeric(10,2), operator_ratio_target int, default_size_class text,
  updated_by uuid REFERENCES users(id), updated_at timestamptz NOT NULL DEFAULT now());

CREATE TABLE slas (                                   -- defaults per tier; providers may tighten (provider_id set), never loosen
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  tier tier NOT NULL, provider_id uuid REFERENCES providers(id),
  chat_ack_s int NOT NULL CHECK (chat_ack_s > 0), review_window_min int NOT NULL CHECK (review_window_min > 0),
  response_min int NOT NULL CHECK (response_min > 0),
  business_hours jsonb NOT NULL, holiday_calendar text,
  updated_by uuid REFERENCES users(id), updated_at timestamptz NOT NULL DEFAULT now(),
  UNIQUE NULLS NOT DISTINCT (tier, provider_id));

CREATE TABLE moderation_rules (                       -- what needs Ever Ops moderation (prices are never moderated)
  key text PRIMARY KEY,
  enabled boolean NOT NULL DEFAULT true, params jsonb NOT NULL DEFAULT '{}'::jsonb,
  auto_approve_internal boolean NOT NULL DEFAULT true, turnaround_hours int NOT NULL DEFAULT 16 CHECK (turnaround_hours > 0),
  updated_by uuid REFERENCES users(id), updated_at timestamptz NOT NULL DEFAULT now());

CREATE TABLE flags (                                  -- feature flags (admin /settings/flags)
  key text PRIMARY KEY CHECK (key ~ '^[a-z_]+\.[a-z_]+$'),
  description text NOT NULL, owner text NOT NULL,
  values jsonb NOT NULL DEFAULT '{"dev": false, "stage": false, "prod": false}'::jsonb,
  rules jsonb NOT NULL DEFAULT '{}'::jsonb,
  expires_on date, updated_by uuid REFERENCES users(id), updated_at timestamptz NOT NULL DEFAULT now());

CREATE TABLE platform_settings (                      -- staff-editable constants, every change audited
  key text PRIMARY KEY, value jsonb NOT NULL,
  updated_by uuid REFERENCES users(id), updated_at timestamptz NOT NULL DEFAULT now());

CREATE TABLE pending_actions (                        -- two-person confirmations (admin §9)
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  action text NOT NULL, target_kind text NOT NULL, target_id text NOT NULL, payload jsonb NOT NULL,
  requested_by uuid NOT NULL REFERENCES users(id), requested_at timestamptz NOT NULL DEFAULT now(),
  reason text NOT NULL CHECK (length(reason) > 0),
  confirmed_by uuid REFERENCES users(id), confirmed_at timestamptz,
  status text NOT NULL DEFAULT 'pending' CHECK (status IN ('pending','confirmed','rejected','expired','executed')),
  expires_at timestamptz NOT NULL,
  CHECK (confirmed_by IS NULL OR confirmed_by <> requested_by),          -- two people, never one
  CHECK ((status IN ('confirmed','executed')) <= (confirmed_by IS NOT NULL)),
  CHECK (expires_at > requested_at));

-- Ever Now and integrations ---------------------------------------------------------------------------------------
CREATE TABLE listing_push (                           -- a provider-entered listing value pushed to Ever Now on its behalf
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(),      --   as a REQUEST to Ever Now, never a Ever Ops price — the value
  provider_id uuid NOT NULL REFERENCES providers(id), --   counts only once Ever Now echoes it into ever_now_price_mirror
  ever_now_profile_link_id uuid NOT NULL REFERENCES ever_now_profile_links(id),
  values jsonb NOT NULL CHECK (jsonb_typeof(values) = 'object'),
  entered_by uuid NOT NULL REFERENCES users(id), entered_at timestamptz NOT NULL DEFAULT now(),
  status text NOT NULL DEFAULT 'pending' CHECK (status IN ('pending','accepted','rejected','superseded')),
  closed_at timestamptz, ever_now_response jsonb,
  CHECK ((status = 'pending') = (closed_at IS NULL)));

CREATE TABLE provider_integrations (                  -- per-provider connector settings (secrets in OpenBao / ciphertext)
  provider_id uuid NOT NULL REFERENCES providers(id),
  kind text NOT NULL CHECK (kind IN ('gauzy','posthog','slack_ops')),   -- gauzy: direct engagements only, off by default
  settings jsonb NOT NULL CHECK (jsonb_typeof(settings) = 'object'),
  secret_ref text, enabled boolean NOT NULL DEFAULT false,
  updated_by uuid REFERENCES users(id), updated_at timestamptz NOT NULL DEFAULT now(),
  PRIMARY KEY (provider_id, kind));

-- ---------------------------------------------------------------------------------------------------
-- Guards

CREATE TRIGGER t_upd BEFORE UPDATE ON support_requests FOR EACH ROW EXECUTE FUNCTION set_updated_at();
CREATE TRIGGER t_upd BEFORE UPDATE ON provider_applications FOR EACH ROW EXECUTE FUNCTION set_updated_at();
CREATE TRIGGER t_upd BEFORE UPDATE ON report_schedules FOR EACH ROW EXECUTE FUNCTION set_updated_at();
CREATE TRIGGER t_upd BEFORE UPDATE ON provider_integrations FOR EACH ROW EXECUTE FUNCTION set_updated_at();
CREATE TRIGGER t_child BEFORE INSERT OR UPDATE ON report_schedules FOR EACH ROW EXECUTE FUNCTION engagement_child_guard();
CREATE TRIGGER t_child BEFORE INSERT OR UPDATE ON engagement_notes FOR EACH ROW EXECUTE FUNCTION engagement_child_guard();
CREATE TRIGGER t_child BEFORE INSERT OR UPDATE ON instance_instructions FOR EACH ROW EXECUTE FUNCTION instance_child_guard();

-- rows of one provider that name people, engagements, teams, instances or profile links of that provider only
CREATE FUNCTION provider_refs_guard() RETURNS trigger
  LANGUAGE plpgsql SECURITY DEFINER SET search_path = public, pg_temp AS $$
DECLARE
  j jsonb := to_jsonb(NEW);
  col text;
  ref uuid;
  owner uuid;
BEGIN
  IF NEW.provider_id IS NULL THEN
    RETURN NEW;
  END IF;
  FOREACH col IN ARRAY ARRAY['person_id','owner_operator_person_id','coverage_operator_person_id'] LOOP
    ref := (j ->> col)::uuid;
    IF ref IS NOT NULL THEN
      PERFORM assert_same_provider(NEW.provider_id, catalogue_subject_provider('person', ref), col || ' ' || ref);
    END IF;
  END LOOP;
  ref := (j ->> 'team_id')::uuid;
  IF ref IS NOT NULL THEN
    PERFORM assert_same_provider(NEW.provider_id, catalogue_subject_provider('team', ref), 'team ' || ref);
  END IF;
  ref := (j ->> 'engagement_id')::uuid;
  IF ref IS NOT NULL THEN
    SELECT provider_id INTO owner FROM engagements WHERE id = ref;
    PERFORM assert_same_provider(NEW.provider_id, owner, 'engagement ' || ref);
  END IF;
  ref := (j ->> 'instance_id')::uuid;
  IF ref IS NOT NULL THEN
    SELECT provider_id INTO owner FROM agent_instances WHERE id = ref;
    PERFORM assert_same_provider(NEW.provider_id, owner, 'instance ' || ref);
  END IF;
  ref := (j ->> 'ever_now_profile_link_id')::uuid;
  IF ref IS NOT NULL THEN
    SELECT provider_id INTO owner FROM ever_now_profile_links WHERE id = ref;
    PERFORM assert_same_provider(NEW.provider_id, owner, 'Ever Now profile link ' || ref);
  END IF;
  RETURN NEW;
END $$;
CREATE TRIGGER t_refs BEFORE INSERT OR UPDATE ON needs_a_look_items FOR EACH ROW EXECUTE FUNCTION provider_refs_guard();
CREATE TRIGGER t_refs BEFORE INSERT OR UPDATE ON oncall_shifts FOR EACH ROW EXECUTE FUNCTION provider_refs_guard();
CREATE TRIGGER t_refs BEFORE INSERT OR UPDATE ON operator_availability FOR EACH ROW EXECUTE FUNCTION provider_refs_guard();
CREATE TRIGGER t_refs BEFORE INSERT OR UPDATE ON support_requests FOR EACH ROW EXECUTE FUNCTION provider_refs_guard();
CREATE TRIGGER t_refs BEFORE INSERT OR UPDATE ON listing_push FOR EACH ROW EXECUTE FUNCTION provider_refs_guard();

-- ---------------------------------------------------------------------------------------------------
-- Row-level security and grants

ALTER TABLE needs_a_look_items ENABLE ROW LEVEL SECURITY;
CREATE POLICY provider_isolation ON needs_a_look_items FOR ALL TO ever_ops_app
  USING (provider_id = ANY (app_provider_ids())) WITH CHECK (provider_id = ANY (app_provider_ids()));
ALTER TABLE oncall_shifts ENABLE ROW LEVEL SECURITY;
CREATE POLICY provider_isolation ON oncall_shifts FOR ALL TO ever_ops_app
  USING (provider_id = ANY (app_provider_ids())) WITH CHECK (provider_id = ANY (app_provider_ids()));
ALTER TABLE report_schedules ENABLE ROW LEVEL SECURITY;
CREATE POLICY provider_isolation ON report_schedules FOR ALL TO ever_ops_app
  USING (provider_id = ANY (app_provider_ids())) WITH CHECK (provider_id = ANY (app_provider_ids()));
ALTER TABLE engagement_notes ENABLE ROW LEVEL SECURITY;
CREATE POLICY provider_isolation ON engagement_notes FOR ALL TO ever_ops_app   -- never shown to customers
  USING (provider_id = ANY (app_provider_ids())) WITH CHECK (provider_id = ANY (app_provider_ids()));
ALTER TABLE operator_availability ENABLE ROW LEVEL SECURITY;
CREATE POLICY provider_isolation ON operator_availability FOR ALL TO ever_ops_app
  USING (provider_id = ANY (app_provider_ids())) WITH CHECK (provider_id = ANY (app_provider_ids()));
ALTER TABLE support_requests ENABLE ROW LEVEL SECURITY;
CREATE POLICY shared_isolation ON support_requests FOR ALL TO ever_ops_app
  USING (org_id = ANY (app_org_ids()) OR provider_id = ANY (app_provider_ids()))
  WITH CHECK (org_id = ANY (app_org_ids()) OR provider_id = ANY (app_provider_ids()));
ALTER TABLE exports ENABLE ROW LEVEL SECURITY;
CREATE POLICY customer_isolation ON exports FOR ALL TO ever_ops_app
  USING (org_id = ANY (app_org_ids())) WITH CHECK (org_id = ANY (app_org_ids()));
ALTER TABLE webhook_endpoints ENABLE ROW LEVEL SECURITY;
CREATE POLICY shared_isolation ON webhook_endpoints FOR ALL TO ever_ops_app   -- a customer's or a provider's endpoint
  USING (org_id = ANY (app_org_ids()) OR provider_id = ANY (app_provider_ids()))
  WITH CHECK (org_id = ANY (app_org_ids()) OR provider_id = ANY (app_provider_ids()));
ALTER TABLE instance_instructions ENABLE ROW LEVEL SECURITY;
CREATE POLICY shared_isolation ON instance_instructions FOR ALL TO ever_ops_app   -- the customer writes, the operator reviews
  USING (org_id = ANY (app_org_ids()) OR provider_id = ANY (app_provider_ids()))
  WITH CHECK (org_id = ANY (app_org_ids()) OR provider_id = ANY (app_provider_ids()));
ALTER TABLE listing_push ENABLE ROW LEVEL SECURITY;
CREATE POLICY provider_isolation ON listing_push FOR ALL TO ever_ops_app
  USING (provider_id = ANY (app_provider_ids())) WITH CHECK (provider_id = ANY (app_provider_ids()));
ALTER TABLE provider_integrations ENABLE ROW LEVEL SECURITY;
CREATE POLICY provider_isolation ON provider_integrations FOR ALL TO ever_ops_app
  USING (provider_id = ANY (app_provider_ids())) WITH CHECK (provider_id = ANY (app_provider_ids()));

GRANT SELECT, INSERT, UPDATE ON needs_a_look_items, oncall_shifts, report_schedules, engagement_notes,
  operator_availability, support_requests, exports, webhook_endpoints, instance_instructions, listing_push,
  provider_integrations TO ever_ops_app;
GRANT SELECT ON tiers TO ever_ops_app;
-- no app grant: notification_prefs, notifications, analytics_events, webhook_deliveries, provider_applications, slas,
-- moderation_rules, flags, platform_settings, pending_actions (system pool: worker, staff routes, user-filtered reads)
