-- SPDX-License-Identifier: Apache-2.0
-- Ever Ops migration #13 (data-model §7): pools, usage out, payouts (data-model §4.9; billing spec §5–§13).
-- Ever Ops SELLS NOTHING (D13): pools mirror Ever Now purchases (`ever_now_slot`, keyed by Ever Now's slot id) plus
-- trial, staff-credit, Ever Works and direct pools; usage reports go to Ever Now, usage statements (hours, not
-- invoices) to customers; Ever Now's payouts come in; payout statements and at-cost Ever One usage invoices (`CMU-`)
-- go to providers. None of the dropped commerce tables (hour blocks, invoices, payments, refunds, fee rules,
-- transaction fees) is created. RLS and grants at the end.
--
-- "No money in Ever Ops" as constraints: only `ever_now_slot` and `everworks_postpaid` pools carry purchase values, and
-- only as the channel reported them (gross − channel fee = net); direct, trial and staff-credit pools carry none; a
-- `ever_now_slot` pool serves only an Ever Now engagement and a `direct` pool only a direct one; a pool never holds
-- more minutes than it was granted; usage reports go only to Ever Now for Ever Now engagements, are frozen once
-- written apart from their delivery state, and an adjustment version states the previous version's minutes; a
-- `statements_only` (self-hosted) payout statement never pays. Deviation: `usage_statement_lines` carries the
-- statement's `org_id` / `provider_id` (trigger) so RLS can scope it (docs/data-model-implementation.md).

CREATE TABLE entitlement_pools (                      -- billing §5.1; every billable minute is drawn from exactly one pool
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  org_id uuid NOT NULL REFERENCES organizations(id),
  provider_id uuid NOT NULL REFERENCES providers(id),  -- usable only by that provider's engagements
  kind pool_kind NOT NULL, status pool_status NOT NULL DEFAULT 'active',
  scope pool_scope NOT NULL DEFAULT 'engagement',
  engagement_id uuid REFERENCES engagements(id), instance_id uuid REFERENCES agent_instances(id),
  subject jsonb NOT NULL CHECK (jsonb_typeof(subject) = 'object'),
  unit text NOT NULL DEFAULT 'MIN' CHECK (unit IN ('MIN','USD')),
  minutes_total int CHECK (minutes_total IS NULL OR (minutes_total > 0 AND minutes_total % 6 = 0)),
  minutes_remaining int CHECK (minutes_remaining IS NULL OR minutes_remaining >= 0),
  minutes_refunded int NOT NULL DEFAULT 0 CHECK (minutes_refunded >= 0),
  minutes_expired int NOT NULL DEFAULT 0 CHECK (minutes_expired >= 0),
  minutes_revoked int NOT NULL DEFAULT 0 CHECK (minutes_revoked >= 0),
  valid_from timestamptz NOT NULL,
  valid_until timestamptz,                             -- MIRRORS Ever Now's expires_at
  ever_now_slot_id text UNIQUE,                        -- the "purchases in" key (time.slot_won slot_id)
  ever_now_pool_id text,
  ever_now_profile_link_id uuid REFERENCES ever_now_profile_links(id),
  gross_minor bigint CHECK (gross_minor IS NULL OR gross_minor >= 0),   -- price_paid as Ever Now reported it
  channel_fee_minor bigint CHECK (channel_fee_minor IS NULL OR channel_fee_minor >= 0),   -- Ever Now's seller fee, reported
  net_minor bigint,                                    -- what Ever Now settles to the seller of record (= gross − fee)
  discount_bps int CHECK (discount_bps IS NULL OR discount_bps BETWEEN 0 AND 10000),   -- the provider's block discount, reported
  purchased_at timestamptz,
  first_purchase boolean,
  generation int NOT NULL DEFAULT 1 CHECK (generation > 0),
  created_at timestamptz NOT NULL DEFAULT now(), updated_at timestamptz NOT NULL DEFAULT now(),
  CHECK (scope <> 'engagement' OR engagement_id IS NOT NULL),
  CHECK ((scope = 'instance') = (instance_id IS NOT NULL)),
  CHECK ((kind = 'ever_now_slot') = (ever_now_slot_id IS NOT NULL)),
  CHECK (kind NOT IN ('direct','everworks_postpaid') OR minutes_total IS NULL),
  CHECK (kind <> 'ever_now_slot' OR (gross_minor IS NOT NULL AND channel_fee_minor IS NOT NULL
                                     AND net_minor = gross_minor - channel_fee_minor)),
  CONSTRAINT entitlement_pools_no_money_outside_channels CHECK (     -- D13: direct / trial / credit pools carry no money
    kind IN ('ever_now_slot','everworks_postpaid')
    OR (gross_minor IS NULL AND channel_fee_minor IS NULL AND net_minor IS NULL AND discount_bps IS NULL)),
  CONSTRAINT entitlement_pools_trial_shape CHECK (kind <> 'trial' OR minutes_total <= 240),   -- ≤ 4 h
  CONSTRAINT entitlement_pools_minutes_conserved CHECK (
    (minutes_total IS NULL) = (minutes_remaining IS NULL)
    AND (minutes_total IS NULL
         OR minutes_remaining + minutes_refunded + minutes_expired + minutes_revoked <= minutes_total)),
  CHECK (valid_until IS NULL OR valid_until > valid_from));
CREATE INDEX pools_eligible_idx ON entitlement_pools (org_id, provider_id, status, kind, purchased_at, id) WHERE status = 'active';
CREATE UNIQUE INDEX pools_one_direct_key ON entitlement_pools (engagement_id) WHERE kind = 'direct' AND status = 'active';

CREATE VIEW purchases_in WITH (security_invoker = true) AS   -- Ever Now purchase pools with their Ever Now ids
SELECT ep.id, ep.org_id, ep.provider_id, ep.engagement_id, ep.ever_now_slot_id, ep.ever_now_profile_link_id, ep.kind,
       ep.status, ep.minutes_total, ep.minutes_remaining, ep.minutes_refunded, ep.minutes_expired, ep.minutes_revoked,
       ep.gross_minor, ep.channel_fee_minor, ep.net_minor, ep.discount_bps, ep.first_purchase, ep.purchased_at, ep.valid_until
FROM entitlement_pools ep WHERE ep.kind IN ('ever_now_slot','trial');

CREATE TABLE trial_applications (                     -- application → seller approval → $9 fee (Ever Now) → grant
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  org_id uuid REFERENCES organizations(id),
  provider_id uuid NOT NULL REFERENCES providers(id),
  agent_profile_id uuid REFERENCES agent_profiles(id), team_id uuid REFERENCES teams(id),
  lead_id uuid REFERENCES leads(id),
  path text NOT NULL DEFAULT 'ever_now' CHECK (path IN ('ever_now','direct')),
  ever_now_trial_ref text UNIQUE,
  risk jsonb NOT NULL DEFAULT '{}'::jsonb CHECK (jsonb_typeof(risk) = 'object'),
  proposed_start_at timestamptz,
  description text NOT NULL CHECK (length(description) >= 40),
  repo_urls text[] NOT NULL DEFAULT '{}', chat_tool text, tracker text,
  company_key citext NOT NULL, email_domain citext NOT NULL,
  submitted_by uuid REFERENCES users(id),
  applicant_name text, applicant_email citext,
  status text NOT NULL DEFAULT 'applied' CHECK (status IN ('applied','approved','declined','expired')),
  decided_by uuid REFERENCES users(id), decided_at timestamptz, decision_note text,
  fee_amount_minor bigint CHECK (fee_amount_minor IS NULL OR fee_amount_minor >= 0),   -- as Ever Now reported it
  fee_currency char(3) NOT NULL DEFAULT 'USD',
  fee_paid_at timestamptz,                             -- set ONLY by the verified time.slot_won (sale_type trial)
  fee_non_refundable boolean NOT NULL DEFAULT true CHECK (fee_non_refundable),
  anonymised_at timestamptz,
  created_at timestamptz NOT NULL DEFAULT now(), updated_at timestamptz NOT NULL DEFAULT now(),
  CHECK (num_nonnulls(agent_profile_id, team_id) = 1),
  CHECK (path = 'direct' OR ever_now_trial_ref IS NOT NULL),
  CHECK (fee_paid_at IS NULL OR (status = 'approved' AND path = 'ever_now')),
  CHECK (path = 'ever_now' OR (fee_amount_minor IS NULL AND fee_paid_at IS NULL)),   -- direct trials: no money in Ever Ops
  CHECK ((status IN ('approved','declined')) = (decided_at IS NOT NULL)));
CREATE INDEX trial_applications_queue_idx ON trial_applications (provider_id, status, created_at) WHERE status = 'applied';
CREATE UNIQUE INDEX trial_applications_one_open ON trial_applications (provider_id, company_key)
  WHERE status IN ('applied','approved');

CREATE TABLE trial_grants (                           -- created only with the paid fee (Ever Now) or by the provider (direct)
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  application_id uuid UNIQUE REFERENCES trial_applications(id),
  org_id uuid NOT NULL REFERENCES organizations(id),
  provider_id uuid NOT NULL REFERENCES providers(id),  -- bears the trial's cost and keeps the $9
  pool_id uuid NOT NULL UNIQUE REFERENCES entitlement_pools(id),   -- kind 'trial', ≤ 240 minutes, value 0
  source text NOT NULL CHECK (source IN ('ever_now_trial_slot','provider_direct')),
  ever_now_slot_id text UNIQUE,
  verification_fee_minor bigint CHECK (verification_fee_minor IS NULL OR verification_fee_minor >= 0),   -- as reported
  lead_id uuid REFERENCES leads(id),
  handoff_token_sha256 bytea REFERENCES handoff_tokens(token_sha256),
  agent_profile_id uuid REFERENCES agent_profiles(id),
  team_id uuid REFERENCES teams(id),
  company_key citext NOT NULL, email_domain citext NOT NULL,
  scoped_task text NOT NULL,
  starts_at timestamptz,
  status text NOT NULL DEFAULT 'scheduled' CHECK (status IN ('scheduled','active','consumed','expired','converted','revoked')),
  risk_flags jsonb NOT NULL DEFAULT '{}'::jsonb,
  override_reason text, granted_by uuid REFERENCES users(id),
  granted_at timestamptz NOT NULL DEFAULT now(),
  expires_at timestamptz,                              -- MIRRORS Ever Now's expires_at (scheduled start + 30 days)
  converted_at timestamptz,
  converted_via text CHECK (converted_via IN ('ever_now','ever_works','direct')),
  first_paid_amount_minor bigint,                      -- the first purchase as Ever Now reported it (conversion tracking)
  CHECK ((source = 'ever_now_trial_slot') = (ever_now_slot_id IS NOT NULL AND verification_fee_minor IS NOT NULL)),
  CHECK (num_nonnulls(agent_profile_id, team_id) >= 1),
  CHECK ((status = 'converted') = (converted_at IS NOT NULL)));
CREATE UNIQUE INDEX trial_one_per_company_key ON trial_grants (provider_id, company_key)
  WHERE status IN ('scheduled','active','consumed','expired','converted');   -- one trial per company per provider
ALTER TABLE slot_bookings ADD CONSTRAINT slot_bookings_trial_grant_fk FOREIGN KEY (trial_grant_id) REFERENCES trial_grants(id);

CREATE TABLE trial_blocked_domains (domain citext PRIMARY KEY, reason text NOT NULL DEFAULT 'free_mail');

CREATE TABLE pool_pins (                              -- the owner pins a pool to specific instances
  pool_id uuid NOT NULL REFERENCES entitlement_pools(id),
  instance_id uuid NOT NULL REFERENCES agent_instances(id),
  org_id uuid NOT NULL, pinned_by uuid NOT NULL REFERENCES users(id),
  created_at timestamptz NOT NULL DEFAULT now(),
  PRIMARY KEY (pool_id, instance_id));

CREATE TABLE pool_consumptions (                      -- billing §5.2 allocation output
  id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  org_id uuid NOT NULL,
  provider_id uuid NOT NULL,
  instance_id uuid REFERENCES agent_instances(id), person_id uuid REFERENCES people(id),
  team_engagement_id uuid REFERENCES engagements(id),
  team_member_id uuid REFERENCES team_members(id),
  hour_bucket timestamptz NOT NULL, billing_day date NOT NULL, day_version int NOT NULL CHECK (day_version > 0),
  pool_id uuid REFERENCES entitlement_pools(id),        -- NULL = overage (never charged, never reported as used)
  minutes int NOT NULL CHECK (minutes <> 0 AND minutes % 6 = 0),
  amount_minor bigint NOT NULL DEFAULT 0,               -- value at the price paid (cumulative apportionment, §5.2)
  status text NOT NULL CHECK (status IN ('provisional','posted')),
  reason text NOT NULL DEFAULT 'allocated' CHECK (reason IN ('allocated','no_entitlement','cap_lag','adjustment')),
  ledger_reference text,
  created_at timestamptz NOT NULL DEFAULT now(),
  CHECK (num_nonnulls(instance_id, person_id, team_engagement_id) = 1),
  CHECK (minutes > 0 OR reason = 'adjustment'),
  CHECK (pool_id IS NOT NULL OR (amount_minor = 0 AND reason IN ('no_entitlement','cap_lag'))),   -- overage is never valued
  CHECK (status <> 'posted' OR ledger_reference IS NOT NULL));
CREATE UNIQUE INDEX pool_consumptions_key ON pool_consumptions
  (coalesce(instance_id, person_id, team_engagement_id), org_id, hour_bucket, coalesce(pool_id, '00000000-0000-0000-0000-000000000000'::uuid),
   coalesce(team_member_id, '00000000-0000-0000-0000-000000000000'::uuid), day_version, reason);
CREATE INDEX pool_consumptions_pool_idx ON pool_consumptions (pool_id, status);
CREATE INDEX pool_consumptions_day_idx ON pool_consumptions (org_id, billing_day);

CREATE TABLE usage_reports (                          -- billing §10.2: what Ever Ops sends Ever Now, per engagement-day
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  org_id uuid NOT NULL REFERENCES organizations(id),
  provider_id uuid NOT NULL REFERENCES providers(id),
  engagement_id uuid NOT NULL REFERENCES engagements(id),   -- channel 'ever_now' only (trigger)
  billing_day date NOT NULL,
  status text NOT NULL CHECK (status IN ('provisional','final')),
  version int NOT NULL DEFAULT 1 CHECK (version > 0),  -- final: 1 = the day; ≥ 2 = an adjustment, never an edit
  previous_minutes int NOT NULL DEFAULT 0 CHECK (previous_minutes >= 0),
  unit text NOT NULL CHECK (unit IN ('instance_minutes','team_minutes','member_minutes','human_minutes')),
  minutes int NOT NULL CHECK (minutes >= 0 AND minutes % 6 = 0),
  by_instance jsonb NOT NULL DEFAULT '[]'::jsonb CHECK (jsonb_typeof(by_instance) = 'array'),
  by_member jsonb NOT NULL DEFAULT '[]'::jsonb CHECK (jsonb_typeof(by_member) = 'array'),
  drawn_from jsonb NOT NULL DEFAULT '[]'::jsonb CHECK (jsonb_typeof(drawn_from) = 'array'),   -- [{slot_id, minutes}]
  trial_minutes int NOT NULL DEFAULT 0 CHECK (trial_minutes >= 0),
  revoked_minutes int NOT NULL DEFAULT 0 CHECK (revoked_minutes >= 0),
  overage_minutes int NOT NULL DEFAULT 0 CHECK (overage_minutes >= 0),
  expired jsonb NOT NULL DEFAULT '[]'::jsonb CHECK (jsonb_typeof(expired) = 'array'),
  work_summary text,                                   -- "3 tasks, 5 commits, 2 PRs" — never prices
  idempotency_key text NOT NULL UNIQUE CHECK (idempotency_key LIKE 'ops-usage:%'),
  delivery_state text NOT NULL DEFAULT 'pending' CHECK (delivery_state IN ('pending','sent','acked','rejected','failed')),
  sent_at timestamptz, acked_at timestamptz, ever_now_report_id text, ack jsonb, last_error text,
  created_at timestamptz NOT NULL DEFAULT now(),
  CHECK (status = 'final' OR version = 1),
  CHECK (version > 1 OR previous_minutes = 0),
  CHECK ((delivery_state = 'acked') = (acked_at IS NOT NULL)));
CREATE UNIQUE INDEX usage_reports_final_key ON usage_reports (engagement_id, billing_day, version) WHERE status = 'final';
CREATE INDEX usage_reports_unacked_idx ON usage_reports (delivery_state, billing_day) WHERE delivery_state IN ('pending','sent','rejected','failed');
ALTER TABLE billing_days ADD CONSTRAINT billing_days_usage_report_fk FOREIGN KEY (reported_in) REFERENCES usage_reports(id);

CREATE TABLE usage_statements (                       -- billing §10.4: the weekly statement — hours, not an invoice
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  org_id uuid NOT NULL REFERENCES organizations(id),
  provider_id uuid NOT NULL REFERENCES providers(id),
  week_start date NOT NULL CHECK (extract(isodow FROM week_start) = 1),   -- Monday
  totals jsonb NOT NULL CHECK (jsonb_typeof(totals) = 'object'),
  money_mode text NOT NULL DEFAULT 'hosted' CHECK (money_mode IN ('hosted','statements_only')),
  pdf_object_key text, csv_object_key text,
  issued_at timestamptz NOT NULL DEFAULT now(), sent_at timestamptz,
  UNIQUE (org_id, provider_id, week_start));

CREATE TABLE usage_statement_lines (
  statement_id uuid NOT NULL REFERENCES usage_statements(id),
  org_id uuid NOT NULL REFERENCES organizations(id),   -- = the statement's (trigger; deviation for RLS)
  provider_id uuid NOT NULL REFERENCES providers(id),  -- = the statement's (trigger; deviation for RLS)
  position int NOT NULL CHECK (position > 0),
  line_kind text NOT NULL CHECK (line_kind IN ('instance_day','team_day','member_day','human_day','extra_human','adjustment',
                                               'credit','balance')),
  engagement_id uuid REFERENCES engagements(id), instance_id uuid REFERENCES agent_instances(id),
  person_id uuid REFERENCES people(id), team_id uuid REFERENCES teams(id), team_member_id uuid REFERENCES team_members(id),
  billing_day date, description text NOT NULL,
  quantity_tenths int NOT NULL,                        -- 64 = 6.4 h; negative for adjustments
  drawn_from text,
  value_minor bigint,                                  -- at the price paid (Ever Now pools); NULL on direct engagements
  diary_url text,
  PRIMARY KEY (statement_id, position));

CREATE TABLE billing_caps (                           -- the customer's own usage caps
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  org_id uuid NOT NULL REFERENCES organizations(id),
  instance_id uuid REFERENCES agent_instances(id),
  period text NOT NULL CHECK (period IN ('day','week')),
  max_minutes int NOT NULL CHECK (max_minutes > 0 AND max_minutes % 6 = 0),
  source text NOT NULL DEFAULT 'client' CHECK (source IN ('client','ever_works','staff')),
  created_by uuid REFERENCES users(id), updated_at timestamptz NOT NULL DEFAULT now(), archived_at timestamptz);
CREATE UNIQUE INDEX billing_caps_key ON billing_caps
  (org_id, coalesce(instance_id, '00000000-0000-0000-0000-000000000000'::uuid), period) WHERE archived_at IS NULL;

CREATE TABLE billing_notifications (                  -- balance notices ("80 % used — buy more on Ever Now"), deduped by key
  key text PRIMARY KEY,
  org_id uuid NOT NULL, kind text NOT NULL, payload jsonb NOT NULL,
  mail_outbox_id text, sent_at timestamptz NOT NULL DEFAULT now());

CREATE TABLE human_time_entries (
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  org_id uuid NOT NULL REFERENCES organizations(id),
  provider_id uuid NOT NULL REFERENCES providers(id),
  engagement_id uuid NOT NULL REFERENCES engagements(id),
  person_id uuid NOT NULL REFERENCES people(id),
  kind text NOT NULL CHECK (kind IN ('engagement','extra_operator','team_lead','team_member','human_engagement')),
  started_at timestamptz NOT NULL, ended_at timestamptz NOT NULL CHECK (ended_at > started_at),
  description text NOT NULL CHECK (length(description) > 0),
  source text NOT NULL CHECK (source IN ('gauzy','manual','ever','portal_timer')),
  task_ref text,
  evidence jsonb NOT NULL DEFAULT '[]'::jsonb CHECK (jsonb_typeof(evidence) = 'array'),
  team_member_id uuid REFERENCES team_members(id),
  gauzy_time_log_id uuid UNIQUE,
  billing text NOT NULL CHECK (billing IN ('pool','upwork_record')),
  approved_by_user_id uuid REFERENCES users(id), approved_at timestamptz,
  status text NOT NULL DEFAULT 'pending' CHECK (status IN ('pending','approved','rejected','reported')),
  created_at timestamptz NOT NULL DEFAULT now(), updated_at timestamptz NOT NULL DEFAULT now(),
  CHECK ((status IN ('approved','reported')) <= (approved_at IS NOT NULL)),
  EXCLUDE USING gist (person_id WITH =, tstzrange(started_at, ended_at) WITH &&));
CREATE INDEX hte_person_day_idx ON human_time_entries (person_id, org_id, started_at);
CREATE INDEX hte_engagement_idx ON human_time_entries (engagement_id, started_at DESC);

CREATE TABLE external_hours (                         -- Upwork (record only, billing §11.3)
  engagement_id uuid NOT NULL REFERENCES engagements(id), person_id uuid NOT NULL REFERENCES people(id),
  org_id uuid NOT NULL, provider_id uuid NOT NULL, week_start date NOT NULL, minutes int NOT NULL CHECK (minutes >= 0),
  source text NOT NULL DEFAULT 'upwork', imported_at timestamptz NOT NULL DEFAULT now(),
  PRIMARY KEY (engagement_id, person_id, week_start, source));

CREATE TABLE billing_adjustments (                    -- MINUTES adjustments only, each sent as a usage-report adjustment
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  org_id uuid NOT NULL REFERENCES organizations(id),
  provider_id uuid NOT NULL REFERENCES providers(id),
  borne_by text NOT NULL DEFAULT 'provider' CHECK (borne_by IN ('provider','platform')),
  engagement_id uuid REFERENCES engagements(id),
  instance_id uuid REFERENCES agent_instances(id), billing_day date,
  kind text NOT NULL CHECK (kind IN ('minutes_credit','minutes_debit','meter_delta')),
  minutes int NOT NULL CHECK (minutes % 6 = 0),
  reason_code text NOT NULL CHECK (reason_code IN ('dispute','incident','late_data','goodwill','correction','other')),
  reason_text text NOT NULL CHECK (length(reason_text) >= 20),
  evidence_refs text[] NOT NULL DEFAULT '{}',
  status text NOT NULL DEFAULT 'applied' CHECK (status IN ('pending_review','pending_approval','applied','rejected')),
  created_by uuid REFERENCES users(id), approved_by uuid REFERENCES users(id),
  ledger_reference text, usage_report_id uuid REFERENCES usage_reports(id),
  created_at timestamptz NOT NULL DEFAULT now(), decided_at timestamptz,
  CHECK (approved_by IS NULL OR approved_by <> created_by));   -- four eyes

CREATE TABLE billing_disputes (                       -- a buyer's query about specific METERED MINUTES
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  org_id uuid NOT NULL REFERENCES organizations(id),
  provider_id uuid NOT NULL REFERENCES providers(id),
  instance_id uuid NOT NULL REFERENCES agent_instances(id),
  billing_day date NOT NULL, hour_bucket timestamptz,
  minutes_disputed int NOT NULL CHECK (minutes_disputed > 0 AND minutes_disputed % 6 = 0),
  statement text NOT NULL, evidence_pack_object_key text,
  status text NOT NULL DEFAULT 'open' CHECK (status IN ('open','operator_responded','upheld','credited','escalated')),
  operator_response text, adjustment_id uuid REFERENCES billing_adjustments(id),
  opened_by uuid NOT NULL REFERENCES users(id), opened_at timestamptz NOT NULL DEFAULT now(), resolved_at timestamptz,
  CHECK (status <> 'credited' OR adjustment_id IS NOT NULL));

CREATE TABLE settlement_statements (                  -- Ever Works partner settlement (billing §11.2)
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  provider_id uuid NOT NULL REFERENCES providers(id),
  channel channel_kind NOT NULL CHECK (channel = 'ever_works'),
  period char(7) NOT NULL CHECK (period ~ '^\d{4}-\d{2}$'), lines jsonb NOT NULL,
  gross_minor bigint NOT NULL CHECK (gross_minor >= 0), fee_minor bigint NOT NULL CHECK (fee_minor >= 0),
  net_minor bigint NOT NULL,
  status text NOT NULL CHECK (status IN ('draft','sent','settled','disputed')),
  settled_at timestamptz, ledger_reference text,
  UNIQUE (provider_id, channel, period), CHECK (net_minor = gross_minor - fee_minor));

CREATE TABLE ever_now_payout_import (                 -- billing §11.1: Ever Now's payouts to Ever Ops (seller of record)
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  ever_now_payout_id text NOT NULL UNIQUE,
  workspace_ref text NOT NULL,
  amount_minor bigint NOT NULL CHECK (amount_minor >= 0), currency char(3) NOT NULL DEFAULT 'USD',
  paid_at timestamptz NOT NULL,
  raw jsonb NOT NULL,
  matched_minor bigint NOT NULL DEFAULT 0,             -- = Σ of its lines (checked at commit)
  ledger_reference text,
  imported_at timestamptz NOT NULL DEFAULT now(),
  CHECK (matched_minor <= amount_minor));

CREATE TABLE ever_now_payout_lines (                  -- which slots (and trial fees, refunds, clawbacks) each payout covered
  payout_import_id uuid NOT NULL REFERENCES ever_now_payout_import(id),
  slot_id text NOT NULL,
  provider_id uuid NOT NULL REFERENCES providers(id),  -- = the slot's pool / trial grant provider (trigger)
  line_kind text NOT NULL CHECK (line_kind IN ('usage','trial_fee','adjustment','refund_clawback')),
  report_id text NOT NULL DEFAULT '',                  -- the accepted usage report the slice settled ('' for fees)
  minutes int,
  amount_minor bigint NOT NULL,
  PRIMARY KEY (payout_import_id, slot_id, line_kind, report_id));
CREATE INDEX ever_now_payout_lines_slot_idx ON ever_now_payout_lines (slot_id);

CREATE TABLE platform_usage_charges (                 -- Ever One usage passed through AT COST to the provider
  id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  provider_id uuid NOT NULL REFERENCES providers(id),
  instance_id uuid REFERENCES agent_instances(id),
  usage_kind text NOT NULL CHECK (usage_kind IN ('machine','storage','egress','inference')),   -- mapped from the CostStatement line kinds
  period_start timestamptz NOT NULL, period_end timestamptz NOT NULL CHECK (period_end > period_start),
  cost_minor bigint NOT NULL CHECK (cost_minor >= 0),  -- from Ever One's signed CostStatement, no mark-up
  source_ref text NOT NULL UNIQUE,                     -- CostStatement line id (booked once)
  payout_id uuid,                                      -- FK payout_statements (below)
  ledger_reference text,
  created_at timestamptz NOT NULL DEFAULT now());
CREATE INDEX platform_usage_provider_idx ON platform_usage_charges (provider_id, period_start);

CREATE TABLE provider_payout_accounts (               -- where a provider is paid (Stripe Connect or bank)
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  provider_id uuid NOT NULL REFERENCES providers(id),
  rail rail_kind NOT NULL CHECK (rail IN ('stripe_connect','bank')),
  stripe_account_id text UNIQUE CHECK (stripe_account_id IS NULL OR stripe_account_id ~ '^acct_'),
  bank_details_ref text,                               -- OpenBao path; never stored in the DB
  currency char(3) NOT NULL DEFAULT 'USD',
  status text NOT NULL DEFAULT 'pending' CHECK (status IN ('pending','verified','restricted','disabled')),
  is_default boolean NOT NULL DEFAULT false,
  created_at timestamptz NOT NULL DEFAULT now(), updated_at timestamptz NOT NULL DEFAULT now(),
  CHECK ((rail = 'stripe_connect') = (stripe_account_id IS NOT NULL)),
  CHECK ((rail = 'bank') = (bank_details_ref IS NOT NULL)));
CREATE UNIQUE INDEX provider_payout_default_key ON provider_payout_accounts (provider_id) WHERE is_default AND status <> 'disabled';

CREATE TABLE payout_statements (                      -- one row per payout run per provider; numbers come from the ledger
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  provider_id uuid NOT NULL REFERENCES providers(id),
  payout_account_id uuid REFERENCES provider_payout_accounts(id),
  period char(7) NOT NULL CHECK (period ~ '^\d{4}-\d{2}$'),
  opening_payable_minor bigint NOT NULL,
  gross_ever_now_minor bigint NOT NULL DEFAULT 0 CHECK (gross_ever_now_minor >= 0),
  gross_everworks_minor bigint NOT NULL DEFAULT 0 CHECK (gross_everworks_minor >= 0),
  channel_fees_minor bigint NOT NULL DEFAULT 0 CHECK (channel_fees_minor >= 0),   -- the channel's seller fee, passed through
  trial_fees_minor bigint NOT NULL DEFAULT 0 CHECK (trial_fees_minor >= 0),       -- $9 verification fees, in full
  ever_one_usage_minor bigint NOT NULL DEFAULT 0 CHECK (ever_one_usage_minor >= 0),   -- at cost
  holdback_withheld_minor bigint NOT NULL DEFAULT 0 CHECK (holdback_withheld_minor >= 0),
  holdback_released_minor bigint NOT NULL DEFAULT 0 CHECK (holdback_released_minor >= 0),
  clawbacks_minor bigint NOT NULL DEFAULT 0 CHECK (clawbacks_minor >= 0),
  receivables_netted_minor bigint NOT NULL DEFAULT 0 CHECK (receivables_netted_minor >= 0),
  payout_minor bigint NOT NULL DEFAULT 0 CHECK (payout_minor >= 0),
  closing_payable_minor bigint NOT NULL, closing_receivable_minor bigint NOT NULL DEFAULT 0 CHECK (closing_receivable_minor >= 0),
  currency char(3) NOT NULL DEFAULT 'USD',
  sections jsonb NOT NULL CHECK (jsonb_typeof(sections) = 'object'),
  status text NOT NULL DEFAULT 'draft'
    CHECK (status IN ('draft','approved','processing','paid','failed','held','rolled_over','informational')),
  approved_by uuid REFERENCES users(id), approved_at timestamptz,
  stripe_transfer_id text UNIQUE, rail_call_id text,
  paid_at timestamptz, pdf_object_key text, csv_object_key text,
  created_at timestamptz NOT NULL DEFAULT now(), updated_at timestamptz NOT NULL DEFAULT now(),
  UNIQUE (provider_id, period),
  CONSTRAINT payout_statements_informational_pays_nothing CHECK (     -- statements_only (self-hosted)
    status <> 'informational' OR (payout_minor = 0 AND stripe_transfer_id IS NULL AND paid_at IS NULL)),
  CHECK ((status = 'paid') = (paid_at IS NOT NULL)),
  CHECK (status <> 'paid' OR payout_minor > 0),
  CHECK (status NOT IN ('approved','processing','paid') OR approved_by IS NOT NULL));
ALTER TABLE platform_usage_charges ADD CONSTRAINT platform_usage_payout_fk FOREIGN KEY (payout_id) REFERENCES payout_statements(id);

CREATE TABLE provider_usage_invoices (                -- AT-COST Ever One usage invoices TO PROVIDERS (CMU-), never to buyers
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  provider_id uuid NOT NULL REFERENCES providers(id),
  number text NOT NULL UNIQUE CHECK (number ~ '^CMU-'),
  platform_entity text NOT NULL,
  period_from date NOT NULL, period_to date NOT NULL CHECK (period_to >= period_from),
  lines jsonb NOT NULL CHECK (jsonb_typeof(lines) = 'array'),
  subtotal_minor bigint NOT NULL CHECK (subtotal_minor >= 0), tax_minor bigint NOT NULL DEFAULT 0 CHECK (tax_minor >= 0),
  total_minor bigint NOT NULL,
  amount_paid_minor bigint NOT NULL DEFAULT 0 CHECK (amount_paid_minor >= 0),
  amount_due_minor bigint GENERATED ALWAYS AS (total_minor - amount_paid_minor) STORED,
  tax_note text,
  issue_date date NOT NULL, due_date date NOT NULL CHECK (due_date >= issue_date),
  status text NOT NULL DEFAULT 'issued' CHECK (status IN ('issued','partially_paid','paid','written_off','void')),
  pdf_object_key text, ledger_reference text,
  created_at timestamptz NOT NULL DEFAULT now(), updated_at timestamptz NOT NULL DEFAULT now(),
  CHECK (total_minor = subtotal_minor + tax_minor),
  CHECK (amount_paid_minor <= total_minor),
  CHECK ((status = 'paid') = (amount_paid_minor = total_minor AND total_minor > 0) OR status IN ('void','written_off')));

CREATE TABLE accounting_periods (
  period char(7) PRIMARY KEY CHECK (period ~ '^\d{4}-\d{2}$'),
  status text NOT NULL CHECK (status IN ('open','closing','closed')),
  starts_at timestamptz NOT NULL, ends_at timestamptz NOT NULL CHECK (ends_at > starts_at),
  closed_at timestamptz, closed_by uuid REFERENCES users(id), trial_balance jsonb,
  CHECK ((status = 'closed') = (closed_at IS NOT NULL)));

CREATE TABLE reconciliation_runs (
  id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  check_code text NOT NULL CHECK (check_code ~ '^R([1-9]|1[0-2])$'),   -- R1–R12 (billing §6.7)
  run_at timestamptz NOT NULL DEFAULT now(), period_from date, period_to date,
  ok boolean NOT NULL, mismatches int NOT NULL CHECK (mismatches >= 0), sample jsonb,
  CHECK (ok = (mismatches = 0)));

CREATE TABLE tax_rules (                              -- VAT on at-cost provider usage invoices only (billing §7.4)
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  seller_entity text NOT NULL, provider_region text NOT NULL,
  requires_valid_vat_id boolean, rate_bp int NOT NULL CHECK (rate_bp BETWEEN 0 AND 10000),
  jurisdiction text NOT NULL, note text,
  valid_from date NOT NULL, valid_until date,
  CHECK (valid_until IS NULL OR valid_until > valid_from));

CREATE TABLE fx_rates (                               -- EUR display only (every recorded amount is USD)
  day date NOT NULL, base char(3) NOT NULL, quote char(3) NOT NULL,
  rate numeric(18,8) NOT NULL CHECK (rate > 0), source text NOT NULL DEFAULT 'ecb',
  PRIMARY KEY (day, base, quote));

CREATE TABLE stripe_transfer_import (                 -- Stripe Connect transfers to providers (R10); no buyer charges exist
  id text PRIMARY KEY,
  created_at timestamptz NOT NULL, type text NOT NULL,
  provider_id uuid,                                    -- from the transfer's metadata (R10 groups by provider)
  amount_minor bigint NOT NULL, fee_minor bigint NOT NULL, net_minor bigint NOT NULL,
  currency char(3) NOT NULL, source_id text, imported_at timestamptz NOT NULL DEFAULT now(),
  CHECK (net_minor = amount_minor - fee_minor));

CREATE TABLE gauzy_links (                            -- off by default (flag gauzy.sync); direct engagements
  provider_id uuid NOT NULL REFERENCES providers(id),
  local_kind text NOT NULL CHECK (local_kind IN ('org','engagement','instance','person','time_log')),
  local_id text NOT NULL,
  gauzy_entity text NOT NULL, gauzy_id uuid,
  payload_hash bytea, version int NOT NULL DEFAULT 1 CHECK (version > 0),
  status text NOT NULL CHECK (status IN ('pending','synced','unknown','error','zeroed','superseded_by_adjustment')),
  last_error text, synced_at timestamptz,
  PRIMARY KEY (local_kind, local_id));
CREATE INDEX gauzy_links_status_idx ON gauzy_links (status) WHERE status IN ('pending','unknown','error');

CREATE TABLE gauzy_week_totals (
  gauzy_employee_id uuid NOT NULL, week_start date NOT NULL, gauzy_seconds int NOT NULL CHECK (gauzy_seconds >= 0),
  fetched_at timestamptz NOT NULL DEFAULT now(), PRIMARY KEY (gauzy_employee_id, week_start));

-- ---------------------------------------------------------------------------------------------------
-- Guards

CREATE TRIGGER t_upd BEFORE UPDATE ON entitlement_pools FOR EACH ROW EXECUTE FUNCTION set_updated_at();
CREATE TRIGGER t_upd BEFORE UPDATE ON trial_applications FOR EACH ROW EXECUTE FUNCTION set_updated_at();
CREATE TRIGGER t_upd BEFORE UPDATE ON human_time_entries FOR EACH ROW EXECUTE FUNCTION set_updated_at();
CREATE TRIGGER t_upd BEFORE UPDATE ON provider_payout_accounts FOR EACH ROW EXECUTE FUNCTION set_updated_at();
CREATE TRIGGER t_upd BEFORE UPDATE ON payout_statements FOR EACH ROW EXECUTE FUNCTION set_updated_at();
CREATE TRIGGER t_upd BEFORE UPDATE ON provider_usage_invoices FOR EACH ROW EXECUTE FUNCTION set_updated_at();
CREATE TRIGGER t_upd BEFORE UPDATE ON billing_caps FOR EACH ROW EXECUTE FUNCTION set_updated_at();

CREATE FUNCTION entitlement_pools_guard() RETURNS trigger
  LANGUAGE plpgsql SECURITY DEFINER SET search_path = public, pg_temp AS $$
DECLARE
  e engagements%ROWTYPE;
BEGIN
  IF TG_OP = 'UPDATE' AND (NEW.org_id, NEW.provider_id, NEW.kind, NEW.minutes_total, NEW.ever_now_slot_id, NEW.gross_minor,
                           NEW.channel_fee_minor, NEW.net_minor, NEW.engagement_id)
       IS DISTINCT FROM (OLD.org_id, OLD.provider_id, OLD.kind, OLD.minutes_total, OLD.ever_now_slot_id, OLD.gross_minor,
                         OLD.channel_fee_minor, OLD.net_minor, OLD.engagement_id) THEN
    RAISE EXCEPTION 'a pool''s owner, kind, size and reported purchase values never change (they mirror Ever Now)';
  END IF;
  IF NEW.engagement_id IS NOT NULL THEN
    SELECT * INTO e FROM engagements WHERE id = NEW.engagement_id;
    IF (e.org_id, e.provider_id) IS DISTINCT FROM (NEW.org_id, NEW.provider_id) THEN
      RAISE EXCEPTION 'pool names another org / provider than engagement %', e.code;
    END IF;
    IF NEW.kind = 'ever_now_slot' AND e.channel <> 'ever_now' THEN
      RAISE EXCEPTION 'an Ever Now purchase pool serves only an ever_now engagement (D13); % is %', e.code, e.channel;
    END IF;
    IF NEW.kind = 'direct' AND e.channel <> 'direct' THEN
      RAISE EXCEPTION 'a direct pool serves only a direct engagement (D13); % is %', e.code, e.channel;
    END IF;
    IF NEW.kind = 'everworks_postpaid' AND e.channel <> 'ever_works' THEN
      RAISE EXCEPTION 'an Ever Works pool serves only an ever_works engagement; % is %', e.code, e.channel;
    END IF;
  END IF;
  IF NEW.instance_id IS NOT NULL AND NOT EXISTS (
       SELECT 1 FROM agent_instances i WHERE i.id = NEW.instance_id AND i.org_id = NEW.org_id
         AND i.provider_id = NEW.provider_id) THEN
    RAISE EXCEPTION 'pool instance % belongs to another org / provider', NEW.instance_id;
  END IF;
  IF NEW.ever_now_profile_link_id IS NOT NULL THEN
    PERFORM assert_same_provider(NEW.provider_id,
      (SELECT provider_id FROM ever_now_profile_links WHERE id = NEW.ever_now_profile_link_id), 'profile link');
  END IF;
  RETURN NEW;
END $$;
CREATE TRIGGER t_guard BEFORE INSERT OR UPDATE ON entitlement_pools FOR EACH ROW EXECUTE FUNCTION entitlement_pools_guard();

CREATE FUNCTION trial_guard() RETURNS trigger
  LANGUAGE plpgsql SECURITY DEFINER SET search_path = public, pg_temp AS $$
DECLARE
  pool entitlement_pools%ROWTYPE;
BEGIN
  IF NEW.agent_profile_id IS NOT NULL THEN
    PERFORM assert_same_provider(NEW.provider_id, catalogue_subject_provider('agent', NEW.agent_profile_id), 'agent');
  END IF;
  IF NEW.team_id IS NOT NULL THEN
    PERFORM assert_same_provider(NEW.provider_id, catalogue_subject_provider('team', NEW.team_id), 'team');
  END IF;
  IF TG_TABLE_NAME = 'trial_grants' THEN
    SELECT * INTO pool FROM entitlement_pools WHERE id = NEW.pool_id;
    IF pool.kind IS DISTINCT FROM 'trial' OR (pool.org_id, pool.provider_id) IS DISTINCT FROM (NEW.org_id, NEW.provider_id) THEN
      RAISE EXCEPTION 'a trial grant draws on a trial pool of its own org and provider';
    END IF;
    IF NEW.application_id IS NOT NULL AND NOT EXISTS (
         SELECT 1 FROM trial_applications a WHERE a.id = NEW.application_id AND a.provider_id = NEW.provider_id
           AND a.status = 'approved') THEN
      RAISE EXCEPTION 'a trial grant follows an APPROVED application of the same provider (Q5)';
    END IF;
  END IF;
  RETURN NEW;
END $$;
CREATE TRIGGER t_guard BEFORE INSERT OR UPDATE ON trial_applications FOR EACH ROW EXECUTE FUNCTION trial_guard();
CREATE TRIGGER t_guard BEFORE INSERT OR UPDATE ON trial_grants FOR EACH ROW EXECUTE FUNCTION trial_guard();

CREATE FUNCTION pool_rows_guard() RETURNS trigger
  LANGUAGE plpgsql SECURITY DEFINER SET search_path = public, pg_temp AS $$
DECLARE
  pool entitlement_pools%ROWTYPE;
BEGIN
  IF TG_TABLE_NAME = 'pool_consumptions' AND TG_OP <> 'INSERT' THEN
    IF TG_OP = 'DELETE' AND OLD.status = 'posted' OR TG_OP = 'UPDATE' AND OLD.status = 'posted' THEN
      RAISE EXCEPTION 'a posted consumption is immutable (post an adjustment version)';
    END IF;
    IF TG_OP = 'DELETE' THEN
      RETURN OLD;                                      -- provisional rows may be replaced by the allocator
    END IF;
  END IF;
  IF NEW.pool_id IS NOT NULL THEN
    SELECT * INTO pool FROM entitlement_pools WHERE id = NEW.pool_id;
    IF pool.org_id IS DISTINCT FROM NEW.org_id THEN
      RAISE EXCEPTION 'a pool is drawn only by its own org (Q-NEW-43)';
    END IF;
  END IF;
  -- (plpgsql compiles NEW.<field> per table: the per-table checks stay in separate branches)
  IF TG_TABLE_NAME = 'pool_consumptions' THEN
    IF NEW.pool_id IS NOT NULL AND pool.provider_id IS DISTINCT FROM NEW.provider_id THEN
      RAISE EXCEPTION 'a pool is drawn only by its own provider (Q-NEW-43)';
    END IF;
  ELSIF NOT EXISTS (SELECT 1 FROM agent_instances i WHERE i.id = NEW.instance_id AND i.org_id = NEW.org_id
                      AND i.provider_id = pool.provider_id) THEN
    RAISE EXCEPTION 'a pool is pinned only to an instance of its org and provider';
  END IF;
  RETURN NEW;
END $$;
CREATE TRIGGER t_guard BEFORE INSERT OR UPDATE OR DELETE ON pool_consumptions FOR EACH ROW EXECUTE FUNCTION pool_rows_guard();
CREATE TRIGGER t_guard BEFORE INSERT OR UPDATE ON pool_pins FOR EACH ROW EXECUTE FUNCTION pool_rows_guard();

-- usage reports: Ever Now engagements only; frozen except delivery; an adjustment states its predecessor's minutes
CREATE FUNCTION usage_reports_guard() RETURNS trigger
  LANGUAGE plpgsql SECURITY DEFINER SET search_path = public, pg_temp AS $$
DECLARE
  e engagements%ROWTYPE;
  prior int;
BEGIN
  IF TG_OP = 'DELETE' THEN
    RAISE EXCEPTION 'usage reports are never deleted';
  END IF;
  IF TG_OP = 'UPDATE' THEN
    IF (to_jsonb(NEW) - ARRAY['delivery_state','sent_at','acked_at','ever_now_report_id','ack','last_error'])
       IS DISTINCT FROM (to_jsonb(OLD) - ARRAY['delivery_state','sent_at','acked_at','ever_now_report_id','ack','last_error']) THEN
      RAISE EXCEPTION 'a usage report is frozen once written: only its delivery state changes (a correction is a new version)';
    END IF;
    RETURN NEW;
  END IF;
  SELECT * INTO e FROM engagements WHERE id = NEW.engagement_id;
  IF (e.org_id, e.provider_id) IS DISTINCT FROM (NEW.org_id, NEW.provider_id) THEN
    RAISE EXCEPTION 'usage report names another org / provider than engagement %', e.code;
  END IF;
  IF e.channel <> 'ever_now' THEN
    RAISE EXCEPTION 'only Ever Now engagements are reported to Ever Now (%: %)', e.code, e.channel;
  END IF;
  IF NEW.status = 'final' AND NEW.version > 1 THEN
    SELECT minutes INTO prior FROM usage_reports
     WHERE engagement_id = NEW.engagement_id AND billing_day = NEW.billing_day AND status = 'final'
       AND version = NEW.version - 1;
    IF prior IS NULL OR prior <> NEW.previous_minutes THEN
      RAISE EXCEPTION 'adjustment version % must follow version % and state its minutes (% ≠ %)', NEW.version,
        NEW.version - 1, NEW.previous_minutes, prior;
    END IF;
  END IF;
  RETURN NEW;
END $$;
CREATE TRIGGER t_guard BEFORE INSERT OR UPDATE OR DELETE ON usage_reports FOR EACH ROW EXECUTE FUNCTION usage_reports_guard();

CREATE FUNCTION usage_statement_lines_guard() RETURNS trigger
  LANGUAGE plpgsql SECURITY DEFINER SET search_path = public, pg_temp AS $$
DECLARE
  s usage_statements%ROWTYPE;
BEGIN
  SELECT * INTO s FROM usage_statements WHERE id = NEW.statement_id;
  NEW.org_id := coalesce(NEW.org_id, s.org_id);
  NEW.provider_id := coalesce(NEW.provider_id, s.provider_id);
  IF (NEW.org_id, NEW.provider_id) IS DISTINCT FROM (s.org_id, s.provider_id) THEN
    RAISE EXCEPTION 'a statement line carries its statement''s org and provider';
  END IF;
  RETURN NEW;
END $$;
CREATE TRIGGER t_guard BEFORE INSERT OR UPDATE ON usage_statement_lines FOR EACH ROW EXECUTE FUNCTION usage_statement_lines_guard();
CREATE TRIGGER usage_statement_lines_append_only BEFORE UPDATE OR DELETE ON usage_statement_lines
  FOR EACH ROW EXECUTE FUNCTION refuse_mutation();
CREATE TRIGGER t_child BEFORE INSERT OR UPDATE ON human_time_entries FOR EACH ROW EXECUTE FUNCTION engagement_child_guard();
CREATE TRIGGER t_child BEFORE INSERT OR UPDATE ON external_hours FOR EACH ROW EXECUTE FUNCTION engagement_child_guard();

CREATE FUNCTION human_time_entries_guard() RETURNS trigger
  LANGUAGE plpgsql SECURITY DEFINER SET search_path = public, pg_temp AS $$
BEGIN
  PERFORM assert_same_provider(NEW.provider_id, catalogue_subject_provider('person', NEW.person_id), 'person');
  IF TG_OP = 'UPDATE' AND OLD.status = 'reported' THEN
    RAISE EXCEPTION 'a reported time entry is immutable (a correction is an adjustment)';
  END IF;
  RETURN NEW;
END $$;
CREATE TRIGGER t_guard BEFORE INSERT OR UPDATE ON human_time_entries FOR EACH ROW EXECUTE FUNCTION human_time_entries_guard();

CREATE FUNCTION billing_disputes_guard() RETURNS trigger
  LANGUAGE plpgsql SECURITY DEFINER SET search_path = public, pg_temp AS $$
BEGIN
  IF NOT EXISTS (SELECT 1 FROM agent_instances i WHERE i.id = NEW.instance_id AND i.org_id = NEW.org_id
                   AND i.provider_id = NEW.provider_id) THEN
    RAISE EXCEPTION 'a dispute names an instance of its own org and provider';
  END IF;
  RETURN NEW;
END $$;
CREATE TRIGGER t_guard BEFORE INSERT OR UPDATE ON billing_disputes FOR EACH ROW EXECUTE FUNCTION billing_disputes_guard();

-- an Ever Now payout line's provider is the provider of the slot it names; the import's matched total = Σ lines
CREATE FUNCTION ever_now_payout_lines_guard() RETURNS trigger
  LANGUAGE plpgsql SECURITY DEFINER SET search_path = public, pg_temp AS $$
DECLARE
  owner uuid;
BEGIN
  SELECT provider_id INTO owner FROM entitlement_pools WHERE ever_now_slot_id = NEW.slot_id;
  IF owner IS NULL THEN
    SELECT provider_id INTO owner FROM trial_grants WHERE ever_now_slot_id = NEW.slot_id;
  END IF;
  IF owner IS NOT NULL AND owner <> NEW.provider_id THEN
    RAISE EXCEPTION 'payout line for slot % names provider %, the slot belongs to %', NEW.slot_id, NEW.provider_id, owner;
  END IF;
  RETURN NEW;
END $$;
CREATE TRIGGER t_guard BEFORE INSERT ON ever_now_payout_lines FOR EACH ROW EXECUTE FUNCTION ever_now_payout_lines_guard();
CREATE TRIGGER ever_now_payout_lines_append_only BEFORE UPDATE OR DELETE ON ever_now_payout_lines
  FOR EACH ROW EXECUTE FUNCTION refuse_mutation();

CREATE FUNCTION ever_now_payout_matched() RETURNS trigger
  LANGUAGE plpgsql SECURITY DEFINER SET search_path = public, pg_temp AS $$
DECLARE
  pid uuid;
  lines bigint;
  matched bigint;
BEGIN
  IF TG_TABLE_NAME = 'ever_now_payout_import' THEN
    pid := NEW.id;
  ELSE
    pid := NEW.payout_import_id;
  END IF;
  SELECT coalesce(sum(amount_minor), 0) INTO lines FROM ever_now_payout_lines WHERE payout_import_id = pid;
  SELECT matched_minor INTO matched FROM ever_now_payout_import WHERE id = pid;
  IF matched <> lines THEN
    RAISE EXCEPTION 'Ever Now payout % : matched_minor % ≠ Σ lines % (R4)', pid, matched, lines;
  END IF;
  RETURN NULL;
END $$;
CREATE CONSTRAINT TRIGGER t_matched AFTER INSERT OR UPDATE ON ever_now_payout_import
  DEFERRABLE INITIALLY DEFERRED FOR EACH ROW EXECUTE FUNCTION ever_now_payout_matched();
CREATE CONSTRAINT TRIGGER t_matched AFTER INSERT ON ever_now_payout_lines
  DEFERRABLE INITIALLY DEFERRED FOR EACH ROW EXECUTE FUNCTION ever_now_payout_matched();

CREATE FUNCTION platform_usage_charges_guard() RETURNS trigger
  LANGUAGE plpgsql SECURITY DEFINER SET search_path = public, pg_temp AS $$
BEGIN
  IF TG_OP = 'UPDATE' AND (to_jsonb(NEW) - 'payout_id' - 'ledger_reference') IS DISTINCT FROM
                          (to_jsonb(OLD) - 'payout_id' - 'ledger_reference') THEN
    RAISE EXCEPTION 'an Ever One usage charge is booked once, at cost, and never edited (I7)';
  END IF;
  IF NEW.instance_id IS NOT NULL THEN
    PERFORM assert_same_provider(NEW.provider_id, (SELECT provider_id FROM agent_instances WHERE id = NEW.instance_id),
                                 'instance');
  END IF;
  IF NEW.payout_id IS NOT NULL THEN
    PERFORM assert_same_provider(NEW.provider_id, (SELECT provider_id FROM payout_statements WHERE id = NEW.payout_id),
                                 'payout statement');
  END IF;
  RETURN NEW;
END $$;
CREATE TRIGGER t_guard BEFORE INSERT OR UPDATE ON platform_usage_charges FOR EACH ROW EXECUTE FUNCTION platform_usage_charges_guard();

CREATE FUNCTION payout_statements_guard() RETURNS trigger
  LANGUAGE plpgsql SECURITY DEFINER SET search_path = public, pg_temp AS $$
BEGIN
  IF NEW.payout_account_id IS NOT NULL THEN
    PERFORM assert_same_provider(NEW.provider_id,
      (SELECT provider_id FROM provider_payout_accounts WHERE id = NEW.payout_account_id), 'payout account');
  END IF;
  IF TG_OP = 'UPDATE' AND OLD.status IN ('paid','informational','rolled_over')
     AND (to_jsonb(NEW) - 'updated_at' - 'pdf_object_key' - 'csv_object_key')
         IS DISTINCT FROM (to_jsonb(OLD) - 'updated_at' - 'pdf_object_key' - 'csv_object_key') THEN
    RAISE EXCEPTION 'a % payout statement is final', OLD.status;
  END IF;
  RETURN NEW;
END $$;
CREATE TRIGGER t_guard BEFORE INSERT OR UPDATE ON payout_statements FOR EACH ROW EXECUTE FUNCTION payout_statements_guard();

-- ---------------------------------------------------------------------------------------------------
-- Row-level security and grants. Money statements towards providers (payout statements, usage invoices, Ever Works
-- settlements, Ever Now payout lines) and the Gauzy links are staff / worker tables (data-model §8): RLS on as
-- defence in depth, no app grant. ever_now_payout_import, accounting_periods, reconciliation_runs, tax_rules,
-- stripe_transfer_import and gauzy_week_totals carry no tenant key and are worker / staff only; fx_rates and
-- trial_blocked_domains are readable reference data.

ALTER TABLE entitlement_pools ENABLE ROW LEVEL SECURITY;
CREATE POLICY shared_isolation ON entitlement_pools FOR SELECT TO ever_ops_app
  USING (org_id = ANY (app_org_ids()) OR provider_id = ANY (app_provider_ids()));
ALTER TABLE trial_applications ENABLE ROW LEVEL SECURITY;
CREATE POLICY shared_isolation ON trial_applications FOR ALL TO ever_ops_app
  USING (org_id = ANY (app_org_ids()) OR provider_id = ANY (app_provider_ids()))
  WITH CHECK (org_id = ANY (app_org_ids()) OR provider_id = ANY (app_provider_ids()));
ALTER TABLE trial_grants ENABLE ROW LEVEL SECURITY;
CREATE POLICY shared_isolation ON trial_grants FOR SELECT TO ever_ops_app
  USING (org_id = ANY (app_org_ids()) OR provider_id = ANY (app_provider_ids()));
ALTER TABLE pool_pins ENABLE ROW LEVEL SECURITY;
CREATE POLICY customer_isolation ON pool_pins FOR ALL TO ever_ops_app
  USING (org_id = ANY (app_org_ids())) WITH CHECK (org_id = ANY (app_org_ids()));
ALTER TABLE pool_consumptions ENABLE ROW LEVEL SECURITY;
CREATE POLICY shared_isolation ON pool_consumptions FOR SELECT TO ever_ops_app
  USING (org_id = ANY (app_org_ids()) OR provider_id = ANY (app_provider_ids()));
ALTER TABLE usage_reports ENABLE ROW LEVEL SECURITY;
CREATE POLICY shared_isolation ON usage_reports FOR SELECT TO ever_ops_app
  USING (org_id = ANY (app_org_ids()) OR provider_id = ANY (app_provider_ids()));
ALTER TABLE usage_statements ENABLE ROW LEVEL SECURITY;
CREATE POLICY shared_isolation ON usage_statements FOR SELECT TO ever_ops_app
  USING (org_id = ANY (app_org_ids()) OR provider_id = ANY (app_provider_ids()));
ALTER TABLE usage_statement_lines ENABLE ROW LEVEL SECURITY;
CREATE POLICY shared_isolation ON usage_statement_lines FOR SELECT TO ever_ops_app
  USING (org_id = ANY (app_org_ids()) OR provider_id = ANY (app_provider_ids()));
ALTER TABLE billing_caps ENABLE ROW LEVEL SECURITY;
CREATE POLICY customer_isolation ON billing_caps FOR ALL TO ever_ops_app
  USING (org_id = ANY (app_org_ids())) WITH CHECK (org_id = ANY (app_org_ids()));
ALTER TABLE billing_notifications ENABLE ROW LEVEL SECURITY;
CREATE POLICY customer_isolation ON billing_notifications FOR SELECT TO ever_ops_app
  USING (org_id = ANY (app_org_ids()));
ALTER TABLE human_time_entries ENABLE ROW LEVEL SECURITY;
CREATE POLICY shared_isolation ON human_time_entries FOR ALL TO ever_ops_app
  USING (org_id = ANY (app_org_ids()) OR provider_id = ANY (app_provider_ids()))
  WITH CHECK (org_id = ANY (app_org_ids()) OR provider_id = ANY (app_provider_ids()));
ALTER TABLE external_hours ENABLE ROW LEVEL SECURITY;
CREATE POLICY shared_isolation ON external_hours FOR SELECT TO ever_ops_app
  USING (org_id = ANY (app_org_ids()) OR provider_id = ANY (app_provider_ids()));
ALTER TABLE billing_adjustments ENABLE ROW LEVEL SECURITY;
CREATE POLICY shared_isolation ON billing_adjustments FOR SELECT TO ever_ops_app
  USING (org_id = ANY (app_org_ids()) OR provider_id = ANY (app_provider_ids()));
ALTER TABLE billing_disputes ENABLE ROW LEVEL SECURITY;
CREATE POLICY shared_isolation ON billing_disputes FOR ALL TO ever_ops_app
  USING (org_id = ANY (app_org_ids()) OR provider_id = ANY (app_provider_ids()))
  WITH CHECK (org_id = ANY (app_org_ids()) OR provider_id = ANY (app_provider_ids()));
ALTER TABLE platform_usage_charges ENABLE ROW LEVEL SECURITY;
CREATE POLICY provider_isolation ON platform_usage_charges FOR SELECT TO ever_ops_app
  USING (provider_id = ANY (app_provider_ids()));
ALTER TABLE provider_payout_accounts ENABLE ROW LEVEL SECURITY;
CREATE POLICY provider_isolation ON provider_payout_accounts FOR ALL TO ever_ops_app
  USING (provider_id = ANY (app_provider_ids())) WITH CHECK (provider_id = ANY (app_provider_ids()));
ALTER TABLE settlement_statements ENABLE ROW LEVEL SECURITY;
CREATE POLICY provider_isolation ON settlement_statements FOR SELECT TO ever_ops_app
  USING (provider_id = ANY (app_provider_ids()));
ALTER TABLE ever_now_payout_lines ENABLE ROW LEVEL SECURITY;
CREATE POLICY provider_isolation ON ever_now_payout_lines FOR SELECT TO ever_ops_app
  USING (provider_id = ANY (app_provider_ids()));
ALTER TABLE payout_statements ENABLE ROW LEVEL SECURITY;
CREATE POLICY provider_isolation ON payout_statements FOR SELECT TO ever_ops_app
  USING (provider_id = ANY (app_provider_ids()));
ALTER TABLE provider_usage_invoices ENABLE ROW LEVEL SECURITY;
CREATE POLICY provider_isolation ON provider_usage_invoices FOR SELECT TO ever_ops_app
  USING (provider_id = ANY (app_provider_ids()));
ALTER TABLE gauzy_links ENABLE ROW LEVEL SECURITY;
CREATE POLICY provider_isolation ON gauzy_links FOR SELECT TO ever_ops_app
  USING (provider_id = ANY (app_provider_ids()));

GRANT SELECT ON entitlement_pools, trial_grants, pool_consumptions, usage_reports, usage_statements,
  usage_statement_lines, external_hours, billing_adjustments, platform_usage_charges, trial_blocked_domains, fx_rates
  TO ever_ops_app;
GRANT SELECT, INSERT, UPDATE ON trial_applications, billing_caps, human_time_entries, billing_disputes,
  provider_payout_accounts TO ever_ops_app;
GRANT SELECT, INSERT ON pool_pins TO ever_ops_app;
GRANT SELECT ON purchases_in TO ever_ops_app, ever_ops_worker, ever_ops_ro;
