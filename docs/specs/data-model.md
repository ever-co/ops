# Ever Ops — data model (Postgres)

> **Key rules.** Ever Ops (repo `ever-co/ops`, crates/images `ever-ops-*`, database `ever_ops`, infra tables `ops_*`)
> serves `ops-app.ever.co` (customer app, provider portal, operator console) and `ops-admin.ever.co` (Ever Ops staff);
> the API is reached same-origin through each app's proxy and runs internally as the `ever-ops-api` service. **A
> provider (the examples use Sample Agency, a made-up agency) is a tenant**, not the platform: every catalogue,
> engagement, fleet, work, metering and billing row carries `provider_id` (§4.1 `providers`), and RLS isolates by
> `provider_id` and by the customer `org_id` (§3.4). **Teams** (humans + agents sold as one unit) are first-class (§4.2,
> §4.8). Machines, the agent runtime and inference belong to **Ever One** and are mirrored here only as opaque
> references (§4.4). Agency **website content** (case studies, logos, jobs …) is not part of Ever Ops (§4.11 note).
> Identity: the magic link always, plus the OpenID Connect issuers an installation lists (Ever ID on the hosted service,
> Rauthy or another on a self-hosted one). User-facing text says **"operated agents"** (first mention "human-operated
> agents"), unit **"operated agent-hour"**, badges **Agent** / **Operated** (the small label "Ops", labelled "Operated")
> / **Automated** / **Team** / **Human**; `managed` is the technical column name. Sibling docs:
> [`../README.md`](../README.md), [`teams-spec.md`](teams-spec.md).

*The money and metering tables are specified behaviourally in [`metering-billing-spec.md`](metering-billing-spec.md)
("the billing spec"); this file is their DDL.*

Sources: [`../architecture.md`](../architecture.md) §4.4, §10, §11, §12;
[`catalogue-spec.md`](catalogue-spec.md);
[`teams-spec.md`](teams-spec.md) §1, §3, §6, §7;
the Ever One repository (`ever-co/one`).

> **What is built.** The schema is the migrations in `crates/db/migrations/`, applied by `ever-ops-admin migrate` through
> `sqlx` (`crates/db/src/lib.rs`); the server refuses to start against a database that is behind it. They follow the DDL of
> this document, and where the two differ the migrations are right. Tables that exist but that only the seeds of §9
> write: `tasks`, `task_events`, `work_diary_entries`, `daily_reports` (rows are only edited and marked sent),
> `billing_days`, `billable_minutes`, `working_intervals`, `team_hour_buckets`, `pool_consumptions`, `usage_reports`,
> `usage_statements`, `payout_statements`, `trial_applications`, `trial_grants`, `operator_slots`, `slot_bookings`,
> `availability`, `operator_availability`, `leads`, `incidents`, `support_requests`, `reconciliation_runs`, `entity_revisions` and the
> ledger tables. **Not built:** the Stripe Connect plugin schema (D9, P1 of §7) and `ever-ops-admin verify-ledger`
> (§12.3; the check is the SQL function `ledger_verify_chain()`).

---

## 0. Assumptions

| # | Assumption |
|---|---|
| D1 | One Postgres database per environment (`ever_ops` by default) that **no other product uses**; the Postgres server or cluster may be dedicated or shared (deployment spec §2.1). Postgres ≥ 17. No PG 18-only feature is required. Ever One (`ever-co/one`) has its own database; nothing here joins to it — the link is an opaque id (`platform_machine_id`, `instance_id` labels). |
| D2 | Extensions `btree_gist` (exclusion constraints on ranges with `=` columns) and `citext` exist. The first migration creates them when its role may, and otherwise asserts that they exist: where the migration role is not allowed to, create them when you create the database. |
| D3 | Primary keys are `uuid`. The application generates **UUIDv7** (time-ordered, `uuid` crate `v7` feature); the column default `gen_random_uuid()` is only a safety net for manual SQL. **On the wire ids are bare UUIDv7 strings** — no `org_`, `blk_`, `inv_`, `ins_`, `prv_` prefixes anywhere. The tables shared with Ever Now keep their `BIGSERIAL`/ULID keys (internal only). |
| D4 | All timestamps `timestamptz` (UTC). Money is `bigint` minor units + `currency char(3)` (`USD`; `MIN` in the ledger only). Hours are never stored as floats: minutes as `int`, invoice quantities as tenths of an hour (`int`). |
| D5 | **Two tenancy keys.** Demand side: the customer **organization** (`org_id`) on every customer-owned row. Supply side: the **provider** (agency, `provider_id`) on every row a provider owns or serves — catalogue, engagements, instances, work, diary, metering, billing, payouts. An engagement links exactly one customer org to exactly one provider; rows under an engagement carry both keys. The API sets `SET LOCAL app.org_ids = '{…}'` (customer memberships) and `SET LOCAL app.provider_ids = '{…}'` (provider memberships) per transaction; row-level security (§3.4) enforces them as a second line of defence. Ever Ops staff and the worker use a role with `BYPASSRLS`; **Ever Ops staff are not provider staff** — staff are `staff_scope_grants` holders, provider staff are `provider_members` rows, and neither implies the other. |
| D6 | **No hard deletes.** Every FK is `ON DELETE RESTRICT`; tables that need hiding have `archived_at timestamptz NULL`. Append-only tables (ledger, meter events, audit, closed billable minutes) refuse `UPDATE`/`DELETE` by trigger. |
| D7 | Locale-dependent catalogue text is stored as a JSONB column `tr` keyed by locale (`{"en": {...}, "fr": {...}}`), `en` mandatory, keys validated by trigger against `locale_code`. Thirteen locales × small entities make side tables more cost than value. Per-locale publishing is `published_locales` / `machine_translated` on every `tr`-bearing catalogue table. Agency page copy is not here: it lives in each agency's own site (for Sample Agency: content-as-code). |
| D8 | Table names follow the architecture (§10) except where code shared with Ever Now keeps its names: the ledger keeps Ever Now's singular names `ledger_account`, `ledger_entry`, `ledger_posting`, `ledger_idempotency` (architecture's `ledger_entries` = `ledger_entry` + `ledger_posting`); the outbox, topic-sequence, job and rail-call tables shared with Ever Now are `ops_outbox`, `ops_topic_seq`, `ops_job`, `ops_rail_call` (the `ops_` prefix marks infrastructure shared with Ever Now; domain tables are unprefixed inside the `ever_ops` database). Operator attaches are `sessions` (architecture name); login sessions are `auth_sessions`. |
| D9 | The Stripe plugin schema `p_payments_stripe` keeps only **`payee`** (provider payout accounts through Stripe Connect, §4.9) and **`event`** (Connect webhooks), built on Ever Now's `crates/plugins/payments-stripe/migrations/` (the `payouts-stripe-connect` plugin). The **buyer tables `customer`, `customer_pending`, `instrument` and `hosted_session` are not part of it**: Ever Ops never creates a buyer customer, instrument or hosted checkout session — buyers pay in Ever Now. "payee" references point to `providers.id`. |
| D10 | **Providers are tenants, not configuration.** Nothing in the schema is specific to one agency; the seeded example provider is `sample-agency` (§9). A team belongs to one provider; a customer may hold engagements with several providers; one engagement never spans two providers. |
| D11 | **Ever One owns execution.** `machines` is a read-model of Ever One's Provisioner records (events `machine.*`), `llm_usage_hourly` is filled from the Inference API's usage reads, secrets roles are issued by Ever One. Ever Ops never stores a cloud-backend (Hetzner/Proxmox/Kubernetes) credential. Which backend a tenant may use is Ever One's per-tenant target policy, not an Ever Ops column. |
| D12 | **Self-host mode.** A self-hosted instance (single binary + Postgres via `docker compose`, or k8s) runs **the same migrations** — there is no second schema. Hosted-only features are switched off by flags, not by missing tables: `stripe_connect` payouts (`provider_payout_accounts.rail = 'stripe_connect'`), the Ever Works door and the Gauzy link stay empty when their flag is off (the Gauzy link is **off by default** everywhere). A self-hosted instance links to Ever Now (hosted or self-hosted) through **its own seller-workspace credentials**: `ever_now_profile_links`, pools, usage reports and statements fill the same way, but it runs `EVER_OPS_MONEY_MODE = statements_only` (billing spec A14; every environment variable carries the one prefix `EVER_OPS_`) — the instance's workspace owner is the payee Ever Now pays directly, only MIN ledger entries are posted, and `payout_statements` are `informational`. Without Ever Now it is operations only (direct pools, no money in Ever Ops). On self-host Postgres the app role usually owns the database, so migration 0001 may `CREATE EXTENSION IF NOT EXISTS btree_gist, citext` when it is allowed to (D2). The self-host seed set is `--set selfhost` (§9): one provider = the agency running the instance, no Sample Agency rows. |
| D13 | **No commerce in Ever Ops (Now-vs-Ops boundary).** Ever Now is the commerce master: it sells, charges the buyer (its 5 % buyer + 10 % seller, once), takes the $9 trial verification fee (no platform fees on it, passed through to the provider), executes refunds (money-back = unused hours of the first block only) and disputes, and pays Ever Ops as seller of record for linked profiles. Ever Ops **never** prices, sells, invoices buyers or charges a fee: it **mirrors** what it needs (prices, `ever_now_price_mirror`; billing mode and member rates, `teams` / `team_members`; purchases and balances, `entitlement_pools` of kind `ever_now_slot` = the view `purchases_in`), **reports usage** (`usage_reports`, Ever Now's usage-report API), sends customers **usage statements** (hours, not invoices), and **pays providers** (`payout_statements` = gross at the price paid − Ever Now's 10 % passed through − Ever One usage at cost ± holdbacks and clawbacks; trial verification fees in full). Engagements that never touched Ever Now (channel `direct`: agency site, Upwork, offline; self-host without Ever Now) have a valueless `direct` pool and no money in Ever Ops — the provider bills outside; their Ever One usage is netted against the provider's payouts or, after 60 days negative, invoiced at cost (`provider_usage_invoices`, `CMU-`) — cost recovery, not buyer commerce. There are no fee tables and no per-provider rates. |
| D14 | **Gate modes.** Every engagement has `gate_mode` ∈ `buyer_approves` (default) · `provider_decides` · `no_gate`, chosen by the customer; the latter two need a current row in `waiver_acceptances` (who, when, waiver text version). Operated (managed) instances keep the operator gate in every mode. **`deploy.production` needs the client's explicit approval in every gate mode**, and only to environments a client owner enabled (`engagements.deploy_envs`): a one-off approval per deploy (`approvals`), or — **only for automated agents under `no_gate`** — a standing approval given once at activation as a **separate explicit opt-in**, recorded as a consent artefact (`deploy_consents`); operated agents ask the client each time. **`pr.merge` needs a one-off client approval every time** (never trusted, never standing). A waiver never covers deploys or merges. The runtime reads `gate_mode`, `trusted_action_kinds`, `waiver_ref`, `production_deploy_approved` and `retention_days` from Ever Ops (api-spec §7). |
| D15 | **Slots.** Operated agents and teams are slot-based like humans: `operator_slots` hold the operators' and leads' calendars; trials and hires of operated agents and teams are booked into the next free slot (`slot_bookings`); automated agents start instantly (a booking with `kind = instant`). The next free slot is pushed to the Ever Now listing. |
| D16 | **Retention and agent machines.** Each engagement carries the client's `retention_days` (7–180, default 30). Agent instance machines are the one exception to keeping everything, under **export → verify → destroy**: a machine is destroyed only after a workspace export that **Ever One** verified (`export.verified`) — the export lives in **Ever One's archive storage**, not in Ever Ops (no MinIO bucket, no snapshot), kept for `retention_days` and wiped by Ever One at `retention_until` + 7 days — with its audit row; database rows are still never deleted (D6). Applicant PII (trial applications, leads, declined provider applications) is anonymised in place 12 months after the application closes or on request (`anonymised_at`), keeping the row, its stage history and anonymised stats. |

---

## 1. Conventions

```sql
-- every mutable table
created_at  timestamptz NOT NULL DEFAULT now(),
updated_at  timestamptz NOT NULL DEFAULT now()      -- maintained by trigger set_updated_at()

CREATE FUNCTION set_updated_at() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN NEW.updated_at := now(); RETURN NEW; END $$;

CREATE FUNCTION refuse_mutation() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN RAISE EXCEPTION '% is append-only: % refused', TG_TABLE_NAME, TG_OP; END $$;

CREATE FUNCTION check_tr_locales() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE k text;
BEGIN
  IF NEW.tr IS NULL OR NOT (NEW.tr ? 'en') THEN RAISE EXCEPTION '%.tr must contain en', TG_TABLE_NAME; END IF;
  FOR k IN SELECT jsonb_object_keys(NEW.tr) LOOP
    PERFORM k::locale_code;              -- raises on an unknown locale
  END LOOP;
  RETURN NEW;
END $$;
```

Every table with `updated_at` gets `CREATE TRIGGER t_upd BEFORE UPDATE … EXECUTE FUNCTION set_updated_at()`;
every table with `tr` gets `CREATE TRIGGER t_tr BEFORE INSERT OR UPDATE … EXECUTE FUNCTION check_tr_locales()`.
These triggers are not repeated in the DDL below. Index names: `<table>_<cols>_idx`; unique `…_key`.

Roles — **these four, everywhere** (create them before the first migration; the
self-host compose does): `ever_ops_owner` (owns objects, runs migrations), `ever_ops_app` (the `api`,
`instance` and `hooks` binary roles; RLS applies), `ever_ops_worker` (the `worker` and `gateway` roles + CLI;
`BYPASSRLS`), `ever_ops_ro` (reporting, read-only, `BYPASSRLS`). Connection pools are sized per binary role.

**Terminology.** In this schema, `provider` / `provider_id` always means the **agency tenant**
(`providers`). Infrastructure vendors are a machine `backend` (`hetzner`, `proxmox`, `ever_node`),
LLM vendors are an inference `vendor`, and a webhook sender is a webhook `source`.

---

## 2. Enums

```sql
CREATE TYPE locale_code      AS ENUM ('en','ar','bg','zh','nl','fr','de','he','it','pl','pt','ru','es');
CREATE TYPE tier             AS ENUM ('engineer','senior','lead','specialist');   -- 'specialist' is a specialisation label, never a price band — a specialist agent is PRICED at one of the three tiers (default senior); listings expose engineer / senior / lead only
CREATE TYPE human_role       AS ENUM ('engineer','senior_engineer','lead_engineer','designer','project_manager','qa_engineer');
  -- three engineering tiers, no Junior/Middle
CREATE TYPE role             AS ENUM ('owner','member','viewer','staff');   -- customer-org roles; 'staff' = provider or Ever Ops staff shown in an org
CREATE TYPE provider_role    AS ENUM ('provider_owner','provider_admin','operator','provider_billing');
CREATE TYPE provider_status  AS ENUM ('onboarding','active','suspended','offboarded');   -- applications: provider_applications (§4.13)
CREATE TYPE channel_kind     AS ENUM ('ever_now','ever_works','direct');   -- where the customer paid (billing spec §1 "Channel"):
  -- ever_now = Ever Now's checkout, Ever Now pays Ever Ops (purchases imported as pools); ever_works = Ever Works billing;
  -- direct = the provider bills its client outside Ever Ops (agency-site hand-offs, Upwork clients, offline) — NO money in
  -- Ever Ops; engagements.direct_source tells which.
CREATE TYPE team_member_kind AS ENUM ('human','agent');
CREATE TYPE team_member_role AS ENUM ('lead','engineer','qa','pm','design','specialist');
CREATE TYPE team_billing_mode AS ENUM ('per_member','team_rate');   -- "Billed per member" | "Billed as a team"
CREATE TYPE engagement_kind  AS ENUM ('agent','team','human');   -- 'human' = human hours only, no machines; operations only
                                                                 --   (humans: Ever Now human profiles + Upwork links)
CREATE TYPE gate_mode        AS ENUM ('buyer_approves','provider_decides','no_gate');   -- chosen per engagement by the customer
CREATE TYPE approver_kind    AS ENUM ('operator','buyer');       -- operator: operated instances (every gate mode); buyer: automated
                                                                 --   instances' gated actions under buyer_approves (and untrusted kinds under
                                                                 --   provider_decides), plus every production deploy
CREATE TYPE identity_issuer  AS ENUM ('rauthy','ever_id','magic_link');
CREATE TYPE handoff_kind     AS ENUM ('agency_handoff','ever_now_activation','everworks_link','trial_lead');
CREATE TYPE instance_state   AS ENUM ('requested','provisioning','enrolling','ready','working','waiting',
                                      'paused','suspended','archiving','destroyed','failed');
CREATE TYPE meter_event_kind AS ENUM ('state_change','heartbeat');
CREATE TYPE meter_reason     AS ENUM ('task_started','task_resumed','task_done','client_reply','client_review',
  'client_merge','operator_review','operator_takeover','approval_pending','ci_wait','provider_outage',
  'rate_limited','budget_stop','client_pause','operator_pause','balance_exhausted','cap_daily','cap_weekly',
  'payment_overdue','staff_suspend','upgrade','smoke_eval','provisioning','recovery','crash');
CREATE TYPE task_state       AS ENUM ('queued','assigned','in_progress','waiting_client','waiting_operator',
                                      'in_review','done','cancelled','failed');
CREATE TYPE task_source      AS ENUM ('tracker','chat','github','email','operator','portal');
CREATE TYPE action_kind      AS ENUM (   -- CLOSED: exactly agent-repo-spec §3.5; every spec cites §3.5
  'message.ack','message.progress','message.retract','message.reply','message.post','message.external',
  'email.send','comment.progress','issue.comment.internal','comment.issue','comment.pr',
  'issue.create','issue.update','issue.transition','issue.assign','issue.close','label.add',
  'branch.push','branch.delete','branch.push_default','branch.force_push',
  'pr.draft','pr.ready','pr.review','pr.merge','deploy.preview','deploy.production',
  'dependency.add','migration.run','spend.external','secret.read','repo.create','webhook.create',
  'secret.write','repo.delete','repo.settings','member.invite');   -- 37 kinds
  -- gate classes (agent-repo §3.5 A / R / G / C / F): class C deploy.production and pr.merge always need the client's explicit
  --   approval (pr.merge one-off every time; deploy.production may carry a standing consent only for automated agents
  --   under no_gate); never trusted under provider_decides. Forbidden on client repos (refused, never approvable):
  --   branch.push_default, branch.force_push, repo.delete, repo.settings, member.invite, secret.write.
CREATE TYPE event_kind       AS ENUM ('message.received','mention.received','ticket.assigned','ticket.updated',
  'ticket.commented','pr.opened','pr.commented','pr.reviewed','pr.merged','ci.status','task.created',
  'task.state_changed','instance.state_changed','action.requested','action.executed','action.failed',
  'approval.requested','approval.decided','operator.note','budget.threshold');
CREATE TYPE approval_state   AS ENUM ('pending','approved','rejected','withdrawn','expired','superseded');
  -- one state machine: pending → approved | rejected | withdrawn | expired | superseded; an edited message action is
  --   'approved' with approvals.edited = true; expiry per subject: 24 h gated actions, 7 days plans (platform_settings)
CREATE TYPE approval_subject AS ENUM ('action','plan','cap_change','trusted_actions','instructions');
CREATE TYPE connection_kind  AS ENUM ('slack','telegram','discord','linear','plane','github','jira','email','notion','figma');
CREATE TYPE engagement_state AS ENUM ('draft','trial','active','paused','ended');
CREATE TYPE machine_backend  AS ENUM ('hetzner','proxmox','kubernetes','other_cloud','ever_node');
  -- Ever One target plugins, chosen per tenant; ever_node = Ever Nodes
CREATE TYPE assignment_role  AS ENUM ('lead_operator','backup_operator','reviewer');
CREATE TYPE incident_scope   AS ENUM ('fleet','backend','region','machine','instance','inference_vendor','agency');
  -- 'backend' = a cloud vendor; 'agency' = one provider's whole operation (e.g. its operators unavailable)
CREATE TYPE billing_day_status AS ENUM ('open','closed','reported');   -- 'reported' = Ever Now acknowledged the final usage report
CREATE TYPE pool_kind        AS ENUM ('trial','ever_now_slot','staff_credit','everworks_postpaid','direct');
  -- billing spec §5.1: ever_now_slot = an Ever Now purchase imported by webhook;
  -- direct = the unbounded, valueless pool of a direct engagement
CREATE TYPE pool_status      AS ENUM ('pending','active','refunding','disputed','exhausted','expired',
                                      'refunded','revoked','closed');
CREATE TYPE pool_scope       AS ENUM ('organization','engagement','instance');
CREATE TYPE subject_kind     AS ENUM ('agent_tier','agent_profile','human_role','person','team','team_member');
  -- 'team' = the team rate (billing_mode team_rate); 'team_member' = a member's rate inside a team (per_member)
-- no invoice enums: buyer invoices are Ever Now's; Ever Ops issues usage statements, usage reports, payout statements
--   and, to providers only, at-cost Ever One usage invoices (provider_usage_invoices)
CREATE TYPE rail_kind        AS ENUM ('ever_now','everworks','stripe_connect','bank','ever');   -- money in: 'ever_now' (Ever Now remittances;
                                                                                               --   'ever' accepted as the same rail), 'everworks', 'bank'
                                                                                               --   (providers paying CMU- invoices); money out: 'stripe_connect'
CREATE TYPE publication_state AS ENUM ('draft','published','hidden','archived');
CREATE TYPE moderation_state AS ENUM ('pending','approved','changes_requested','hidden');   -- Ever Ops staff review of provider catalogue
CREATE TYPE person_kind      AS ENUM ('employee','contractor','alumni');
CREATE TYPE ledger_entry_type AS ENUM (   -- mirrors the billing spec §6.3 list exactly (that list is authoritative)
  'ever.import','ever.import_min','ever.payout',                       -- Ever Now purchase imported as a pool; Ever Now remits
  'usage.consume','usage.recognize','usage.split','usage.trial','usage.overage','usage.adjust','usage.adjust_min',
  'holdback.withhold','holdback.release',
  'human.recognize','team.recognize','team.consume','direct.consume',
  'everworks.accrue','everworks.accrue_min','everworks.settle',
  'trial.verification_fee','trial.grant','trial.expire','credit.grant', -- the $9 goes to the provider in full
  'ever.refund','ever.refund_min','purchase.expire','purchase.expire_min','purchase.revoke','purchase.revoke_min',
  'ever.clawback','provider.clawback',                                 -- refunds, disputes and clawbacks executed in Ever Now
  'usage.recharge','receivable.net','receivable.settle','receivable.writeoff',   -- Ever One usage at cost; provider receivables
  'provider.payout','provider.payout_reversal','payment.fee');          -- Stripe Connect transfers to providers
```

Adding a value is `ALTER TYPE … ADD VALUE` in a new migration (additive, never removed).

---

## 3. Platform infrastructure tables

### 3.1 Outbox, jobs, rail calls (shared with Ever Now `crates/db`)

```sql
-- follows Ever Now 20260829120000_core_outbox.sql
CREATE TABLE ops_outbox (
  id text PRIMARY KEY,                       -- ULID; consumer dedupe key
  topic text NOT NULL, seq bigint NOT NULL,
  event_type text NOT NULL, data jsonb NOT NULL,
  created_at timestamptz NOT NULL DEFAULT now(), dispatched_at timestamptz,
  UNIQUE (topic, seq));
CREATE INDEX ops_outbox_undispatched ON ops_outbox (id) WHERE dispatched_at IS NULL;
CREATE INDEX ops_outbox_topic_seq ON ops_outbox (topic, seq);
CREATE TABLE ops_topic_seq (topic text PRIMARY KEY, last_seq bigint NOT NULL DEFAULT 0);

-- Ever Now 20260829180000_core_jobs.sql + the parked_at/dedupe_key columns its outbox.rs uses
CREATE TABLE ops_job (
  id bigserial PRIMARY KEY, kind text NOT NULL, payload jsonb NOT NULL,
  run_at timestamptz, claimed_at timestamptz, completed_at timestamptz, parked_at timestamptz,
  attempts int NOT NULL DEFAULT 0, last_error text, dedupe_key text,
  created_at timestamptz NOT NULL DEFAULT now());
CREATE INDEX ops_job_claimable ON ops_job (run_at NULLS FIRST, id)
  WHERE claimed_at IS NULL AND completed_at IS NULL AND parked_at IS NULL;
CREATE UNIQUE INDEX ops_job_dedupe_key ON ops_job (dedupe_key)
  WHERE dedupe_key IS NOT NULL AND completed_at IS NULL;
```

`ops_rail_call` follows Ever Now's `20260901120000_rail_dispatch.sql` + `20260901130000_rail_resolution_winner.sql`
(one row per outbound money call: **provider payout transfer**; resolution winner guard). Retention: jobs
completed > 90 days are moved by `ever-ops-admin jobs archive` to Ever Ops's object storage (`EVER_OPS_STORAGE`) as JSONL.
Jobs that call Ever One (`instance.provision`, machine commands,
`inference.register`) carry the Provisioner idempotency key in `dedupe_key` (one key per job step,
Ever One README §2).

### 3.2 Webhook inbox and mail outbox

```sql
CREATE TABLE webhook_inbox (               -- generalises Ever Now ever_rail_event (20260902120200)
  id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  source text NOT NULL CHECK (source IN ('stripe','ever_now','ever_works','github','slack','telegram',
                                         'discord','linear','plane','email','gauzy','ever_one')),
                                            -- ever_one = Provisioner / gateway events pushed to /internal/platform-events;
                                            --   gauzy only with the Gauzy flag (off by default)
  provider_id uuid,                         -- agency the event concerns, when known after parsing (FK §4.1)
  source_event text NOT NULL UNIQUE,        -- '<source>:<delivery id>'
  event_type text NOT NULL,
  reference text,                           -- sender's object id
  occurred_at timestamptz, received_at timestamptz NOT NULL DEFAULT now(),
  signature_ok boolean NOT NULL,
  raw jsonb NOT NULL,                       -- secrets redacted before insert
  acknowledged_at timestamptz,              -- set only after the consumer transaction commits
  attempts int NOT NULL DEFAULT 0, last_error text);
CREATE INDEX webhook_inbox_pending ON webhook_inbox (id) WHERE acknowledged_at IS NULL;

-- follows Ever Now 20260830230000_core_identity.sql mail_outbox
CREATE TABLE mail_outbox (
  id text PRIMARY KEY, to_address citext NOT NULL, template text NOT NULL, data jsonb NOT NULL,
  created_at timestamptz NOT NULL DEFAULT now(), sent_at timestamptz, attempts int NOT NULL DEFAULT 0,
  last_error text, halted_at timestamptz);
CREATE INDEX mail_outbox_unsent ON mail_outbox (created_at) WHERE sent_at IS NULL;
```

### 3.3 Ledger (built on Ever Now's `crates/ledger` schema)

```sql
CREATE TABLE ledger_account (
  id bigserial PRIMARY KEY,
  key text NOT NULL UNIQUE,                          -- e.g. 'liab:prepaid:<org>:<pool>', 'min:pool:<pool>'
  kind text NOT NULL CHECK (kind IN ('asset','liability','revenue','expense','memo')),   -- 'memo' added
  currency text NOT NULL CHECK (currency IN ('USD','EUR','MIN')),                        -- 'MIN' added
  provider_id uuid,                                  -- set on every provider-attributable account (no FK: the ledger
  org_id uuid,                                       --   stays independent of domain tables; filled from the key)
  created_at timestamptz NOT NULL DEFAULT now());
-- Account keys follow the billing spec §6.2 chart verbatim (pass-through rule: Ever Ops has NO revenue of its own from a sale and
-- NO fee); the main families:
--   'liab:prepaid:<org>:<pool>'              the customer's prepaid value per imported Ever Now purchase pool
--   'asset:recv:ever' / 'asset:recv:everworks'  what Ever Now / Ever Works owe Ever Ops (seller of record) net of their fees
--   'rev:provider_services:<provider>:…'     pass-through clearing accounts (agent:<tier>, human:<role>, team:<team>, breakage), zero after
--                                            every usage.split
--   'exp:channel_fee:ever' / '…:everworks'   the channel's seller fee, passed through so the provider bears it
--   'provider:payable:<provider>' / 'provider:holdback:<provider>' / 'provider:receivable:<provider>'
--   'rev:platform_usage:<provider>' / 'exp:ever_one_usage' / 'liab:ever_one'   Ever One usage recharged AT COST
--   'liab:tax:<jurisdiction>'                VAT on at-cost usage invoices to providers only
--   'min:pool:<pool>', 'min:issued:*', 'min:delivered:*', 'min:refunded', 'min:expired', 'min:revoked'   (MIN, memo)

CREATE TABLE ledger_entry (
  id bigserial PRIMARY KEY,
  ulid text NOT NULL UNIQUE,
  kind text NOT NULL CHECK (kind = ANY (enum_range(NULL::ledger_entry_type)::text[])),
  reference text,
  occurred_at timestamptz NOT NULL DEFAULT now(),
  prev_hash text NOT NULL, hash text NOT NULL,
  platform_entity text NOT NULL,                     -- no default; 'ever-co' (fallback 'ever-technologies-ltd')
  rail text CHECK (rail IS NULL OR rail = ANY (enum_range(NULL::rail_kind)::text[])),
  attestation_ref text CHECK (attestation_ref IS NULL OR length(btrim(attestation_ref)) > 0),
  provider_id uuid,                                  -- dimension (billing spec A4): required by trigger ledger_entry_names_its_provider() for
                                                     --   every kind touching provider:*, rev:provider_services:*, exp:channel_fee:* or a pool
  pool_ref uuid,                                     -- the entitlement pool an import, split, refund, expiry or revocation entry concerns
  door pool_kind);                                   -- the pool kind a usage.split consumed (column name kept; money treatment depends on it)

CREATE TABLE ledger_posting (
  id bigserial PRIMARY KEY,
  entry_id bigint NOT NULL REFERENCES ledger_entry(id),
  account_id bigint NOT NULL REFERENCES ledger_account(id),
  amount_minor bigint NOT NULL,                      -- debit +, credit −
  currency text NOT NULL);

CREATE TABLE ledger_idempotency (
  kind text NOT NULL, reference text NOT NULL,
  entry_id bigint NOT NULL REFERENCES ledger_entry(id) ON DELETE RESTRICT,
  claimed_at timestamptz NOT NULL DEFAULT now(),
  PRIMARY KEY (kind, reference));

CREATE INDEX ledger_posting_account ON ledger_posting (account_id);
CREATE INDEX ledger_posting_entry   ON ledger_posting (entry_id);
CREATE INDEX ledger_entry_reference ON ledger_entry (reference);
CREATE INDEX ledger_entry_kind_time ON ledger_entry (kind, occurred_at);
CREATE INDEX ledger_account_key_prefix ON ledger_account (key text_pattern_ops);   -- LIKE 'liab:prepaid:<org>:%'
CREATE INDEX ledger_account_provider ON ledger_account (provider_id) WHERE provider_id IS NOT NULL;
CREATE INDEX ledger_entry_provider ON ledger_entry (provider_id, occurred_at) WHERE provider_id IS NOT NULL;
CREATE INDEX ledger_entry_pool ON ledger_entry (pool_ref) WHERE pool_ref IS NOT NULL;
```

Triggers shared with Ever Now: `ledger_immutable()` on both tables (BEFORE UPDATE OR DELETE),
deferred constraint triggers `ledger_entry_balances()`, `ledger_entry_single_currency()`,
`ledger_entry_names_its_rail()` (account key `rail:funds`), and `ledger_posting_currency_matches()`
(BEFORE INSERT). Added: `ledger_entry_period_open()` BEFORE INSERT — raises unless
`accounting_periods` has a row with `status = 'open'` covering `NEW.occurred_at` (billing spec §6.6). The
hash algorithm (`hash_entry` in `crates/ledger/src/lib.rs`) is unchanged; `MIN` needs
`Currency::Min` (exponent 0, code `MIN`) in `crates/core/src/money.rs`.

### 3.4 Row-level security template

```sql
CREATE FUNCTION app_org_ids() RETURNS uuid[] LANGUAGE sql STABLE AS
  $$ SELECT coalesce(nullif(current_setting('app.org_ids', true), ''), '{}')::uuid[] $$;
CREATE FUNCTION app_provider_ids() RETURNS uuid[] LANGUAGE sql STABLE AS
  $$ SELECT coalesce(nullif(current_setting('app.provider_ids', true), ''), '{}')::uuid[] $$;

-- (a) "customer" tables (org_id only: organizations, memberships, connections, invitations …)
ALTER TABLE <t> ENABLE ROW LEVEL SECURITY;
CREATE POLICY customer_isolation ON <t> FOR ALL TO ever_ops_app
  USING (org_id = ANY (app_org_ids())) WITH CHECK (org_id = ANY (app_org_ids()));

-- (b) "shared" tables (org_id AND provider_id: engagements and everything under them).
--     A customer member sees its org's rows; a provider member sees its provider's rows; nobody else.
CREATE POLICY shared_isolation ON <t> FOR ALL TO ever_ops_app
  USING (org_id = ANY (app_org_ids()) OR provider_id = ANY (app_provider_ids()))
  WITH CHECK (org_id = ANY (app_org_ids()) OR provider_id = ANY (app_provider_ids()));

-- (c) "provider" tables (provider_id only: provider_members, operator_certifications, payouts …)
CREATE POLICY provider_isolation ON <t> FOR ALL TO ever_ops_app
  USING (provider_id = ANY (app_provider_ids())) WITH CHECK (provider_id = ANY (app_provider_ids()));

-- (d) "catalogue" tables (people, agent_profiles, agent_releases, teams, team_members, ever_now_price_mirror,
--     availability): everyone may read published, moderated, unarchived rows; only the owning provider
--     reads its drafts and writes.
CREATE POLICY catalogue_read ON <t> FOR SELECT TO ever_ops_app
  USING ((publication = 'published' AND moderation = 'approved' AND archived_at IS NULL)
         OR provider_id = ANY (app_provider_ids()));
CREATE POLICY catalogue_write ON <t> FOR INSERT TO ever_ops_app WITH CHECK (provider_id = ANY (app_provider_ids()));
CREATE POLICY catalogue_update ON <t> FOR UPDATE TO ever_ops_app
  USING (provider_id = ANY (app_provider_ids())) WITH CHECK (provider_id = ANY (app_provider_ids()));
```

Applied by migration `…_rls.sql` per the §8 "RLS" column; which policy a table gets is part of its DDL
review. Catalogue tables without `publication`/`moderation` columns (`agent_releases`, `ever_now_price_mirror`,
`availability`, `team_members`) use the (d) shape through their parent (a `SECURITY BARRIER` view joins the
parent's flags). The **provider-side** column-level restrictions that RLS cannot express (a provider sees
its customers' engagements, hours and the mirrored purchase amounts, but never other providers' engagements or
member e-mails beyond the engagement contacts; Ever Ops holds no buyer payment data at all) are enforced by the provider DTOs
(api-spec §1.10). Tables with no tenant key (enums, `catalog_categories`, `technologies`,
`fx_rates`, infrastructure) have no RLS; writes to them are staff-only routes.

---

## 4. Domain tables

### 4.1 Identity and tenancy

Identity: every installation signs people in by the **magic link** (an e-mail sign-in link) and through the OpenID
Connect issuers it lists (`EVER_OPS_OIDC_ISSUERS`, `EVER_OPS_OIDC_ADMIN_ISSUERS`): **Ever ID** (ZITADEL,
`auth.ever.co`) on the hosted service for Ever customers, a self-hosted installation's own provider such as Rauthy.
A user may be, at the same time, a member of customer orgs (`memberships`), a member of providers
(`provider_members`) and Ever Ops staff (`staff_scope_grants`); the three are independent.
**`identities`** is the source of truth for sign-in: one row per (issuer, subject) linked to a user, so a
person can sign in with Ever ID, Rauthy or a magic link and land on the same `users` row (linking by
verified e-mail is **automatic only when the e-mail's domain is verified for the org** —
`organizations.email_domain_verified_at` — otherwise, and on any conflict, staff-confirmed; staff confirmation is not
built, so such a sign-in is refused with `409 identity_link_conflict`). `users.rauthy_sub` / `users.ever_id_sub` are
read-only caches maintained by trigger from `identities` (fast lookups). Self-hosted instances add their own OIDC
issuer as `issuer = 'rauthy'` pointed at their IdP (an entry `rauthy|<issuer url>|<client id>` in
`EVER_OPS_OIDC_ISSUERS`).

```sql
CREATE TABLE users (                                  -- one row per person who signs in to ops-app.ever.co or ops-admin.ever.co
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  rauthy_sub text UNIQUE,                               -- Rauthy subject (cache of identities, maintained by trigger)
  ever_id_sub text UNIQUE,                            -- Ever ID (ZITADEL) subject, federated link; NULL if never used
  email citext NOT NULL UNIQUE,
  display_name text NOT NULL,
  locale locale_code NOT NULL DEFAULT 'en',
  person_id uuid,                                     -- FK added in 4.2: staff users are people
  last_login_at timestamptz, archived_at timestamptz,
  created_at timestamptz NOT NULL DEFAULT now(), updated_at timestamptz NOT NULL DEFAULT now());

CREATE TABLE identities (                             -- one row per (issuer, subject): Ever ID, Rauthy, magic link
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  user_id uuid NOT NULL REFERENCES users(id),
  issuer identity_issuer NOT NULL,                     -- 'rauthy' (a self-hosted instance's OIDC issuer) | 'ever_id' | 'magic_link'
  issuer_url text NOT NULL,                            -- exact iss claim, e.g. 'https://auth.ever.co'; 'magic-link' for the magic link
  subject text NOT NULL,                               -- OIDC sub; for magic_link the lower-cased verified e-mail
  email_at_link citext NOT NULL, email_verified boolean NOT NULL,
  federated_via text,                                  -- 'auth.ever.co' when Ever ID arrives federated through Rauthy; NULL when direct
  is_primary boolean NOT NULL DEFAULT false,           -- the issuer shown in the account page
  linked_at timestamptz NOT NULL DEFAULT now(), linked_by text NOT NULL DEFAULT 'self',   -- 'self' | 'email_match' | 'staff:<uuid>'
  last_used_at timestamptz, revoked_at timestamptz,
  UNIQUE (issuer_url, subject));
CREATE UNIQUE INDEX identities_one_primary ON identities (user_id) WHERE is_primary AND revoked_at IS NULL;
CREATE INDEX identities_user_idx ON identities (user_id) WHERE revoked_at IS NULL;

CREATE TABLE organizations (                          -- customers (demand side); 'internal' = a provider's own dogfooding org
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  slug citext NOT NULL UNIQUE CHECK (slug ~ '^[a-z0-9][a-z0-9-]{1,62}$'),
  name text NOT NULL,
  kind text NOT NULL DEFAULT 'client' CHECK (kind IN ('client','internal')),
  internal_of_provider_id uuid,                       -- FK providers; set only for kind 'internal'
  status text NOT NULL DEFAULT 'active' CHECK (status IN ('pending_claim','active','suspended')),  -- pending_claim: created by an Ever Now order before the buyer signs in
  created_via text NOT NULL DEFAULT 'direct'
    CHECK (created_via IN ('direct','agency_handoff','ever_now_activation','ever_works','staff')),       -- the onboarding door
  ever_now_buyer_handle citext UNIQUE,                -- Ever Now buyer that created it (activation door)
  ever_id_org_id text UNIQUE, rauthy_org_id text UNIQUE, -- identity-provider org links
  website text, email_domain citext,
  everworks_workspace_id text UNIQUE,
  credit_hold boolean NOT NULL DEFAULT false,         -- set from Ever Now (escrow.disputed on a slot) or by a direct provider's hold; blocks resume
  -- org settings (customer app /settings):
  require_mfa boolean NOT NULL DEFAULT false,         -- members must present a TOTP (customers' TOTP is otherwise optional)
  allow_magic_link boolean NOT NULL DEFAULT true,
  invite_domains citext[] NOT NULL DEFAULT '{}',
  email_domain_verified_at timestamptz,               -- DNS-verified email_domain: identity linking by e-mail is automatic only then
  export_age_recipient text,                          -- the customer's age public key, registered at activation: workspace exports are
                                                      --   re-encrypted to it by Ever One; NULL → Ever Ops-held key, 72 h audited link
  archived_at timestamptz,
  created_at timestamptz NOT NULL DEFAULT now(), updated_at timestamptz NOT NULL DEFAULT now(),
  CHECK ((kind = 'internal') = (internal_of_provider_id IS NOT NULL)));

CREATE TABLE providers (                              -- supply-side tenants: agencies that list and operate (e.g. Sample Agency)
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  slug citext NOT NULL UNIQUE CHECK (slug ~ '^[a-z0-9][a-z0-9-]{1,62}$'),   -- 'sample-agency'
  display_name text NOT NULL,                         -- 'Sample Agency' — shown as "operated by Sample Agency"
  legal_name text NOT NULL, country char(2) NOT NULL, vat_id text,
  kind text NOT NULL DEFAULT 'agency' CHECK (kind IN ('agency','internal')),   -- internal = Ever-group agency: catalogue auto-approval only;
                                                                              --   fees are the same for everyone (no special rate)
  status provider_status NOT NULL DEFAULT 'onboarding',
  application_id uuid,                                -- FK provider_applications (§4.13), when created from one
  website_url text NOT NULL,                          -- 'https://sample-agency.example.com' (the "operated by" link)
  site_origins text[] NOT NULL DEFAULT '{}',          -- origins allowed to send handoffs and frame previews ('https://agency.example');
                                                      --   empty for sample-agency (integrates with Ever Now only)
  github_org text,                                    -- where its agent repos live ('sample-agency'); repos never move into Ever Ops
  logo_media_id uuid, logo_dark_media_id uuid,        -- FK media_assets (§4.11)
  support_email citext NOT NULL, billing_email citext NOT NULL,
  ever_now_workspace_ref text UNIQUE,                 -- the provider's Ever Now SELLER WORKSPACE (one login owning many single-handle
                                                      --   accounts); each profile's account is an ever_now_profile_links row
  ever_now_credentials_ref text,                      -- OpenBao path of the workspace API key Ever Ops uses on the provider's behalf (self-host:
                                                      --   the instance's own workspace credentials); never the key itself
  ever_now_webhook_id text,                           -- the ONE workspace endpoint ops-hooks.ever.co/v1/webhooks/ever-now/{workspace_id}
  ever_now_webhook_secret_ref text,                   -- reference to its signing secret in the secret store (never the DB)
  operator_totp_required boolean NOT NULL DEFAULT true,   -- TOTP for operators per provider policy (always for owner/admin/billing)
  ever_now_payee text NOT NULL DEFAULT 'ever_ops'
    CHECK (ever_now_payee IN ('ever_ops','workspace_owner')),   -- who Ever Now pays: Ever Ops as seller of record (hosted) or the
                                                              --   self-hosted instance's workspace owner
  onboarding_source text NOT NULL DEFAULT 'application'
    CHECK (onboarding_source IN ('application','staff_invite','seed','self_host')),
  integrates_via text NOT NULL DEFAULT 'ever_now_and_direct'
    CHECK (integrates_via IN ('ever_now_only','direct_only','ever_now_and_direct')),
    -- sample-agency = 'ever_now_only': its site never calls the listing/hand-off API;
    -- other agencies may integrate directly
  everworks_publisher_id text UNIQUE,
  -- integrations: provider_integrations (§4.13), e.g. the Gauzy connector for direct engagements (off by default)
  handoff_key_ref text,                               -- OpenBao path of the HMAC key that signs its site's handoff links
  agreement_version text, agreement_accepted_at timestamptz, agreement_accepted_by uuid,   -- provider agreement
  tr jsonb NOT NULL,                                  -- {en:{tagline, about}} for "operated by" cards
  onboarded_at timestamptz, suspended_at timestamptz, suspension_reason text,
  archived_at timestamptz,
  created_at timestamptz NOT NULL DEFAULT now(), updated_at timestamptz NOT NULL DEFAULT now());
ALTER TABLE organizations ADD CONSTRAINT organizations_internal_provider_fk
  FOREIGN KEY (internal_of_provider_id) REFERENCES providers(id);

CREATE TABLE provider_members (                       -- provider staff; a user may hold several roles in one provider
  provider_id uuid NOT NULL REFERENCES providers(id),
  user_id uuid NOT NULL REFERENCES users(id),
  role provider_role NOT NULL,                        -- → provider.* scopes by the fixed table in api-spec §1.3.2
  person_id uuid,                                     -- FK people (4.2): the catalogue person this member is (operators)
  supervised boolean NOT NULL DEFAULT false,          -- operators in training: every client-facing approval held for a certified co-sign
                                                      --   (console §3.6) — a flag, not a fifth role
  invited_by uuid REFERENCES users(id),
  archived_at timestamptz,
  created_at timestamptz NOT NULL DEFAULT now(), updated_at timestamptz NOT NULL DEFAULT now(),
  PRIMARY KEY (provider_id, user_id, role));
CREATE INDEX provider_members_user_idx ON provider_members (user_id) WHERE archived_at IS NULL;
-- deferred constraint trigger provider_members_owner_guard(): at least one live provider_owner per active provider

CREATE TABLE provider_invitations (
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  provider_id uuid NOT NULL REFERENCES providers(id),
  email citext NOT NULL, role provider_role NOT NULL,
  token_sha256 bytea NOT NULL UNIQUE, expires_at timestamptz NOT NULL,
  accepted_at timestamptz, invited_by uuid NOT NULL REFERENCES users(id),
  created_at timestamptz NOT NULL DEFAULT now());

CREATE TABLE memberships (
  org_id uuid NOT NULL REFERENCES organizations(id),
  user_id uuid NOT NULL REFERENCES users(id),
  role role NOT NULL,
  invited_by uuid REFERENCES users(id),
  archived_at timestamptz,
  created_at timestamptz NOT NULL DEFAULT now(), updated_at timestamptz NOT NULL DEFAULT now(),
  PRIMARY KEY (org_id, user_id));
CREATE INDEX memberships_user_idx ON memberships (user_id) WHERE archived_at IS NULL;
-- at least one live owner per client org: deferred constraint trigger memberships_owner_guard()

CREATE TABLE invitations (
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  org_id uuid NOT NULL REFERENCES organizations(id),
  email citext NOT NULL, role role NOT NULL CHECK (role <> 'staff'),
  token_sha256 bytea NOT NULL UNIQUE, expires_at timestamptz NOT NULL,
  accepted_at timestamptz, invited_by uuid NOT NULL REFERENCES users(id),
  created_at timestamptz NOT NULL DEFAULT now());

CREATE TABLE auth_sessions (                          -- Ever Now `session`, adapted (per origin)
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  user_id uuid NOT NULL REFERENCES users(id),
  token_sha256 bytea NOT NULL UNIQUE,
  origin text NOT NULL CHECK (origin IN ('web','admin')),   -- ops-app.ever.co (customer + provider + console) | ops-admin.ever.co (staff)
  issuer text NOT NULL CHECK (issuer IN ('rauthy','ever_id','magic_link')),   -- = identities.issuer of identity_id
  identity_id uuid REFERENCES identities(id),          -- the identity that signed in
  amr text[] NOT NULL DEFAULT '{}', auth_time timestamptz NOT NULL,
  factor_presented_at timestamptz,                     -- local TOTP presented on this session (staff; provider roles)
  created_at timestamptz NOT NULL DEFAULT now(), expires_at timestamptz NOT NULL,
  last_seen_at timestamptz, revoked_at timestamptz, user_agent text, ip inet);
CREATE INDEX auth_sessions_user_idx ON auth_sessions (user_id) WHERE revoked_at IS NULL;

CREATE TABLE login_tokens (                           -- Ever Now `login_token` (magic-link fallback)
  token_sha256 bytea PRIMARY KEY, email citext NOT NULL,
  created_at timestamptz NOT NULL DEFAULT now(), expires_at timestamptz NOT NULL, used_at timestamptz);

CREATE TABLE api_keys (                               -- Ever Now 20260905180000_operator_api_keys.sql; customer- OR provider-scoped
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  org_id uuid REFERENCES organizations(id),            -- customer key: 'ops_live_' / 'ops_test_'
  provider_id uuid REFERENCES providers(id),           -- provider key: 'ops_prov_' (catalogue/release automation, agency-site handoffs)
  created_by uuid NOT NULL REFERENCES users(id),
  name text NOT NULL, prefix text NOT NULL,            -- prefix + 8 chars, shown in UI
  key_sha256 bytea NOT NULL UNIQUE,
  scopes text[] NOT NULL CHECK (cardinality(scopes) > 0),   -- client key scopes or provider.* scopes (api-spec §1.3.2–§1.3.3)
  allowed_ips cidr[],
  last_used_at timestamptz, expires_at timestamptz, revoked_at timestamptz,
  created_at timestamptz NOT NULL DEFAULT now(),
  CHECK (num_nonnulls(org_id, provider_id) = 1
         OR (num_nonnulls(org_id, provider_id) = 0 AND prefix LIKE 'ops\_staff\_%')));
-- staff keys ('ops_staff_') have neither key; created_by is the staff owner and their scopes ⊆ that owner's live grants

CREATE TABLE staff_scope_grants (                     -- Ever account_scope; Ever Ops staff only; closed vocabulary in crates/auth/src/scopes.rs
  user_id uuid NOT NULL REFERENCES users(id),
  scope text NOT NULL CHECK (scope IN (                -- api-spec §1.3.1
    'platform.providers.read','platform.providers.write','platform.catalog.write','platform.catalog.moderate',
    'platform.engagements.write','platform.engagements.suspend','platform.clients.read','platform.clients.write',
    'platform.clients.support_view','platform.billing.read','platform.billing.adjust','platform.billing.refund',
    'platform.payouts.run','platform.operators.manage','platform.provisioning.run','platform.provisioning.destroy',
    'platform.console.operate','platform.instances.attach','platform.incidents.manage','platform.sync.run',
    'platform.queue.manage','platform.import.run','platform.legal.publish','platform.settings.write',
    'platform.flags.write','platform.reports.read','platform.audit.read','platform.scope.grant',
    'platform.read_all','platform.kill_switch','platform.act_on_behalf')),   -- 31 scopes incl. the console's three
  granted_by uuid NOT NULL REFERENCES users(id),
  reason text NOT NULL,
  granted_at timestamptz NOT NULL DEFAULT now(), revoked_at timestamptz, revoked_by uuid REFERENCES users(id),
  PRIMARY KEY (user_id, scope, granted_at));
CREATE UNIQUE INDEX staff_scope_live_key ON staff_scope_grants (user_id, scope) WHERE revoked_at IS NULL;
-- provider.* scopes are never granted here: they derive from provider_members.role (api-spec §1.3.2)

CREATE TABLE user_totp (                              -- Ever account_totp: XChaCha20-Poly1305 seed under EVER_OPS_TOTP_KEY;
  user_id uuid PRIMARY KEY REFERENCES users(id),      --   required for staff and provider_owner/admin/billing, operators per provider policy,
                                                      --   optional for customers
  seed_ciphertext bytea NOT NULL, nonce bytea NOT NULL,
  last_accepted_step bigint, enrolled_at timestamptz NOT NULL DEFAULT now());
CREATE TABLE user_recovery_codes (
  user_id uuid NOT NULL REFERENCES users(id), code_sha256 bytea NOT NULL,
  used_at timestamptz, PRIMARY KEY (user_id, code_sha256));

CREATE TABLE billing_profiles (                       -- the org's billing day/week and statement recipients only (billing spec
  org_id uuid PRIMARY KEY REFERENCES organizations(id),  --   A10, §10.4) — no payment data: the buyer's legal name, address, VAT id and payment
  statement_name text NOT NULL,                        --   methods are held by Ever Now's checkout
  statement_emails citext[] NOT NULL DEFAULT '{}',
  billing_tz text NOT NULL DEFAULT 'UTC',               -- whole-hour IANA zone, validated in app; defines billing day and week
  billing_tz_pending text, billing_tz_effective_at timestamptz,
  created_at timestamptz NOT NULL DEFAULT now(), updated_at timestamptz NOT NULL DEFAULT now());
```

### 4.2 Catalogue: people, agents, teams, releases, rates, availability

Every catalogue row belongs to **one provider** (`provider_id NOT NULL`) and goes through Ever Ops staff
**moderation** before it is visible outside its provider (`moderation = 'approved'`; providers marked
`kind = 'internal'` may be auto-approved, setting). Slugs of people, agents and teams are **globally
unique** because they map to the shared Ever Now handle space (`now.ever.co/@<slug>`).
Every `tr`-bearing catalogue table also carries the revision and per-locale publishing columns of
§4.11 (`published_rev`, `draft_rev`, `publish_at`, `unpublished_at`, `legacy_hidden`, `needs_fixes`,
`published_locales`, `machine_translated`); they are not repeated below.

```sql
CREATE TABLE people (                                 -- humans of a provider: operators, engineers, team leads
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  provider_id uuid NOT NULL REFERENCES providers(id),
  slug citext NOT NULL UNIQUE,                         -- 'rhea-s'
  first_name text NOT NULL, last_name text NOT NULL,
  display_name text NOT NULL,                          -- 'Rhea S.'
  kind person_kind NOT NULL,
  human_role human_role,                               -- sellable role (NULL = not sold)
  country text,
  photo_path text,                                     -- legacy path kept from the import ('/assets/pages/about-us/Ada_AI_DARK.png')
  photo_media_id uuid,                                 -- FK media_assets (4.11)
  social_links jsonb NOT NULL DEFAULT '[]'::jsonb,      -- [{kind:'linkedin'|'github'|'upwork'|'ever', url}]
  upwork_url text, ever_now_url text,
  email citext UNIQUE,                                 -- work e-mail (for Sample Agency: maps to its Gauzy employee)
  is_operator boolean NOT NULL DEFAULT false,          -- true ⇒ a live provider_members row with role 'operator' (trigger)
  sold_alone_in_ops boolean NOT NULL DEFAULT true,       -- the person may have a human engagement of their own in Ever Ops (operations only:
                                                       --   time logs, no machines, no money in Ever Ops). Default TRUE: humans keep their
                                                       --   Upwork links ("Hire Us on Upwork") AND get an Ever Now human profile
  publication publication_state NOT NULL DEFAULT 'draft',
  moderation moderation_state NOT NULL DEFAULT 'pending',
  position_order int NOT NULL DEFAULT 0,
  tr jsonb NOT NULL,                                   -- {en:{title, skills_line, bio, position_label}}
  legacy_strapi_document_id text UNIQUE,
  archived_at timestamptz,
  created_at timestamptz NOT NULL DEFAULT now(), updated_at timestamptz NOT NULL DEFAULT now());
ALTER TABLE users ADD CONSTRAINT users_person_fk FOREIGN KEY (person_id) REFERENCES people(id);
ALTER TABLE provider_members ADD CONSTRAINT provider_members_person_fk FOREIGN KEY (person_id) REFERENCES people(id);
CREATE INDEX people_public_idx ON people (provider_id, publication, position_order) WHERE archived_at IS NULL;

CREATE TABLE catalog_categories (                     -- filter facets on listing sites and Ever Now; platform-wide, staff-curated
  slug citext PRIMARY KEY, kind text NOT NULL CHECK (kind IN ('agent','human','team')),
  position_order int NOT NULL DEFAULT 0, tr jsonb NOT NULL);

CREATE TABLE agent_profiles (
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  provider_id uuid NOT NULL REFERENCES providers(id),
  slug citext NOT NULL UNIQUE CHECK (slug ~ '^[a-z0-9-]+$'),   -- 'jolt-crane'
  name text NOT NULL,                                  -- 'Jolt Crane'
  tier tier NOT NULL,
  category_slug citext REFERENCES catalog_categories(slug),
  repo_full_name text NOT NULL UNIQUE,                 -- in the provider's GitHub org: 'sample-agency/agent-jolt-crane'
  repo_public boolean NOT NULL DEFAULT false,
  avatar_path text NOT NULL,                           -- legacy path ('/assets/pages/about-us/agents/jolt-crane.png')
  avatar_dark_path text,
  avatar_media_id uuid, avatar_dark_media_id uuid,     -- FK media_assets (4.11); light/dark pair required to publish
  featured boolean NOT NULL DEFAULT false,
  listed boolean NOT NULL DEFAULT true,                -- agent.toml [agent].listed
  trial_minutes int NOT NULL DEFAULT 240 CHECK (trial_minutes BETWEEN 0 AND 240),   -- mirrored from the Ever Now trial slot (every tier)
  min_block_hours int NOT NULL DEFAULT 4,              -- mirrored from the Ever Now listing (display only; Ever Now sells the blocks)
  max_instances int CHECK (max_instances IS NULL OR max_instances >= 0),   -- provider capacity cap (catalogue spec §1)
  default_operator_person_id uuid REFERENCES people(id),   -- must be the same provider (trigger); NULL allowed only when NOT managed
  managed boolean NOT NULL DEFAULT true,               -- managed = human-operated (operator, needs-a-look) — shown in every UI as an
                                                       --   **"operated agent"**, badge **Operated**, unit "operated agent-hour"
                                                       --   (`managed` is the technical flag); false = fully automated
                                                       --   (badge **Automated**), no operator, gated actions per the engagement's gate
                                                       --   mode (buyer_approves by default), starts instantly
  automated boolean GENERATED ALWAYS AS (NOT managed) STORED,   -- the Automated badge flag (pushed to Ever Now)
  unmanaged_accepted_by uuid REFERENCES users(id), unmanaged_accepted_at timestamptz,   -- provider admin's explicit acceptance of
                                                       --   responsibility (shown with the consequences in the portal); required when NOT managed
  runtimes_supported text[] NOT NULL, runtime_default text NOT NULL,   -- Ever One runtime adapters (agent.toml [runtime])
  current_release_id uuid,                             -- FK below
  tech_list text NOT NULL,                             -- verbatim contractor skills line
  skills text[] NOT NULL DEFAULT '{}',                 -- track record: skills; experience_summary is localised in tr.<l>.experience_summary
  track_record jsonb NOT NULL DEFAULT '[]'::jsonb,      -- [{project, role, operator_person_id, outcome, from, to?, public}] — past projects the
                                                       --   agent did with its operators; pushed to the Ever Now profile (track_record[])
  publication publication_state NOT NULL DEFAULT 'draft',
  moderation moderation_state NOT NULL DEFAULT 'pending',
  position_order int NOT NULL DEFAULT 0,
  tr jsonb NOT NULL,                                   -- {en:{title, bio, good_at[3], card_blurb, experience_summary}}
  derived_from_person_id uuid REFERENCES people(id),   -- the contractor whose specialization it keeps
  archived_at timestamptz,
  created_at timestamptz NOT NULL DEFAULT now(), updated_at timestamptz NOT NULL DEFAULT now());
CREATE INDEX agent_profiles_public_idx ON agent_profiles (provider_id, publication, featured DESC, position_order)
  WHERE listed AND archived_at IS NULL;
ALTER TABLE agent_profiles ADD CONSTRAINT agent_profiles_runtimes_known CHECK (
  runtimes_supported <@ ARRAY['claude-code','codex','openclaw','openhands','ever-zero']::text[]
  AND runtime_default = ANY (runtimes_supported));
  -- all four runtimes; 'ever-zero' is reserved: accepted by the check, refused at publish until
  -- the registry marks the Ever Zero adapter available (agent-repo spec V5a)
ALTER TABLE agent_profiles ADD CONSTRAINT agent_profiles_managed_shape CHECK (
  managed OR (unmanaged_accepted_by IS NOT NULL AND unmanaged_accepted_at IS NOT NULL));

CREATE TABLE agent_releases (
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  agent_profile_id uuid NOT NULL REFERENCES agent_profiles(id),
  provider_id uuid NOT NULL REFERENCES providers(id),  -- denormalised = the profile's provider (trigger), for RLS
  version text NOT NULL CHECK (version ~ '^\d+\.\d+\.\d+$'),
  git_tag text NOT NULL, git_sha char(40) NOT NULL,
  manifest jsonb NOT NULL,                             -- parsed agent.toml
  eval_report jsonb NOT NULL,                          -- pass/fail per eval, runtime, image
  changelog_md text NOT NULL,
  base_image text NOT NULL,                            -- Ever One image 'ever-agent-base-2026.10'
  status text NOT NULL DEFAULT 'available' CHECK (status IN ('available','deprecated','blocked')),
  released_at timestamptz NOT NULL DEFAULT now(),
  UNIQUE (agent_profile_id, version));
ALTER TABLE agent_profiles ADD CONSTRAINT agent_profiles_release_fk
  FOREIGN KEY (current_release_id) REFERENCES agent_releases(id);

CREATE TABLE teams (                                  -- teams-spec §1: humans + agents of ONE provider, sold as one unit
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  provider_id uuid NOT NULL REFERENCES providers(id),
  slug citext NOT NULL UNIQUE CHECK (slug ~ '^[a-z0-9-]+$'),   -- 'jigsaw-squad' → now.ever.co/@jigsaw-squad
  name text NOT NULL,                                  -- 'Jigsaw Squad'
  category_slug citext REFERENCES catalog_categories(slug),
  lead_operator_person_id uuid NOT NULL REFERENCES people(id),   -- accountable human (plan, quality, daily report); NOT required to be
                                                                 --   certified for every member: each managed agent has its own operator
  billing_mode team_billing_mode NOT NULL DEFAULT 'team_rate',   -- an Ever Now LISTING ATTRIBUTE, mirrored here read-only for metering
                                                                 --   (written by the Ever Now sync; the "List on Ever Now" wizard may propose it)
  team_hourly_minor bigint CHECK (team_hourly_minor IS NULL OR team_hourly_minor > 0),
    -- "team_hourly_usd" in the API: the team rate when billing_mode = 'team_rate', MIRRORED from Ever Now; any value, NO floor.
    -- Kept equal to the newest ever_now_price_mirror row of the team by trigger price_mirror_sync_team(), from the next billing day
    -- (billing spec §7.1); NULL until mirrored
  min_block_hours int NOT NULL DEFAULT 4,              -- mirrored from the Ever Now listing (display only)
  trial_minutes int NOT NULL DEFAULT 0 CHECK (trial_minutes BETWEEN 0 AND 240),   -- mirrored from the Ever Now trial slot (240-minute team pool)
  concurrency int NOT NULL DEFAULT 1 CHECK (concurrency >= 1),   -- customers at once; operational, pushed to the Ever Now profile
  listed boolean NOT NULL DEFAULT true,
  featured boolean NOT NULL DEFAULT false,
  avatar_media_id uuid, avatar_dark_media_id uuid,     -- team badge art (FK media_assets)
  publication publication_state NOT NULL DEFAULT 'draft',
  moderation moderation_state NOT NULL DEFAULT 'pending',
  position_order int NOT NULL DEFAULT 0,
  tr jsonb NOT NULL,                                   -- {en:{tagline, description, what_we_do[]}}
  archived_at timestamptz,
  created_at timestamptz NOT NULL DEFAULT now(), updated_at timestamptz NOT NULL DEFAULT now());
CREATE INDEX teams_public_idx ON teams (provider_id, publication, featured DESC, position_order)
  WHERE listed AND archived_at IS NULL;
-- no CHECK on the rate: it is Ever Now's and may be NULL until mirrored; metering a team_rate engagement refuses to
--  start until the mirror has team_hourly_minor — the price itself is never needed to meter, only to label

CREATE TABLE team_members (
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(),       -- referenced by agent_instances.team_member_ref
  team_id uuid NOT NULL REFERENCES teams(id),
  provider_id uuid NOT NULL REFERENCES providers(id),  -- = the team's and the member's provider (trigger)
  member_kind team_member_kind NOT NULL,
  person_id uuid REFERENCES people(id),
  agent_profile_id uuid REFERENCES agent_profiles(id),
  role team_member_role NOT NULL,
  instances int NOT NULL DEFAULT 1 CHECK (instances >= 0),         -- agents: instances provisioned per engagement
  managed boolean,                                     -- agents only: copied from agent_profiles.managed on insert, may differ per
                                                       --   team slot with the provider's acceptance; NULL for humans
  operator_person_id uuid REFERENCES people(id),       -- "operator_ref": the certified operator who drives this managed agent (any provider
                                                       --   operator, not necessarily the lead; one human may drive many agents); NULL when unmanaged
  hourly_rate_minor bigint CHECK (hourly_rate_minor IS NULL OR hourly_rate_minor > 0),
    -- "hourly_rate" in the API: this member's rate for billing_mode 'per_member', MIRRORED from the Ever Now team listing
    --   (ever_now_price_mirror.member_rates) by the same trigger; values each member's day line (billing spec §4A)
  unmanaged_accepted_by uuid REFERENCES users(id), unmanaged_accepted_at timestamptz,
  hours_share_pct int CHECK (hours_share_pct BETWEEN 0 AND 100),  -- humans, optional
  team_only boolean NOT NULL DEFAULT false,            -- this member may not be sold alone while in this team
  position_order int NOT NULL DEFAULT 0,
  active_during tstzrange NOT NULL DEFAULT tstzrange(now(), NULL),   -- member replacement keeps history (teams-spec §4)
  CHECK ((member_kind = 'human') = (person_id IS NOT NULL)),
  CHECK ((member_kind = 'agent') = (agent_profile_id IS NOT NULL)),
  CHECK (member_kind = 'agent' OR instances = 0 OR instances = 1),
  CHECK ((member_kind = 'agent') = (managed IS NOT NULL)),
  CHECK (member_kind = 'agent' OR operator_person_id IS NULL),
  CHECK (managed IS NOT TRUE OR operator_person_id IS NOT NULL),          -- managed ⇒ an operator
  CHECK (managed IS NOT FALSE OR (operator_person_id IS NULL AND unmanaged_accepted_at IS NOT NULL)));   -- unmanaged ⇒ none, accepted
CREATE INDEX team_members_team_idx ON team_members (team_id, position_order);
CREATE INDEX team_members_operator_idx ON team_members (operator_person_id) WHERE operator_person_id IS NOT NULL;
-- composition guard teams_publishable() (checked before "List on Ever Now", not on every write): exactly one human with
-- role 'lead' (= lead_operator_person_id); ≥ 1 member (mixed teams in any combination — humans, operated agents,
-- automated agents); every agent member has an 'available' current release; every **operated** agent
-- member's operator_person_id holds a live operator_certifications row for that agent (certification is per
-- agent, not per team); every **automated** member has the provider's acceptance. Rates for the billing mode are
-- validated by Ever Now, not here. **No price floor**.

CREATE TABLE profile_technologies (                   -- chips on cards, ordered
  subject_kind text NOT NULL CHECK (subject_kind IN ('agent','person','team')),
  subject_id uuid NOT NULL,
  technology_id uuid NOT NULL,                         -- FK technologies (4.11)
  position_order int NOT NULL DEFAULT 0,
  PRIMARY KEY (subject_kind, subject_id, technology_id));

CREATE TABLE ever_now_price_mirror (                  -- a read-only MIRROR of the Ever Now
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(),      --   listing, one row per version of a linked profile's listing (billing spec §7.1)
  profile_link_id uuid NOT NULL,                       -- FK ever_now_profile_links (below)
  provider_id uuid NOT NULL REFERENCES providers(id),
  subject_kind subject_kind NOT NULL CHECK (subject_kind IN ('agent_profile','person','team')),
  subject_ref uuid NOT NULL,                           -- the Ever Ops agent profile / person / team linked to the Ever Now profile
  hourly_minor bigint CHECK (hourly_minor IS NULL OR (hourly_minor > 0 AND hourly_minor % 100 = 0)),   -- listed per HOUR, whole dollars (A2)
  team_billing_mode team_billing_mode,                 -- teams: the mode as listed (mirrored into teams.billing_mode)
  team_hourly_minor bigint,                            -- teams billed as a team: the team rate (any value, no floor)
  member_rates jsonb NOT NULL DEFAULT '{}'::jsonb,      -- teams billed per member: {<team_member_id>: hourly_minor}
  block_offers jsonb NOT NULL DEFAULT '[]'::jsonb,      -- [{hours, discount_bps}] as the provider set them in Ever Now (Sample Agency 0 %)
  trial_slot jsonb,                                    -- {minutes ≤ 240, verification_fee_minor (900), enabled}
  next_slot_at timestamptz,                            -- as Ever Now shows it (pushed from operator_slots)
  currency char(3) NOT NULL DEFAULT 'USD',
  source_version text NOT NULL,                        -- Ever Now's listing revision
  read_at timestamptz NOT NULL,                        -- older than PRICE_MIRROR_MAX_AGE → shown as "price as of <date>"
  UNIQUE (profile_link_id, source_version));
CREATE INDEX ever_now_price_mirror_current ON ever_now_price_mirror (subject_kind, subject_ref, read_at DESC);
CREATE TRIGGER ever_now_price_mirror_append_only BEFORE UPDATE OR DELETE ON ever_now_price_mirror
  FOR EACH ROW EXECUTE FUNCTION refuse_mutation();
-- Written ONLY by the Ever Now sync (listing.updated webhook, nightly listing pull). Ever Ops never writes a price of its
-- own: the provider edits prices, discounts and deals in Ever Now's seller console, or proposes them in the "List on Ever Now"
-- wizard, which pushes them through the seller-workspace API on the provider's behalf — the echo writes a new row here.

CREATE TABLE availability (                           -- capacity rules; the derived availability / next slot is pushed to Ever Now
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  provider_id uuid NOT NULL REFERENCES providers(id),
  subject_kind text NOT NULL CHECK (subject_kind IN ('agent','person','team')),
  subject_id uuid NOT NULL,
  available_from timestamptz NOT NULL, available_until timestamptz,
  hours_per_week int CHECK (hours_per_week BETWEEN 0 AND 168),
  max_concurrent_instances int CHECK (max_concurrent_instances >= 0),   -- agents: capacity by operator ratio
  note text,
  created_at timestamptz NOT NULL DEFAULT now(), updated_at timestamptz NOT NULL DEFAULT now());
CREATE INDEX availability_subject_idx ON availability (subject_kind, subject_id, available_from);

CREATE TABLE operator_slots (                         -- operators' and leads' slot calendars (console §8.4)
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  provider_id uuid NOT NULL REFERENCES providers(id),
  person_id uuid NOT NULL REFERENCES people(id),       -- an operator or team lead of this provider (trigger)
  slot tstzrange NOT NULL,                             -- [start, end) in UTC; generated from working hours + manual edits
  capacity_points int NOT NULL DEFAULT 8 CHECK (capacity_points >= 0),   -- load points free in this slot (console §8.1)
  state text NOT NULL DEFAULT 'open' CHECK (state IN ('open','held','booked','blocked')),
  source text NOT NULL DEFAULT 'calendar' CHECK (source IN ('calendar','manual','leave')),
  created_at timestamptz NOT NULL DEFAULT now(), updated_at timestamptz NOT NULL DEFAULT now(),
  EXCLUDE USING gist (person_id WITH =, slot WITH &&));
CREATE INDEX operator_slots_free_idx ON operator_slots (provider_id, lower(slot)) WHERE state = 'open';
-- next free slot of an operated agent = earliest 'open' slot of a person with a live operator_certifications row for it and
-- room under the load limit; of a team = earliest common open slot of its lead and all its operators, capped by concurrency;
-- automated agents have no slot (instant). The result is pushed to the Ever Now listing (ever_now.listing_push).

CREATE TABLE operator_certifications (                -- provider-managed; operator and agent of the same provider (trigger)
  provider_id uuid NOT NULL REFERENCES providers(id),
  person_id uuid NOT NULL REFERENCES people(id),
  agent_profile_id uuid NOT NULL REFERENCES agent_profiles(id),
  certified_at timestamptz NOT NULL, certified_by uuid NOT NULL REFERENCES users(id),   -- a provider member (provider.operators.manage) or Ever Ops staff
  evidence jsonb NOT NULL,                             -- {evals_run, supervised_engagement_id}
  revoked_at timestamptz,
  PRIMARY KEY (person_id, agent_profile_id));

CREATE TABLE catalog_sync (                           -- push/pull state per target: Ever Now listing push, Ever Works (§11 item 23)
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  provider_id uuid NOT NULL REFERENCES providers(id),
  subject_kind text NOT NULL CHECK (subject_kind IN ('agent','person','team')),
  subject_id uuid NOT NULL,
  target text NOT NULL CHECK (target IN ('ever','ever_works')),   -- publication channels (A5; 'provider_site' needs no sync row)
  ever_now_profile_link_id uuid,                       -- target 'ever': the profile link it pushes through (FK below)
  external_id text, external_url text,
  payload_hash bytea, last_synced_at timestamptz,
  status text NOT NULL DEFAULT 'pending' CHECK (status IN ('pending','synced','error','disabled')),
  last_error text,
  UNIQUE (subject_kind, subject_id, target));

CREATE TABLE ever_now_profile_links (                 -- one Ever Now account (= one handle) per agent,
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(),      --   team or human, inside the provider's SELLER WORKSPACE, created by "List on Ever Now"
  provider_id uuid NOT NULL REFERENCES providers(id),
  subject_kind text NOT NULL CHECK (subject_kind IN ('agent','person','team')),
  subject_id uuid NOT NULL,                            -- agent_profiles / people / teams id
  workspace_ref text NOT NULL,                         -- = providers.ever_now_workspace_ref at creation (denormalised for the webhook router)
  ever_now_account_ref text UNIQUE,                    -- Ever Now's account id, set when creation succeeds
  handle citext NOT NULL UNIQUE,                       -- = the subject's slug (shared handle space); '<slug>-<provider-slug>' only on a
                                                       --   collision, or a handle the provider sets at creation (a human profile: 'ever';
                                                       --   Sample Agency's provider page / workspace: 'sample-agency');
                                                       --   follows a rename on Ever Now of the same account (catalogue spec §4)
  profile_url text,                                    -- as Ever Now serves it (now.ever.co/@<handle>)
  kind text NOT NULL CHECK (kind IN ('agent','team','human')),
  badges text[] NOT NULL DEFAULT '{}'
    CHECK (badges <@ ARRAY['agent','operated','automated','team','human']::text[]),   -- Agent / Operated (the mark is the small label "Ops",
                                                                              --   labelled "Operated") / Automated / Team / Human
  member_refs jsonb NOT NULL DEFAULT '[]'::jsonb,       -- teams: [{handle, kind, badge}] as pushed
  payout_destination text NOT NULL DEFAULT 'ever_ops'
    CHECK (payout_destination IN ('ever_ops','workspace_owner')),   -- hosted: Ever Ops as seller of record; self-hosted: the instance's
                                                                  --   workspace owner
  listing_mirror jsonb NOT NULL DEFAULT '{}'::jsonb,    -- last mirrored listing attributes: {price, unit, block_discounts[], billing_mode,
                                                      --   member_rates{}, availability, next_slot_at, trial_slot{hours, fee_minor}} — display only
  -- the webhook is per WORKSPACE, not per link: providers.ever_now_webhook_id / _secret_ref
  sync_state text NOT NULL DEFAULT 'requested'
    CHECK (sync_state IN ('requested','creating','active','paused','suspended','error','closed')),
  last_pushed_at timestamptz, last_mirrored_at timestamptz, last_error text,
  created_by_job text,                                 -- ops_job id of ever_now.listing_push (api-spec §5A.2a)
  archived_at timestamptz,
  created_at timestamptz NOT NULL DEFAULT now(), updated_at timestamptz NOT NULL DEFAULT now(),
  UNIQUE (subject_kind, subject_id));
CREATE INDEX ever_now_profile_links_provider_idx ON ever_now_profile_links (provider_id, sync_state);
ALTER TABLE catalog_sync ADD CONSTRAINT catalog_sync_ever_now_profile_link_fk
  FOREIGN KEY (ever_now_profile_link_id) REFERENCES ever_now_profile_links(id);
ALTER TABLE ever_now_price_mirror ADD CONSTRAINT ever_now_price_mirror_link_fk
  FOREIGN KEY (profile_link_id) REFERENCES ever_now_profile_links(id);
-- the workspace API key lives at providers.ever_now_credentials_ref (one per workspace, not per account); a link is never
-- deleted: closing a profile pauses/closes the account (rows are never removed)
```

### 4.3 Commercial: leads, engagements

```sql
-- Agency-site hand-offs (source 'agency_site', handoff kinds 'agency_handoff' / 'trial_lead') serve agencies that
-- integrate with Ever Ops directly (hosted or self-hosted) — operations only, no money in Ever Ops. **sample-agency.example.com never produces
-- them** (Sample Agency integrates with Ever Now only); Sample Agency's trials arrive as paid Ever Now trial slots (`time.slot_won` with sale_type 'trial') or, while Ever Now has no trial slots, as leads Sample Agency enters itself as a provider (source 'ever_ops_direct', provider
-- 'sample-agency'; Sample Agency charges the $9 itself and keeps it).
CREATE TABLE leads (                                  -- trial requests and hand-offs that reach Ever Ops (an agency's general
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(),      --   contact-form leads stay in the agency's own site/CRM)
  provider_id uuid REFERENCES providers(id),           -- the provider whose site / listing produced it; NULL = Ever Ops direct, unassigned
  source text NOT NULL CHECK (source IN ('trial_form','contact_form','diagnosis_call','ever_now','ever_works','upwork','referral',
                                         'agency_site','ever_ops_direct')),
  source_site text,                                    -- origin of the agency site that sent it ('https://agency.example'; never sample-agency.example.com)
  name text NOT NULL, email citext NOT NULL, company text, website text,
  company_key citext,                                  -- registrable domain (billing spec §9.2)
  wants text NOT NULL CHECK (wants IN ('agents','humans','both','team')),   -- 'humans' → a human engagement
  description text, repo_urls text[] NOT NULL DEFAULT '{}',
  chat_tool text, tracker text, budget_range text,
  desired_agent_profile_id uuid REFERENCES agent_profiles(id),
  desired_team_id uuid REFERENCES teams(id),
  org_id uuid REFERENCES organizations(id),            -- set on conversion
  status text NOT NULL DEFAULT 'new' CHECK (status IN ('new','contacted','diagnosis_booked','plan_sent','won','lost','spam')),
  consent jsonb NOT NULL,                              -- {terms_version, privacy_version, marketing:boolean}
  email_verified_at timestamptz,                       -- no captcha in Ever Ops — honeypot + rate limits + e-mail verification
  utm jsonb, ip inet,
  anonymised_at timestamptz,                           -- applicant PII (name, e-mail, company, ip) overwritten 12 months after the lead
                                                       --   closed (won/lost/spam) or on request; row and status history kept
  created_at timestamptz NOT NULL DEFAULT now(), updated_at timestamptz NOT NULL DEFAULT now());
CREATE INDEX leads_status_idx ON leads (status, created_at DESC);
CREATE INDEX leads_company_key_idx ON leads (company_key);
CREATE INDEX leads_provider_idx ON leads (provider_id, status, created_at DESC);

CREATE TABLE handoff_tokens (                         -- the three onboarding doors + agency-site trial leads
  token_sha256 bytea PRIMARY KEY,                      -- 256-bit token, only the hash is stored
  kind handoff_kind NOT NULL,
    -- agency_handoff  : "Try / Hire with Ever Ops" from an agency site → ops-app.ever.co/start/<token>
    -- ever_now_activation : Ever Now purchase of an Ever Ops profile → ops-app.ever.co/activate/<token> (e-mailed / relayed to the buyer)
    -- everworks_link  : enabling a provider's agent/team inside Ever Works → ops-app.ever.co/everworks/<token>
    -- trial_lead      : a trial form submitted on an agency site → ops-app.ever.co/trial?lead=<token>
  provider_id uuid NOT NULL REFERENCES providers(id),
  intent text NOT NULL CHECK (intent IN ('trial','hire','activate')),
  agent_profile_id uuid REFERENCES agent_profiles(id), team_id uuid REFERENCES teams(id),
  lead_id uuid REFERENCES leads(id),
  org_id uuid REFERENCES organizations(id),            -- pending_claim org created by an Ever Now order
  engagement_id uuid,                                  -- FK engagements, when the door created/topped up one
  external_ref text,                                   -- Ever Now slot/order id, Ever Works workspace id
  payload jsonb NOT NULL DEFAULT '{}'::jsonb,           -- prefill (company, task, chat tool …), never secrets
  email_hint citext,                                   -- who it was sent to (shown masked)
  expires_at timestamptz NOT NULL,                     -- 14 days (integrations §1.7)
  redeemed_at timestamptz, redeemed_by uuid REFERENCES users(id),
  created_at timestamptz NOT NULL DEFAULT now(),
  CHECK (num_nonnulls(agent_profile_id, team_id) <= 1));

CREATE TABLE engagements (                            -- exactly one customer org × exactly one provider
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  org_id uuid NOT NULL REFERENCES organizations(id),
  provider_id uuid NOT NULL REFERENCES providers(id),
  team_id uuid REFERENCES teams(id),                   -- set when a team was hired (teams-spec §2); team.provider = provider (trigger)
  kind engagement_kind NOT NULL DEFAULT 'agent',       -- 'agent' | 'team' | 'human' (human hours only, no instances)
  team_billing_mode team_billing_mode,                 -- frozen from the mirrored teams.billing_mode when the engagement starts; a later
                                                       --   change in Ever Now applies to new purchases only (customers are told)
  code text NOT NULL,                                  -- 'ACME-01', unique per org
  channel channel_kind NOT NULL,                       -- 'ever_now' = money in Ever Now; 'ever_works'; 'direct' = no money in Ever Ops
  direct_source text CHECK (direct_source IN ('provider_site','upwork','offline')),   -- channel 'direct' only (billing spec §11.4)
  external_contract_ref text,                          -- direct / Upwork: the provider's contract reference (record only)
  state engagement_state NOT NULL DEFAULT 'draft',
  lead_operator_person_id uuid REFERENCES people(id),  -- a person of the same provider (trigger); for a team = team lead
  account_lead_user_id uuid REFERENCES users(id),      -- provider member accountable for the customer
  plan jsonb NOT NULL DEFAULT '{}'::jsonb,              -- scope, weeks, budget, definition of done
  ever_now_profile_link_id uuid REFERENCES ever_now_profile_links(id),   -- the profile bought (channel 'ever_now'); its checkout is "Buy more"
  external_ref text,                                   -- Ever Now order id / Ever Works workspace / Upwork contract
  external_buyer_ref text,                             -- Ever Now buyer handle (top-ups find the engagement by it)
  gate_mode gate_mode NOT NULL DEFAULT 'buyer_approves',   -- chosen by the customer; provider_decides / no_gate need a current
                                                           --   waiver_acceptances row (trigger engagements_waiver_guard())
  trusted_action_kinds action_kind[] NOT NULL DEFAULT '{}',   -- provider_decides: the action kinds the provider marked trusted for this
                                                              --   engagement (shown to the customer before the waiver; a change needs a new waiver)
  deploy_envs text[] NOT NULL DEFAULT '{}',            -- environments a client owner enabled ("agent may deploy to <env>"); default none
  -- engagement settings: customer app / api-spec §5.2
  members_can_approve boolean NOT NULL DEFAULT false,
  merge_enabled boolean NOT NULL DEFAULT false,        -- "agent may merge" (agent-repo §3.5 pr.merge, class C); each merge still a one-off approval
  notify_thresholds_pct int[] NOT NULL DEFAULT '{80,100}',
  legal_hold boolean NOT NULL DEFAULT false,           -- stops the retention wipe in Ever One until released (staff, audited)
  retention_days int NOT NULL DEFAULT 30 CHECK (retention_days BETWEEN 7 AND 180),   -- client setting; the workspace export is kept this
                                                       --   long after offboarding, then wiped (keys deleted, resources verified gone)
  starts_at timestamptz,                               -- booked start (slot_bookings): next free operator slot for operated agents and teams,
                                                       --   = purchase time for automated agents
  kickoff_brief_at timestamptz,                        -- team engagements are 'ready' only after the lead writes it
  started_at timestamptz, ended_at timestamptz,
  retention_until timestamptz,                         -- ended_at + retention_days, set when the engagement ends
  archived_at timestamptz,
  created_at timestamptz NOT NULL DEFAULT now(), updated_at timestamptz NOT NULL DEFAULT now(),
  UNIQUE (org_id, code),
  CHECK ((kind = 'team') = (team_id IS NOT NULL)),
  CHECK ((kind = 'team') = (team_billing_mode IS NOT NULL)),
  CHECK (gate_mode = 'provider_decides' OR cardinality(trusted_action_kinds) = 0),
  CHECK ((channel = 'direct') = (direct_source IS NOT NULL)));
CREATE INDEX engagements_org_idx ON engagements (org_id, state);
CREATE INDEX engagements_provider_idx ON engagements (provider_id, state);
CREATE INDEX engagements_team_idx ON engagements (team_id) WHERE team_id IS NOT NULL;
-- team concurrency (teams.concurrency) is checked when an engagement with that team_id goes active
ALTER TABLE handoff_tokens ADD CONSTRAINT handoff_tokens_engagement_fk FOREIGN KEY (engagement_id) REFERENCES engagements(id);

CREATE TABLE waiver_acceptances (                     -- the versioned waiver a customer accepts to use provider_decides or no_gate
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  engagement_id uuid NOT NULL REFERENCES engagements(id),
  org_id uuid NOT NULL REFERENCES organizations(id),
  provider_id uuid NOT NULL REFERENCES providers(id),
  gate_mode gate_mode NOT NULL CHECK (gate_mode IN ('provider_decides','no_gate')),
  legal_version_id uuid NOT NULL,                      -- FK legal_versions (kind 'gate_waiver_provider_decides' | 'gate_waiver_no_gate') — the text version
  waiver_text_sha256 bytea NOT NULL,                   -- hash of the exact text shown
  trusted_action_kinds action_kind[] NOT NULL DEFAULT '{}',   -- provider_decides: the trusted list the customer saw
  accepted_by uuid NOT NULL REFERENCES users(id),      -- an owner of the org (step-up)
  accepted_at timestamptz NOT NULL DEFAULT now(), ip_hash bytea,
  withdrawn_at timestamptz, withdrawn_by uuid REFERENCES users(id),   -- switching back to buyer_approves, or a new waiver supersedes it
  CHECK (gate_mode = 'provider_decides' OR cardinality(trusted_action_kinds) = 0));
  -- a waiver NEVER covers production deploys: they need the client's explicit approval in every mode (deploy_consents below)
CREATE UNIQUE INDEX waiver_acceptances_current ON waiver_acceptances (engagement_id) WHERE withdrawn_at IS NULL;
CREATE TRIGGER waiver_acceptances_no_delete BEFORE DELETE ON waiver_acceptances FOR EACH ROW EXECUTE FUNCTION refuse_mutation();
-- UPDATE allowed only to set withdrawn_at / withdrawn_by (trigger waiver_acceptances_withdraw_only())

CREATE TABLE deploy_consents (                        -- consent artefact: the client's STANDING approval of production deploys to one
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(),      --   environment. Only in gate_mode no_gate, given once at activation as a separate
  engagement_id uuid NOT NULL REFERENCES engagements(id),   -- explicit opt-in (never bundled with the waiver). In every other mode each deploy
  org_id uuid NOT NULL REFERENCES organizations(id),  --   is a one-off client approval (approvals, action 'deploy.production', approver_kind 'buyer')
  provider_id uuid NOT NULL REFERENCES providers(id),
  env text NOT NULL,                                   -- must be in engagements.deploy_envs (trigger)
  gate_mode gate_mode NOT NULL CHECK (gate_mode = 'no_gate'),   -- the mode in force when it was given
  -- covers ONLY the engagement's automated (managed = false) instances: operated agents ask the client each time;
  --   trigger deploy_consents_automated_only() refuses a consent on an engagement without an automated agent
  legal_version_id uuid NOT NULL,                      -- FK legal_versions (kind 'deploy_consent') — the consent text version
  consent_text_sha256 bytea NOT NULL,
  accepted_by uuid NOT NULL REFERENCES users(id),      -- an owner of the org (step-up)
  accepted_at timestamptz NOT NULL DEFAULT now(), ip_hash bytea,
  withdrawn_at timestamptz, withdrawn_by uuid REFERENCES users(id));   -- withdrawn automatically when the mode leaves no_gate
CREATE UNIQUE INDEX deploy_consents_current ON deploy_consents (engagement_id, env) WHERE withdrawn_at IS NULL;
CREATE TRIGGER deploy_consents_no_delete BEFORE DELETE ON deploy_consents FOR EACH ROW EXECUTE FUNCTION refuse_mutation();
-- the runtime's `production_deploy_approved` flag (api-spec §7) is true only while a current deploy_consents row covers the
-- production environment, or for the one deploy a one-off approval was granted for

CREATE TABLE slot_bookings (                          -- trials and hires booked into the next free operator slot (console §8.4)
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  provider_id uuid NOT NULL REFERENCES providers(id),
  org_id uuid NOT NULL REFERENCES organizations(id),
  engagement_id uuid REFERENCES engagements(id),
  trial_grant_id uuid,                                 -- FK trial_grants (§4.9)
  kind text NOT NULL CHECK (kind IN ('trial','hire','team_trial','team_hire','instant')),   -- instant = automated agent, no slot
  agent_profile_id uuid REFERENCES agent_profiles(id), team_id uuid REFERENCES teams(id),
  operator_slot_ids uuid[] NOT NULL DEFAULT '{}',      -- the operator_slots held/booked (a team: its lead's and operators' slots)
  operator_person_id uuid REFERENCES people(id),       -- the operator assigned from the slot (operated agents)
  starts_at timestamptz NOT NULL, ends_at timestamptz,
  ever_now_slot_id text,                               -- the Ever Now slot this booking mirrors (time.slot_started / time.slot_ended carry it)
  state text NOT NULL DEFAULT 'held' CHECK (state IN ('held','confirmed','started','completed','rescheduled','cancelled')),
  rescheduled_from uuid REFERENCES slot_bookings(id), reason text,
  created_at timestamptz NOT NULL DEFAULT now(), updated_at timestamptz NOT NULL DEFAULT now(),
  CHECK (num_nonnulls(agent_profile_id, team_id) = 1),
  CHECK (kind <> 'instant' OR cardinality(operator_slot_ids) = 0));
CREATE INDEX slot_bookings_provider_idx ON slot_bookings (provider_id, starts_at) WHERE state IN ('held','confirmed');

CREATE TABLE engagement_members (                     -- humans contracted on the engagement (agents are instances)
  engagement_id uuid NOT NULL REFERENCES engagements(id),
  person_id uuid NOT NULL REFERENCES people(id),
  org_id uuid NOT NULL REFERENCES organizations(id),   -- denormalised for RLS
  provider_id uuid NOT NULL REFERENCES providers(id),  -- denormalised for RLS; = engagement's provider = person's provider
  team_member_id uuid REFERENCES team_members(id),     -- set for a team engagement's human members
  human_role human_role NOT NULL,
  billing text NOT NULL CHECK (billing IN ('pool','upwork_record','team_hour','team_member','human_hours')),
    -- how the person's time is drawn (Ever Ops never bills it): pool = the engagement's pools (an ever_now_slot pool on an Ever Now
    -- engagement, the valueless 'direct' pool on a direct one); upwork_record = recorded only (the contract runs on Upwork);
    -- team_hour: a team_rate team's lead — routine operation is inside the team-minutes (teams-spec §3);
    -- team_member: a per_member team's human — a member line of the day close and the usage report;
    -- human_hours: a human-only engagement, from human_time_entries;
    -- extra human time beyond routine operation is a human_time_entries row in every case
  hourly_rate_minor bigint,                            -- the mirrored Ever Now rate frozen at start (team_member / human_hours)
  started_at timestamptz NOT NULL, ended_at timestamptz,
  PRIMARY KEY (engagement_id, person_id, started_at));
```

### 4.4 Fleet: machines (Ever One mirror), instances, assignments

Ever Ops does not run machines: it asks **Ever One's Provisioner API** (`POST /machines`, lifecycle
calls, events `machine.ready|failed|unhealthy|hibernated|destroyed`) and mirrors what it needs for state,
cost attribution and staff health views. Ever One labels each machine with the opaque `instance_id`,
`provider_id` and `org_id` for isolation and cost attribution only (Ever One README §3).

```sql
CREATE TABLE machines (                               -- read-model of Ever One Provisioner records
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  platform_machine_id text NOT NULL UNIQUE,            -- Ever One's id (the only key Ever Ops uses in API calls)
  backend machine_backend NOT NULL,
  backend_ref text NOT NULL,                           -- Hetzner server id / Proxmox 'node:vmid' (staff display only)
  region text NOT NULL,                                -- the backend's region, e.g. 'fsn1', 'nbg1'
  server_type text NOT NULL,                           -- 'cpx31'
  image text NOT NULL,
  isolation text NOT NULL DEFAULT 'sandbox' CHECK (isolation IN ('sandbox','vm')),   -- requested of Ever One (`machine.isolation`, api-spec
                                                       --   §8A): Kubernetes default = gVisor-sandboxed pod per instance; 'vm' = KubeVirt
                                                       --   or a VM backend by tenant policy
  tailscale_node_id text, fleet_node_id text,
  cost_minor_per_hour bigint NOT NULL DEFAULT 0,        -- from the Provisioner cost report, for margin (billing spec §13.1)
  state text NOT NULL CHECK (state IN ('creating','running','stopped','hibernated','unhealthy','quarantined','deleted','failed')),
                                                       -- = Ever One MachineView.state (no snapshot states: the archive is an export)
  last_event_at timestamptz,                           -- newest machine.* event applied (events are applied in order, idempotent)
  created_at timestamptz NOT NULL DEFAULT now(), destroyed_at timestamptz,
  UNIQUE (backend, backend_ref));

CREATE TABLE agent_instances (
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  org_id uuid NOT NULL REFERENCES organizations(id),
  provider_id uuid NOT NULL REFERENCES providers(id),  -- = engagement's provider = profile's provider (trigger)
  engagement_id uuid NOT NULL REFERENCES engagements(id),
  agent_profile_id uuid NOT NULL REFERENCES agent_profiles(id),
  team_member_ref uuid REFERENCES team_members(id),    -- the team slot this instance fills (teams-spec §7); NULL for solo agents
  release_id uuid NOT NULL REFERENCES agent_releases(id),
  machine_id uuid REFERENCES machines(id),
  inference_registration_ref text,                     -- Ever One Inference API registration (budget, routing policy)
  managed boolean NOT NULL DEFAULT true,               -- frozen at provisioning from team_members.managed / agent_profiles.managed;
                                                       --   false ⇒ no lead_operator assignment, gated actions per engagements.gate_mode
  workspace_export_id text,                            -- Ever One export id (POST /v1/machines/{id}/exports); the export lives in Ever One's
                                                       --   archive storage for engagements.retention_days
  workspace_export_verified_at timestamptz,            -- set by Ever One's export.verified; the machine may be destroyed only after this
                                                       --   (export → verify → destroy; the destroy job writes the audit row)
  destroy_approval_refs uuid[] NOT NULL DEFAULT '{}',  -- the pending_actions confirmations sent as :destroy approval_refs — TWO inside the
                                                       --   retention window in prod
  cert_serial text,                                    -- current serial from machine.identity_issued (previous one valid in its overlap window)
  ordinal int NOT NULL,                                -- '#2' within the org for that profile
  display_name text,                                   -- client rename (Ever Works)
  state instance_state NOT NULL DEFAULT 'requested',
  state_reason meter_reason,
  state_changed_at timestamptz NOT NULL DEFAULT now(),
  runtime text NOT NULL,
  openbao_role text,
  last_heartbeat_at timestamptz,
  is_trial boolean NOT NULL DEFAULT false,
  archived_at timestamptz,
  created_at timestamptz NOT NULL DEFAULT now(), updated_at timestamptz NOT NULL DEFAULT now(),
  UNIQUE (org_id, agent_profile_id, ordinal));
CREATE INDEX agent_instances_org_state_idx ON agent_instances (org_id, state);
CREATE INDEX agent_instances_provider_state_idx ON agent_instances (provider_id, state);
CREATE INDEX agent_instances_live_idx ON agent_instances (state) WHERE state IN ('working','waiting','ready');
CREATE INDEX agent_instances_team_idx ON agent_instances (engagement_id, team_member_ref) WHERE team_member_ref IS NOT NULL;
ALTER TABLE agent_instances ADD CONSTRAINT agent_instances_destroy_after_export
  CHECK (state <> 'destroyed' OR workspace_export_verified_at IS NOT NULL);

CREATE TABLE instance_state_transitions (             -- control-plane history (meter has its own events)
  id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  instance_id uuid NOT NULL REFERENCES agent_instances(id),
  org_id uuid NOT NULL,
  provider_id uuid NOT NULL,
  from_state instance_state, to_state instance_state NOT NULL, reason meter_reason,
  actor text NOT NULL,                                 -- 'worker' | 'instance' | 'platform' (Ever One event) | 'user:<uuid>'
  at timestamptz NOT NULL DEFAULT now());
CREATE INDEX ist_instance_idx ON instance_state_transitions (instance_id, at DESC);
CREATE TRIGGER ist_append_only BEFORE UPDATE OR DELETE ON instance_state_transitions
  FOR EACH ROW EXECUTE FUNCTION refuse_mutation();

CREATE TABLE enrollment_tokens (
  token_sha256 bytea PRIMARY KEY,
  instance_id uuid NOT NULL REFERENCES agent_instances(id),
  expires_at timestamptz NOT NULL, used_at timestamptz,
  created_at timestamptz NOT NULL DEFAULT now());

CREATE TABLE assignments (                            -- operators ↔ instances over time (managed instances only: a trigger refuses
                                                      --   'lead_operator' rows for instances with managed = false)
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  instance_id uuid NOT NULL REFERENCES agent_instances(id),
  org_id uuid NOT NULL,
  provider_id uuid NOT NULL,                           -- operator must be a certified operator of this provider (trigger)
  operator_person_id uuid NOT NULL REFERENCES people(id),
  role assignment_role NOT NULL,
  active_during tstzrange NOT NULL,                     -- [assigned_at, unassigned_at)
  assigned_by uuid REFERENCES users(id),
  EXCLUDE USING gist (instance_id WITH =, role WITH =, active_during WITH &&)
    WHERE (role = 'lead_operator'));
CREATE INDEX assignments_operator_idx ON assignments USING gist (operator_person_id, active_during);
```

### 4.5 Connectivity: connections and routes

```sql
CREATE TABLE connections (                            -- client tool installs, per org (tokens live in OpenBao)
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  org_id uuid NOT NULL REFERENCES organizations(id),
  kind connection_kind NOT NULL,
  external_account_id text NOT NULL,                   -- Slack team id, GitHub installation id, Telegram chat id…
  display_name text NOT NULL,
  provider_app_id uuid,                                -- gateway.provider_apps (the shared "Ever Agents" app or a provider-branded one)
  owner_provider_id uuid REFERENCES providers(id),     -- set only for provider-branded connections (gateway §0A)
  audience text NOT NULL DEFAULT 'customer' CHECK (audience IN ('customer','provider_internal')),
  scopes text[] NOT NULL DEFAULT '{}',
  status text NOT NULL DEFAULT 'active' CHECK (status IN ('pending','active','revoked','error')),
  installed_by uuid REFERENCES users(id),
  created_at timestamptz NOT NULL DEFAULT now(), updated_at timestamptz NOT NULL DEFAULT now(),
  revoked_at timestamptz,
  UNIQUE (kind, external_account_id, org_id));

CREATE TABLE connection_secrets (                     -- ONE model: connector tokens are ciphertext in the DB under a KEK held in OpenBao
  connection_id uuid PRIMARY KEY REFERENCES connections(id),   --   (EVER_OPS_CONNECTORS_KEK; per-row DEK, XChaCha20-Poly1305, AAD =
  ciphertext bytea NOT NULL, nonce bytea NOT NULL,     --   connection id || tool || owner provider — connector-gateway spec §3.3)
  wrapped_dek bytea NOT NULL, kek_version int NOT NULL,
  expires_at timestamptz, refresh_after timestamptz, updated_at timestamptz NOT NULL DEFAULT now());

CREATE TABLE routes (                                 -- connection target ↔ instance (a customer's connection may route to
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(),      --   instances of several providers; each route belongs to one)
  org_id uuid NOT NULL,
  provider_id uuid NOT NULL,                           -- = the instance's provider
  connection_id uuid NOT NULL REFERENCES connections(id),
  instance_id uuid NOT NULL REFERENCES agent_instances(id),
  engagement_id uuid NOT NULL REFERENCES engagements(id), team_id uuid REFERENCES teams(id),   -- denormalised, immutable (gateway §3.1)
  is_primary boolean NOT NULL DEFAULT false,           -- the dispatch member of a team in a conversation
  target text NOT NULL,                                -- channel id, repo 'owner/name', Linear team key, project id
  filters jsonb NOT NULL DEFAULT '{}'::jsonb,           -- labels, assignee, mention-only
  active boolean NOT NULL DEFAULT true,
  created_at timestamptz NOT NULL DEFAULT now(),
  UNIQUE (connection_id, target, instance_id));
CREATE INDEX routes_lookup_idx ON routes (connection_id, target) WHERE active;
```

### 4.6 Work: tasks, task events, sessions, approvals

```sql
CREATE TABLE tasks (
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  org_id uuid NOT NULL,
  provider_id uuid NOT NULL,
  instance_id uuid NOT NULL REFERENCES agent_instances(id),
  source task_source NOT NULL,
  external_ref text,                                   -- 'linear:ENG-412', 'github:acme/web#77', slack ts
  title text NOT NULL,
  state task_state NOT NULL DEFAULT 'queued',
  priority int NOT NULL DEFAULT 0,
  definition_of_done text,
  created_by text NOT NULL,                            -- 'client:<user>' | 'operator:<person>' | 'connector'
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
  external_event_id text,                              -- provider id for dedupe
  occurred_at timestamptz NOT NULL, recorded_at timestamptz NOT NULL DEFAULT now());
CREATE INDEX task_events_task_idx ON task_events (task_id, occurred_at);
CREATE INDEX task_events_instance_time_idx ON task_events (instance_id, occurred_at DESC);
CREATE UNIQUE INDEX task_events_external_key ON task_events (instance_id, external_event_id)
  WHERE external_event_id IS NOT NULL;
CREATE TRIGGER task_events_append_only BEFORE UPDATE OR DELETE ON task_events
  FOR EACH ROW EXECUTE FUNCTION refuse_mutation();

CREATE TABLE sessions (                               -- operator attaches (architecture §10 'sessions'), brokered by Ever Ops,
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(),      --   carried over the Ever One mesh
  instance_id uuid NOT NULL REFERENCES agent_instances(id),
  org_id uuid NOT NULL,
  provider_id uuid NOT NULL,
  operator_person_id uuid REFERENCES people(id),       -- provider operator; NULL for an Ever Ops staff break-glass attach
  staff_user_id uuid REFERENCES users(id),             -- Ever Ops staff (platform.instances.attach), incident response only
  kind text NOT NULL CHECK (kind IN ('web_terminal','ssh','tmux','vscode_tunnel')),
  reason text NOT NULL,
  started_at timestamptz NOT NULL DEFAULT now(), ended_at timestamptz,
  recording_object_key text,                           -- Ever Ops object storage (EVER_OPS_STORAGE), session daemon recording
  takeover boolean NOT NULL DEFAULT false,              -- true ⇒ instance metered 'waiting/operator_takeover'
  CHECK (num_nonnulls(operator_person_id, staff_user_id) = 1));
CREATE INDEX sessions_instance_idx ON sessions (instance_id, started_at DESC);

CREATE TABLE approvals (                              -- the gate: operator for operated agents; BUYER per the engagement's gate mode
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  instance_id uuid REFERENCES agent_instances(id),     -- NULL for engagement-level kinds (plan.accept, team.kickoff)
  engagement_id uuid NOT NULL REFERENCES engagements(id),
  org_id uuid NOT NULL,
  provider_id uuid NOT NULL,
  task_id uuid REFERENCES tasks(id),
  subject approval_subject NOT NULL DEFAULT 'action',
  action action_kind,                                  -- required iff subject = 'action' (agent-repo §3.5 kinds)
  proposed_payload jsonb NOT NULL, final_payload jsonb,
  edited boolean NOT NULL DEFAULT false,               -- an edited message action
  state approval_state NOT NULL DEFAULT 'pending',
  requested_at timestamptz NOT NULL DEFAULT now(),
  created_at timestamptz NOT NULL DEFAULT now(),
  decided_at timestamptz,
  approver_kind approver_kind NOT NULL DEFAULT 'operator',
    -- 'operator': operated instance (needs-a-look queue), in every gate mode; 'buyer': an automated instance's irreversible action
    --   (deploy, delete, spend, external messages) under gate_mode buyer_approves — or an untrusted kind under provider_decides —
    --   routed to the customer's members with approvals rights; the provider stays responsible; also every production deploy
    --   (after the operator's review for operated instances) and client confirmations
  gate_mode gate_mode NOT NULL DEFAULT 'buyer_approves',   -- frozen from engagements.gate_mode when the action was requested
  auto_decision text CHECK (auto_decision IN ('trusted_action_kind','no_gate','deploy_consent')),   -- passed WITHOUT a human decision:
                                                       --   a provider-trusted kind under provider_decides, no_gate, or a deploy.production on the
                                                       --   standing consent of an automated instance (logged, state 'approved')
  operator_reviewed_by_person_id uuid REFERENCES people(id),   -- deploys of operated instances: the operator's review before the client decides
  decided_by_person_id uuid REFERENCES people(id),     -- operator
  decided_by_user_id uuid REFERENCES users(id),        -- client (buyer approval, or confirm a trial task)
  decision_note text,
  expires_at timestamptz NOT NULL,                     -- requested_at + 24 h (subject 'action') / + 7 days (subject 'plan'), settings
  CHECK (state = 'pending' OR approver_kind <> 'buyer' OR decided_by_person_id IS NULL),
  deploy_consent_id uuid REFERENCES deploy_consents(id),   -- a production deploy that passed on the client's standing consent (no_gate)
  CHECK (auto_decision IS NULL OR (state = 'approved' AND decided_by_person_id IS NULL AND decided_by_user_id IS NULL)),
  CHECK ((subject = 'action') = (action IS NOT NULL)),
  CHECK (action IS DISTINCT FROM 'deploy.production' OR auto_decision IS NULL OR (auto_decision = 'deploy_consent' AND deploy_consent_id IS NOT NULL)),
  CHECK (action IS DISTINCT FROM 'pr.merge' OR auto_decision IS NULL),   -- merges: a one-off client approval every time
  CHECK (action IS NULL OR action NOT IN ('branch.push_default','branch.force_push','repo.delete','repo.settings',
                                          'member.invite','secret.write')));   -- forbidden kinds are refused, never approvable
  -- production deploys need the client's explicit approval in EVERY gate mode: a one-off approval (approver_kind 'buyer',
  --   decided_by_user_id set) or, in no_gate only, the standing consent recorded in deploy_consents (trigger approvals_deploy_guard())
CREATE INDEX approvals_queue_idx ON approvals (provider_id, state, requested_at) WHERE state = 'pending' AND approver_kind = 'operator';
CREATE INDEX approvals_buyer_queue_idx ON approvals (org_id, state, requested_at) WHERE state = 'pending' AND approver_kind = 'buyer';
CREATE INDEX approvals_instance_idx ON approvals (instance_id, created_at DESC);
```

### 4.7 Work diary

```sql
CREATE TABLE work_diary_entries (                     -- one row per instance per hour bucket with activity
  instance_id uuid NOT NULL REFERENCES agent_instances(id),
  hour_bucket timestamptz NOT NULL CHECK (extract(epoch FROM hour_bucket) % 3600 = 0),
  org_id uuid NOT NULL,
  provider_id uuid NOT NULL,
  team_id uuid,                                        -- copied from the engagement, so a team diary is one query
  task_ids uuid[] NOT NULL DEFAULT '{}',
  commits jsonb NOT NULL DEFAULT '[]'::jsonb,           -- [{repo, sha, message}]
  pull_requests jsonb NOT NULL DEFAULT '[]'::jsonb,     -- [{url, state}]
  messages_sent int NOT NULL DEFAULT 0,
  files_touched int NOT NULL DEFAULT 0,
  operator_notes jsonb NOT NULL DEFAULT '[]'::jsonb,
  screenshots jsonb NOT NULL DEFAULT '[]'::jsonb,       -- [{object_key, taken_at}]
  summary text,                                        -- generated, operator-editable
  updated_at timestamptz NOT NULL DEFAULT now(),
  PRIMARY KEY (instance_id, hour_bucket));
CREATE INDEX work_diary_org_time_idx ON work_diary_entries (org_id, hour_bucket DESC);

CREATE TABLE daily_reports (                          -- one per engagement per day (a customer with two providers gets two)
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  org_id uuid NOT NULL REFERENCES organizations(id),
  provider_id uuid NOT NULL REFERENCES providers(id),
  engagement_id uuid NOT NULL REFERENCES engagements(id),
  team_id uuid REFERENCES teams(id),                   -- team report: one report, a section per member (teams-spec §4)
  report_date date NOT NULL,
  draft_md text NOT NULL, final_md text,
  sent_by_person_id uuid REFERENCES people(id), sent_at timestamptz,
  channels jsonb NOT NULL DEFAULT '[]'::jsonb,
  UNIQUE (engagement_id, report_date));
CREATE INDEX work_diary_team_time_idx ON work_diary_entries (team_id, hour_bucket DESC) WHERE team_id IS NOT NULL;
```

### 4.8 Metering (billing spec §4)

```sql
CREATE TABLE meter_events (
  event_id text PRIMARY KEY,                           -- ULID from the instance agent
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
CREATE TRIGGER meter_events_append_only BEFORE DELETE ON meter_events FOR EACH ROW EXECUTE FUNCTION refuse_mutation();
-- UPDATE allowed only for effective_at (trigger meter_events_only_effective_at())

CREATE TABLE meter_boot_anchors (
  boot_id uuid PRIMARY KEY, instance_id uuid NOT NULL REFERENCES agent_instances(id),
  anchor_at timestamptz NOT NULL, sample_count int NOT NULL, frozen_at timestamptz,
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
  fold_version int NOT NULL DEFAULT 1,
  CHECK (coalesce(ended_at, provisional_end) IS NULL OR coalesce(ended_at, provisional_end) >= started_at),
  EXCLUDE USING gist (instance_id WITH =,
                      tstzrange(started_at, coalesce(ended_at, provisional_end)) WITH &&));
-- an open interval without provisional_end is unbounded above, so nothing may start after it until it closes
-- (timestamptz + interval is only STABLE and cannot be used in an index expression)
CREATE INDEX working_intervals_time_idx ON working_intervals (instance_id, started_at);

CREATE TABLE incidents (
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  code text NOT NULL UNIQUE,                           -- 'INC-2026-0412'
  scope_kind incident_scope NOT NULL, scope_ref text,  -- backend name, region, machine id, instance id, inference vendor, provider slug
  provider_id uuid REFERENCES providers(id),           -- set when the incident concerns one provider only
  started_at timestamptz NOT NULL, ended_at timestamptz,
  billable boolean NOT NULL DEFAULT false,
  cause text NOT NULL, declared_by text NOT NULL, declared_at timestamptz NOT NULL DEFAULT now(),
  updated_at timestamptz NOT NULL DEFAULT now());
CREATE INDEX incidents_window_idx ON incidents USING gist (tstzrange(started_at, ended_at));

CREATE TABLE billable_minutes (                       -- per instance (or person) per UTC hour bucket, versioned
  instance_id uuid REFERENCES agent_instances(id),
  person_id uuid REFERENCES people(id),
  org_id uuid NOT NULL REFERENCES organizations(id),
  provider_id uuid NOT NULL REFERENCES providers(id),
  billed_via text NOT NULL DEFAULT 'self' CHECK (billed_via IN ('self','team','team_member')),
    -- 'team': a team_rate engagement's member — kept as evidence and diary, valued through team_hour_buckets (team-minutes)
    -- 'team_member': a per_member engagement's member — priced at that member's hourly_rate ("Billed per member";
    --   idle members produce no rows, so they cost nothing); humans' rows come from human_time_entries
  team_member_id uuid REFERENCES team_members(id),     -- set for 'team' and 'team_member' rows
  hour_bucket timestamptz NOT NULL CHECK (extract(epoch FROM hour_bucket) % 3600 = 0),
  billing_day date NOT NULL,
  version int NOT NULL DEFAULT 1,
  working_seconds int NOT NULL CHECK (working_seconds BETWEEN 0 AND 3600),
  excluded_seconds int NOT NULL DEFAULT 0 CHECK (excluded_seconds BETWEEN 0 AND 3600),
  cumulative_seconds int NOT NULL,
  billable_minutes int NOT NULL CHECK (billable_minutes >= 0 AND billable_minutes % 6 = 0),
  status text NOT NULL DEFAULT 'provisional' CHECK (status IN ('provisional','closed')),
  is_current boolean NOT NULL DEFAULT true,
  computed_at timestamptz NOT NULL DEFAULT now(),
  CHECK (num_nonnulls(instance_id, person_id) = 1));
CREATE UNIQUE INDEX billable_minutes_inst_key ON billable_minutes (instance_id, hour_bucket, version) WHERE instance_id IS NOT NULL;
CREATE UNIQUE INDEX billable_minutes_person_key ON billable_minutes (person_id, org_id, hour_bucket, version) WHERE person_id IS NOT NULL;
CREATE INDEX billable_minutes_day_idx ON billable_minutes (org_id, billing_day) WHERE is_current;
-- trigger billable_minutes_immutable(): refuses DELETE always; refuses UPDATE when OLD.status = 'closed'
--   except flipping is_current true→false when a newer version is inserted in the same transaction

CREATE TABLE team_hour_buckets (                      -- teams-spec §3 rollup for billing_mode 'team_rate' ("Billed as a team"):
                                                      --   one row per team_rate engagement per UTC hour bucket; per_member engagements
                                                      --   have no rows here (they bill billable_minutes with billed_via 'team_member')
  engagement_id uuid NOT NULL REFERENCES engagements(id),
  team_id uuid NOT NULL REFERENCES teams(id),
  org_id uuid NOT NULL REFERENCES organizations(id),
  provider_id uuid NOT NULL REFERENCES providers(id),
  hour_bucket timestamptz NOT NULL CHECK (extract(epoch FROM hour_bucket) % 3600 = 0),
  billing_day date NOT NULL,
  version int NOT NULL DEFAULT 1,
  union_seconds int NOT NULL DEFAULT 0 CHECK (union_seconds BETWEEN 0 AND 3600),   -- seconds of this hour in which ≥ 1 agent member
                                                                 --   (operated or automated alike) was working or a lead team-time entry ran:
                                                                 --   the UNION of the members' activity, never the sum
  cumulative_union_seconds int NOT NULL,              -- union seconds of the billing day up to and including this hour
  billable_minutes int NOT NULL CHECK (billable_minutes BETWEEN 0 AND 60),
    -- the increment rule of every meter: the team's DAY = the union of its members' activity rounded to the NEAREST 6 minutes
    --   (half-up), like an instance day; per hour, billable_minutes = round6(cumulative_union_seconds) − round6(previous hour's), so the
    --   day's rows sum to the nearest-6 rounding of the day's union. This is the
    --   billing spec's `team_billable_minutes` row (same table; that name is its alias there)
  member_minutes jsonb NOT NULL DEFAULT '{}'::jsonb,    -- {<instance_id|person_id>: minutes} evidence, shown in the team tab
  status text NOT NULL DEFAULT 'provisional' CHECK (status IN ('provisional','closed')),
  is_current boolean NOT NULL DEFAULT true,
  computed_at timestamptz NOT NULL DEFAULT now(),
  PRIMARY KEY (engagement_id, hour_bucket, version));
CREATE INDEX team_hour_day_idx ON team_hour_buckets (org_id, billing_day) WHERE is_current;
-- same immutability trigger as billable_minutes; job meter.rollup_team runs after meter.rollup_hourly

CREATE VIEW team_member_day_minutes AS               -- per_member rollup ("Billed per member"): minutes per member per billing day
SELECT bm.org_id, bm.provider_id, e.id AS engagement_id, e.team_id, bm.team_member_id, bm.billing_day,
       SUM(bm.billable_minutes) AS minutes
FROM billable_minutes bm JOIN agent_instances ai ON ai.id = bm.instance_id JOIN engagements e ON e.id = ai.engagement_id
WHERE bm.is_current AND bm.billed_via = 'team_member' GROUP BY 1, 2, 3, 4, 5, 6
UNION ALL
SELECT bm.org_id, bm.provider_id, em.engagement_id, e.team_id, bm.team_member_id, bm.billing_day, SUM(bm.billable_minutes)
FROM billable_minutes bm JOIN engagement_members em ON em.person_id = bm.person_id AND em.team_member_id = bm.team_member_id
JOIN engagements e ON e.id = em.engagement_id
WHERE bm.is_current AND bm.billed_via = 'team_member' AND bm.person_id IS NOT NULL GROUP BY 1, 2, 3, 4, 5, 6;
-- the team tab and the team / per-member lines of usage_reports read both rollups through this view and team_hour_buckets

CREATE TABLE billing_days (
  instance_id uuid REFERENCES agent_instances(id),
  person_id uuid REFERENCES people(id),
  team_engagement_id uuid REFERENCES engagements(id),  -- team engagements bill one day line for the team
  org_id uuid NOT NULL REFERENCES organizations(id),
  provider_id uuid NOT NULL REFERENCES providers(id),
  billing_day date NOT NULL,
  status billing_day_status NOT NULL DEFAULT 'open',
  version int NOT NULL DEFAULT 1,
  working_seconds int NOT NULL DEFAULT 0,
  total_minutes int NOT NULL DEFAULT 0 CHECK (total_minutes % 6 = 0),   -- nearest 6 minutes per instance (or person, or team) per day
  closed_at timestamptz, reported_in uuid,             -- FK usage_reports (4.9)
  CHECK (num_nonnulls(instance_id, person_id, team_engagement_id) = 1));
CREATE UNIQUE INDEX billing_days_inst_key ON billing_days (instance_id, billing_day) WHERE instance_id IS NOT NULL;
CREATE UNIQUE INDEX billing_days_person_key ON billing_days (person_id, org_id, billing_day) WHERE person_id IS NOT NULL;
CREATE UNIQUE INDEX billing_days_team_key ON billing_days (team_engagement_id, billing_day) WHERE team_engagement_id IS NOT NULL;
CREATE INDEX billing_days_open_idx ON billing_days (org_id, billing_day) WHERE status = 'open';

CREATE VIEW weekly_instance_minutes AS                -- R5 (billing spec §6.7)
SELECT bm.instance_id,
       (date_trunc('week', bm.billing_day::timestamp))::date AS week_start,
       SUM(bm.billable_minutes) AS minutes
FROM billable_minutes bm WHERE bm.is_current AND bm.instance_id IS NOT NULL GROUP BY 1, 2;

CREATE VIEW engagement_day_minutes AS                 -- billing spec §6.7 R6 / §10.2: the minutes a usage report must carry, per engagement
SELECT ai.engagement_id, bm.billing_day, SUM(bm.billable_minutes) AS minutes, 'instance_minutes'::text AS unit
FROM billable_minutes bm JOIN agent_instances ai ON ai.id = bm.instance_id
JOIN engagements e ON e.id = ai.engagement_id AND e.team_id IS NULL
WHERE bm.is_current GROUP BY 1, 2
UNION ALL                                             -- team_rate teams: team-minutes
SELECT t.engagement_id, t.billing_day, SUM(t.billable_minutes), 'team_minutes'
FROM team_hour_buckets t WHERE t.is_current GROUP BY 1, 2
UNION ALL                                             -- per_member teams: member minutes (the report carries the member lines)
SELECT m.engagement_id, m.billing_day, SUM(m.minutes), 'member_minutes'
FROM team_member_day_minutes m JOIN engagements e ON e.id = m.engagement_id AND e.team_billing_mode = 'per_member'
GROUP BY 1, 2
UNION ALL                                             -- human engagements: approved human minutes
SELECT em.engagement_id, bm.billing_day, SUM(bm.billable_minutes), 'human_minutes'
FROM billable_minutes bm JOIN engagement_members em ON em.person_id = bm.person_id
JOIN engagements e ON e.id = em.engagement_id AND e.kind = 'human'
WHERE bm.is_current AND bm.person_id IS NOT NULL GROUP BY 1, 2;
```

### 4.9 Pools, usage out, payouts (billing spec §5–§13 — commerce lives in Ever Now)

Ever Ops sells nothing. This section is the DDL of the billing spec: **pools** (Ever Now purchases imported by
webhook — the "purchases in" — plus trial, staff-credit, Ever Works and direct pools), consumption, the **usage
reports** Ever Ops sends Ever Now and the **usage statements** it sends customers, Ever Now's **payouts in**, and the
**payout statements** and at-cost **provider usage invoices** towards providers. Commerce lives in Ever Now, so
Ever Ops has no block, invoice, payment, refund or fee tables (and `billing_profiles`, §4.1, holds no payment data);
Stripe Connect transfers are imported into `stripe_transfer_import`.

```sql
CREATE TABLE entitlement_pools (                      -- billing spec §5.1; every billable minute is drawn from exactly one pool
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  org_id uuid NOT NULL REFERENCES organizations(id),
  provider_id uuid NOT NULL REFERENCES providers(id),  -- a pool is usable only by engagements of that provider
  kind pool_kind NOT NULL, status pool_status NOT NULL DEFAULT 'active',
  scope pool_scope NOT NULL DEFAULT 'engagement',
  engagement_id uuid REFERENCES engagements(id), instance_id uuid REFERENCES agent_instances(id),
  subject jsonb NOT NULL,                              -- {tiers[]} | {agent_profile} | {human_role|person} | {team: <team_id>} | {member}
  unit text NOT NULL DEFAULT 'MIN' CHECK (unit IN ('MIN','USD')),   -- USD: a per_member team purchase made in dollars (billing spec §4A.4)
  minutes_total int CHECK (minutes_total IS NULL OR (minutes_total > 0 AND minutes_total % 6 = 0)),   -- NULL = unbounded (direct, postpaid)
  minutes_remaining int CHECK (minutes_remaining IS NULL OR minutes_remaining >= 0),
  minutes_refunded int NOT NULL DEFAULT 0, minutes_expired int NOT NULL DEFAULT 0, minutes_revoked int NOT NULL DEFAULT 0,
  valid_from timestamptz NOT NULL,
  valid_until timestamptz,                             -- MIRRORS Ever Now's expires_at (PURCHASE_VALIDITY and breakage are Ever Now's, per
                                                       --   listing; trials: scheduled start + 30 days); NULL for direct / postpaid pools
  -- ever_now_slot only — as Ever Now reported the purchase (Ever Ops charges nothing):
  ever_now_slot_id text UNIQUE,                        -- the "purchases in" key = time.slot_won slot_id
  ever_now_pool_id text,                               -- Ever Now's p_usage.pool id (pool_minutes = N × 60)
  ever_now_profile_link_id uuid REFERENCES ever_now_profile_links(id),
  gross_minor bigint,                                  -- price_paid.amount_minor (incl. the provider's block discount), before the buyer fee
  channel_fee_minor bigint,                            -- price_paid.seller_fee_minor (Ever Now's 10 %) — passed through so the provider bears it
  net_minor bigint,                                    -- price_paid.net_minor: what Ever Now settles to Ever Ops (= gross − channel fee)
  discount_bps int,
  purchased_at timestamptz,
  first_purchase boolean,                              -- the buyer's first purchase from this provider: the block money-back covers
  generation int NOT NULL DEFAULT 1,                   -- balance-notice generation (billing spec §5.3)
  created_at timestamptz NOT NULL DEFAULT now(), updated_at timestamptz NOT NULL DEFAULT now(),
  CHECK (scope <> 'engagement' OR engagement_id IS NOT NULL),
  CHECK ((scope = 'instance') = (instance_id IS NOT NULL)),
  CHECK ((kind = 'ever_now_slot') = (ever_now_slot_id IS NOT NULL)),
  CHECK (kind NOT IN ('direct','everworks_postpaid') OR minutes_total IS NULL),
  CHECK (kind <> 'ever_now_slot' OR (gross_minor IS NOT NULL AND channel_fee_minor IS NOT NULL AND net_minor = gross_minor - channel_fee_minor)));
CREATE INDEX pools_eligible_idx ON entitlement_pools (org_id, provider_id, status, kind, purchased_at, id) WHERE status = 'active';
CREATE UNIQUE INDEX pools_one_direct_key ON entitlement_pools (engagement_id) WHERE kind = 'direct' AND status = 'active';

CREATE VIEW purchases_in AS                           -- the brief's "purchases in": webhook-derived prepaid balances with Ever Now ids
SELECT ep.id, ep.org_id, ep.provider_id, ep.engagement_id, ep.ever_now_slot_id, ep.ever_now_profile_link_id, ep.kind,
       ep.status, ep.minutes_total, ep.minutes_remaining, ep.minutes_refunded, ep.minutes_expired, ep.minutes_revoked,
       ep.gross_minor, ep.channel_fee_minor, ep.net_minor, ep.discount_bps, ep.first_purchase, ep.purchased_at, ep.valid_until
FROM entitlement_pools ep WHERE ep.kind IN ('ever_now_slot','trial');
-- the engagement's hours balance = Σ minutes_remaining of its active pools in consumption order (trial, staff credit, Ever Now FIFO);
-- at 0 the instances suspend with 'balance_exhausted' and the customer app offers "Buy more hours on Ever Now"

CREATE TABLE trial_applications (                     -- application → seller approval → $9 non-refundable verification
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(),      --   fee → trial grant (billing spec §9.1). Ever Now path: created by the
  org_id uuid REFERENCES organizations(id),           --   `trial.applied` event of the Ever Now trial slot; the seller
  provider_id uuid NOT NULL REFERENCES providers(id), --   approves in Ever Now's seller console OR in Ever Ops's provider portal (relayed to
  agent_profile_id uuid REFERENCES agent_profiles(id), team_id uuid REFERENCES teams(id),   -- Ever Now through the seller-workspace API);
  lead_id uuid REFERENCES leads(id),                  --   Ever Now charges the $9. Direct path: the provider grants, no money in Ever Ops
  path text NOT NULL DEFAULT 'ever_now' CHECK (path IN ('ever_now','direct')),
  ever_now_trial_ref text UNIQUE,                      -- Ever Now's application_id (path 'ever_now'; trial.* events)
  risk jsonb NOT NULL DEFAULT '{}'::jsonb,              -- Ever Now's risk{} (radar_outcome, card_country, card_fingerprint_hash) + Ever Ops's flags
  proposed_start_at timestamptz,                       -- the next free operator slot published back to the applicant; NULL = at activation
  description text NOT NULL CHECK (length(description) >= 40),   -- what the buyer wants done (Ever Now: what_they_want_to_do)
  repo_urls text[] NOT NULL DEFAULT '{}', chat_tool text, tracker text,
  company_key citext NOT NULL, email_domain citext NOT NULL,
  submitted_by uuid REFERENCES users(id),              -- NULL when mirrored before the buyer signed in to Ever Ops
  applicant_name text, applicant_email citext,         -- applicant PII (mirrored or entered)
  status text NOT NULL DEFAULT 'applied' CHECK (status IN ('applied','approved','declined','expired')),   -- Ever Now's trial states
  decided_by uuid REFERENCES users(id), decided_at timestamptz, decision_note text,   -- provider member or Ever Ops staff (decision relayed to
                                                       --   Ever Now on the Ever Now path), or mirrored when decided in Ever Now's console
  fee_amount_minor bigint,                             -- the verification fee Ever Now reported ($9 flat, Ever Now config); NULL on the direct path
  fee_currency char(3) NOT NULL DEFAULT 'USD',
  fee_paid_at timestamptz,                             -- set ONLY by the verified `time.slot_won` with sale_type 'trial' (api-spec §8.2);
                                                       --   the fee goes to the PROVIDER in full (`trial.verification_fee`), no platform fees
  fee_non_refundable boolean NOT NULL DEFAULT true CHECK (fee_non_refundable),
  anonymised_at timestamptz,                           -- applicant PII overwritten 12 months after the application closed (rejected,
                                                       --   expired or trial ended) or on request; row and stage history kept
  created_at timestamptz NOT NULL DEFAULT now(), updated_at timestamptz NOT NULL DEFAULT now(),
  CHECK (num_nonnulls(agent_profile_id, team_id) = 1),
  CHECK (path = 'direct' OR ever_now_trial_ref IS NOT NULL),
  CHECK (fee_paid_at IS NULL OR (status = 'approved' AND path = 'ever_now')));
CREATE INDEX trial_applications_queue_idx ON trial_applications (provider_id, status, created_at) WHERE status = 'applied';
CREATE UNIQUE INDEX trial_applications_one_open ON trial_applications (provider_id, company_key)
  WHERE status IN ('applied','approved');            -- one open application per company per provider

CREATE TABLE trial_grants (                           -- billing spec §9.1 step 4: created only with the paid fee (Ever Now) or by the
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(),      --   provider on a direct engagement (no money)
  application_id uuid UNIQUE REFERENCES trial_applications(id),
  org_id uuid NOT NULL REFERENCES organizations(id),
  provider_id uuid NOT NULL REFERENCES providers(id),  -- the provider that bears the trial's cost (and keeps the $9)
  pool_id uuid NOT NULL UNIQUE REFERENCES entitlement_pools(id),   -- kind 'trial', 240 minutes, value 0
  source text NOT NULL CHECK (source IN ('ever_now_trial_slot','provider_direct')),
  ever_now_slot_id text UNIQUE,                        -- the trial-slot sale (time.slot_won, sale_type 'trial') that carried the fee
  verification_fee_minor bigint,                       -- as Ever Now reported it (900 default); NULL for provider_direct
  lead_id uuid REFERENCES leads(id),
  handoff_token_sha256 bytea REFERENCES handoff_tokens(token_sha256),   -- agency-site lead token, when it started there
  agent_profile_id uuid REFERENCES agent_profiles(id),  -- Engineer/Senior tier agent, or one team member, or the team
  team_id uuid REFERENCES teams(id),
  company_key citext NOT NULL, email_domain citext NOT NULL,
  scoped_task text NOT NULL,
  starts_at timestamptz,                               -- the booked start: next free operator slot (operated agents, teams), or activation
                                                       --   (automated agents)
  status text NOT NULL DEFAULT 'scheduled' CHECK (status IN ('scheduled','active','consumed','expired','converted','revoked')),
  risk_flags jsonb NOT NULL DEFAULT '{}'::jsonb,
  override_reason text, granted_by uuid REFERENCES users(id),   -- NULL when granted by the Ever Now webhook
  granted_at timestamptz NOT NULL DEFAULT now(),
  expires_at timestamptz,                              -- MIRRORS Ever Now's expires_at (scheduled start + 30 days); direct-door grants: starts_at + 30 days
  converted_at timestamptz,
  converted_via text CHECK (converted_via IN ('ever_now','ever_works','direct')),
  first_paid_amount_minor bigint,
  CHECK ((source = 'ever_now_trial_slot') = (ever_now_slot_id IS NOT NULL AND verification_fee_minor IS NOT NULL)),
  CHECK (num_nonnulls(agent_profile_id, team_id) >= 1));
CREATE UNIQUE INDEX trial_one_per_company_key ON trial_grants (provider_id, company_key)
  WHERE status IN ('scheduled','active','consumed','expired','converted');   -- one trial per company per provider
ALTER TABLE slot_bookings ADD CONSTRAINT slot_bookings_trial_grant_fk FOREIGN KEY (trial_grant_id) REFERENCES trial_grants(id);

CREATE TABLE trial_blocked_domains (domain citext PRIMARY KEY, reason text NOT NULL DEFAULT 'free_mail');

CREATE TABLE pool_pins (                              -- billing spec §5.7: the owner pins a pool to specific instances
  pool_id uuid NOT NULL REFERENCES entitlement_pools(id),
  instance_id uuid NOT NULL REFERENCES agent_instances(id),
  org_id uuid NOT NULL, pinned_by uuid NOT NULL REFERENCES users(id),
  created_at timestamptz NOT NULL DEFAULT now(),
  PRIMARY KEY (pool_id, instance_id));

CREATE TABLE pool_consumptions (                      -- billing spec §5.2 allocation output
  id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  org_id uuid NOT NULL,
  provider_id uuid NOT NULL,
  instance_id uuid REFERENCES agent_instances(id), person_id uuid REFERENCES people(id),
  team_engagement_id uuid REFERENCES engagements(id),
  team_member_id uuid REFERENCES team_members(id),      -- per_member member lines
  hour_bucket timestamptz NOT NULL, billing_day date NOT NULL, day_version int NOT NULL,
  pool_id uuid REFERENCES entitlement_pools(id),        -- NULL = overage (never charged, never reported as used)
  minutes int NOT NULL CHECK (minutes <> 0 AND minutes % 6 = 0),   -- negative only in adjustment versions
  amount_minor bigint NOT NULL DEFAULT 0,               -- value per §5.2 (cumulative apportionment of the pool's gross; 0 for trial,
                                                       --   staff credit and direct)
  status text NOT NULL CHECK (status IN ('provisional','posted')),
  reason text NOT NULL DEFAULT 'allocated' CHECK (reason IN ('allocated','no_entitlement','cap_lag','adjustment')),
  ledger_reference text,
  created_at timestamptz NOT NULL DEFAULT now(),
  CHECK (num_nonnulls(instance_id, person_id, team_engagement_id) = 1));
CREATE UNIQUE INDEX pool_consumptions_key ON pool_consumptions
  (coalesce(instance_id, person_id, team_engagement_id), org_id, hour_bucket, coalesce(pool_id, '00000000-0000-0000-0000-000000000000'::uuid),
   coalesce(team_member_id, '00000000-0000-0000-0000-000000000000'::uuid), day_version, reason);
CREATE INDEX pool_consumptions_pool_idx ON pool_consumptions (pool_id, status);
CREATE INDEX pool_consumptions_day_idx ON pool_consumptions (org_id, billing_day);
-- trigger: posted rows refuse UPDATE/DELETE; provisional rows may be replaced by the allocator

CREATE TABLE usage_reports (                          -- billing spec §10.2: what Ever Ops sends Ever Now's usage-report API
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(),      --   (POST /v1/seller-workspace/usage-reports), per engagement per billing day
  org_id uuid NOT NULL REFERENCES organizations(id),
  provider_id uuid NOT NULL REFERENCES providers(id),
  engagement_id uuid NOT NULL REFERENCES engagements(id),   -- channel 'ever_now' only (direct and Ever Works are not reported to Ever Now)
  billing_day date NOT NULL,                           -- in billing_profiles.billing_tz
  status text NOT NULL CHECK (status IN ('provisional','final')),
  version int NOT NULL DEFAULT 1,                      -- final reports: 1 = the day; ≥ 2 = an adjustment for late events, never an edit
  previous_minutes int NOT NULL DEFAULT 0,             -- minutes of version n−1 (Ever Now applies the difference)
  unit text NOT NULL CHECK (unit IN ('instance_minutes','team_minutes','member_minutes','human_minutes')),
  minutes int NOT NULL CHECK (minutes >= 0 AND minutes % 6 = 0),   -- 6-minute increments, nearest (half-up), per instance per day,
                                                       --   summed per engagement; team_rate teams: the day's union rounded to the nearest
                                                       --   6 minutes; per_member: by_member lines
  by_instance jsonb NOT NULL DEFAULT '[]'::jsonb,       -- [{instance_ref, minutes}]
  by_member jsonb NOT NULL DEFAULT '[]'::jsonb,         -- per_member teams: [{member_handle, minutes}] — Ever Now prices each line
  drawn_from jsonb NOT NULL DEFAULT '[]'::jsonb,        -- [{slot_id, minutes}] the Ever Now slots (minute pools) the minutes came from
  trial_minutes int NOT NULL DEFAULT 0, revoked_minutes int NOT NULL DEFAULT 0, overage_minutes int NOT NULL DEFAULT 0,
  expired jsonb NOT NULL DEFAULT '[]'::jsonb,           -- [{slot_id, minutes}]
  work_summary text,                                   -- "3 tasks, 5 commits, 2 PRs" — never prices
  idempotency_key text NOT NULL UNIQUE,                -- 'ops-usage:<engagement>:<day>:v<n>' (provisional reports: '…:p<seq>')
  delivery_state text NOT NULL DEFAULT 'pending' CHECK (delivery_state IN ('pending','sent','acked','rejected','failed')),
  sent_at timestamptz, acked_at timestamptz, ever_now_report_id text, ack jsonb, last_error text,   -- ack = Ever Now's 202 body
  created_at timestamptz NOT NULL DEFAULT now());
CREATE UNIQUE INDEX usage_reports_final_key ON usage_reports (engagement_id, billing_day, version) WHERE status = 'final';
CREATE INDEX usage_reports_unacked_idx ON usage_reports (delivery_state, billing_day) WHERE delivery_state IN ('pending','sent','rejected','failed');
CREATE TRIGGER usage_reports_no_delete BEFORE DELETE ON usage_reports FOR EACH ROW EXECUTE FUNCTION refuse_mutation();
-- only the delivery columns may change after insert (trigger usage_reports_frozen()); the billing_days of an acknowledged final
-- report become 'reported'
ALTER TABLE billing_days ADD CONSTRAINT billing_days_usage_report_fk FOREIGN KEY (reported_in) REFERENCES usage_reports(id);

CREATE TABLE usage_statements (                       -- billing spec §10.4: the weekly statement to the customer (and the provider for its
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(),      --   engagements) — hours, the Ever Now orders drawn from, balances; not a tax document,
  org_id uuid NOT NULL REFERENCES organizations(id),  --   asks for no payment
  provider_id uuid NOT NULL REFERENCES providers(id), -- one statement per provider the org works with
  week_start date NOT NULL,                            -- Monday in billing_tz
  totals jsonb NOT NULL,                               -- {hours_by_channel, balances[{slot_id, remaining_min, expires_at}], buy_more_url}
  money_mode text NOT NULL DEFAULT 'hosted' CHECK (money_mode IN ('hosted','statements_only')),   -- statements_only: self-hosted,
                                                       --   "for reconciliation with your Ever Now payouts — not a payment"
  pdf_object_key text, csv_object_key text,            -- direct engagements also get usage-<engagement>-<week>.csv (§10.5)
  issued_at timestamptz NOT NULL DEFAULT now(), sent_at timestamptz,
  UNIQUE (org_id, provider_id, week_start));

CREATE TABLE usage_statement_lines (
  statement_id uuid NOT NULL REFERENCES usage_statements(id),
  position int NOT NULL,
  line_kind text NOT NULL CHECK (line_kind IN ('instance_day','team_day','member_day','human_day','extra_human','adjustment',
                                               'credit','balance')),
  engagement_id uuid REFERENCES engagements(id), instance_id uuid REFERENCES agent_instances(id),
  person_id uuid REFERENCES people(id), team_id uuid REFERENCES teams(id), team_member_id uuid REFERENCES team_members(id),
  billing_day date, description text NOT NULL,
  quantity_tenths int NOT NULL,                        -- 64 = 6.4 h; negative for adjustments
  drawn_from text,                                     -- Ever Now slot id | 'trial' | 'credit' | 'direct — billed by <provider>'
  value_minor bigint,                                  -- value at the price paid (Ever Now pools) — NULL on direct engagements (hours only)
  diary_url text,
  PRIMARY KEY (statement_id, position));

CREATE TABLE billing_caps (                           -- operational usage caps (the customer's weekly/daily limits); kept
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
  key text PRIMARY KEY,                                -- 'bal80:<engagement>:<purchase>' etc.
  org_id uuid NOT NULL, kind text NOT NULL, payload jsonb NOT NULL,
  mail_outbox_id text, sent_at timestamptz NOT NULL DEFAULT now());

CREATE TABLE human_time_entries (
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  org_id uuid NOT NULL REFERENCES organizations(id),
  provider_id uuid NOT NULL REFERENCES providers(id),
  engagement_id uuid NOT NULL REFERENCES engagements(id),
  person_id uuid NOT NULL REFERENCES people(id),
  kind text NOT NULL CHECK (kind IN ('engagement','extra_operator','team_lead','team_member','human_engagement')),
    -- team_lead: counts toward the team-hour union (team_rate); team_member: a per_member team's human (per-member report line);
    -- human_engagement: the time log of a human-only engagement (operations only — no machines, no money in Ever Ops)
  started_at timestamptz NOT NULL, ended_at timestamptz NOT NULL CHECK (ended_at > started_at),
  description text NOT NULL,
  source text NOT NULL CHECK (source IN ('gauzy','manual','ever','portal_timer')),   -- portal_timer: the timer in the provider portal / console;
                                                                                     --   'gauzy' only with the Gauzy flag
  task_ref text,                                       -- tracker issue / PR the time was spent on (shown to the buyer)
  evidence jsonb NOT NULL DEFAULT '[]'::jsonb,         -- [{kind: link|note|file, value}] — no screenshots unless the buyer agreed
  team_member_id uuid REFERENCES team_members(id),
  gauzy_time_log_id uuid UNIQUE,                       -- direct engagements only
  billing text NOT NULL CHECK (billing IN ('pool','upwork_record')),   -- as engagement_members.billing
  approved_by_user_id uuid REFERENCES users(id), approved_at timestamptz,   -- client pre-approval of extra hours; for human engagements the
                                                                            --   buyer's weekly approval of the logged time (auto after 72 h, setting)
  status text NOT NULL DEFAULT 'pending' CHECK (status IN ('pending','approved','rejected','reported')),
  created_at timestamptz NOT NULL DEFAULT now(), updated_at timestamptz NOT NULL DEFAULT now(),
  EXCLUDE USING gist (person_id WITH =, tstzrange(started_at, ended_at) WITH &&));   -- one person cannot log two overlapping intervals
CREATE INDEX hte_person_day_idx ON human_time_entries (person_id, org_id, started_at);
CREATE INDEX hte_engagement_idx ON human_time_entries (engagement_id, started_at DESC);

CREATE TABLE external_hours (                         -- Upwork (record only, billing spec §11.3)
  engagement_id uuid NOT NULL REFERENCES engagements(id), person_id uuid NOT NULL REFERENCES people(id),
  org_id uuid NOT NULL, provider_id uuid NOT NULL, week_start date NOT NULL, minutes int NOT NULL CHECK (minutes >= 0),
  source text NOT NULL DEFAULT 'upwork', imported_at timestamptz NOT NULL DEFAULT now(),
  PRIMARY KEY (engagement_id, person_id, week_start, source));

-- No buyer invoice, payment or refund tables (commerce lives in Ever Now): buyer invoices and receipts are Ever Now's; the day's
--   metered minutes per instance / member / team are the usage_reports lines (the client-visible statement in the customer app).
-- Buyer payments and the $9 trial fee are taken by Ever Now; money that reaches Ever Ops arrives as ever_now_payout_import
--   (Ever Now) / settlement_statements (Ever Works) and leaves as payout_statements.
-- Money-back (unused hours of the first block only) and disputes are executed in Ever Now; Ever Ops books the effect from the events (money.refund_settled → ever.refund + entitlement_pools.minutes_refunded;
--   money.refund_started / _failed are recorded only — hourly provisional usage reports feed Ever Now's decision; escrow.disputed →
--   pool 'disputed', escrow.resolved → purchase.revoke, ever.clawback, provider.clawback — billing spec §8.3, §11.1)

CREATE TABLE billing_adjustments (                    -- MINUTES adjustments only, each sent as a usage-report adjustment
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  org_id uuid NOT NULL REFERENCES organizations(id),
  provider_id uuid NOT NULL REFERENCES providers(id),  -- who bears it: a provider credit lowers what the provider is paid; a platform
  borne_by text NOT NULL DEFAULT 'provider' CHECK (borne_by IN ('provider','platform')),   --   credit (Ever One incident) is Ever Ops's cost
  engagement_id uuid REFERENCES engagements(id),
  instance_id uuid REFERENCES agent_instances(id), billing_day date,
  kind text NOT NULL CHECK (kind IN ('minutes_credit','minutes_debit','meter_delta')),   -- no money credits (money is Ever Now's)
  minutes int NOT NULL CHECK (minutes % 6 = 0),
  reason_code text NOT NULL CHECK (reason_code IN ('dispute','incident','late_data','goodwill','correction','other')),
  reason_text text NOT NULL CHECK (length(reason_text) >= 20),
  evidence_refs text[] NOT NULL DEFAULT '{}',
  status text NOT NULL DEFAULT 'applied' CHECK (status IN ('pending_review','pending_approval','applied','rejected')),
  created_by uuid REFERENCES users(id), approved_by uuid REFERENCES users(id),
  ledger_reference text, usage_report_id uuid REFERENCES usage_reports(id),   -- the adjustment report (version ≥ 2) it was sent in
  created_at timestamptz NOT NULL DEFAULT now(), decided_at timestamptz,
  CHECK (approved_by IS NULL OR approved_by <> created_by));

CREATE TABLE billing_disputes (                       -- a buyer's query about specific METERED MINUTES (evidence + operator
                                                      --   response → minutes adjustment); money disputes are Ever Now's dispute flow
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  org_id uuid NOT NULL REFERENCES organizations(id),
  provider_id uuid NOT NULL REFERENCES providers(id),
  instance_id uuid NOT NULL REFERENCES agent_instances(id),
  billing_day date NOT NULL, hour_bucket timestamptz,
  minutes_disputed int NOT NULL CHECK (minutes_disputed > 0 AND minutes_disputed % 6 = 0),
  statement text NOT NULL, evidence_pack_object_key text,
  status text NOT NULL DEFAULT 'open' CHECK (status IN ('open','operator_responded','upheld','credited','escalated')),
  operator_response text, adjustment_id uuid REFERENCES billing_adjustments(id),
  opened_by uuid NOT NULL REFERENCES users(id), opened_at timestamptz NOT NULL DEFAULT now(), resolved_at timestamptz);

CREATE TABLE settlement_statements (                  -- Ever Works partner settlement (billing spec §11.2): period, minutes, gross, EW take,
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(),      --   net, per workspace and per provider
  provider_id uuid NOT NULL REFERENCES providers(id),
  channel channel_kind NOT NULL CHECK (channel = 'ever_works'),   -- Ever Now remittances are ever_now_payout_import (below)
  period char(7) NOT NULL, lines jsonb NOT NULL,
  gross_minor bigint NOT NULL, fee_minor bigint NOT NULL, net_minor bigint NOT NULL,
  status text NOT NULL CHECK (status IN ('draft','sent','settled','disputed')),
  settled_at timestamptz, ledger_reference text,
  UNIQUE (provider_id, channel, period), CHECK (net_minor = gross_minor - fee_minor));

CREATE TABLE ever_now_payout_import (                 -- billing spec §11.1: Ever Now's payouts to Ever Ops (seller of record) — `payout.paid` or
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(),      --   the daily Ever Now payout statement API, swept by job ever_now.sweep_payouts
  ever_now_payout_id text NOT NULL UNIQUE,
  workspace_ref text NOT NULL,
  amount_minor bigint NOT NULL, currency char(3) NOT NULL DEFAULT 'USD',
  paid_at timestamptz NOT NULL,
  raw jsonb NOT NULL,                                  -- the payout statement as Ever Now sent it (secrets redacted)
  matched_minor bigint NOT NULL DEFAULT 0,             -- covered by ever_now_payout_lines; an unmatched remainder raises a staff item (R4)
  ledger_reference text,                               -- 'ever_po:<payout id>' (ever.payout, rail ever_now)
  imported_at timestamptz NOT NULL DEFAULT now());

CREATE TABLE ever_now_payout_lines (                  -- which orders (and trial fees, refunds, clawbacks) each Ever Now payout covered
  payout_import_id uuid NOT NULL REFERENCES ever_now_payout_import(id),
  slot_id text NOT NULL,                               -- = entitlement_pools.ever_now_slot_id or trial_grants.ever_now_slot_id
  provider_id uuid NOT NULL REFERENCES providers(id),
  line_kind text NOT NULL CHECK (line_kind IN ('usage','trial_fee','adjustment','refund_clawback')),   -- payout.paid lines
  report_id text,                                      -- the accepted usage report the slice settled (usage / adjustment)
  minutes int,
  amount_minor bigint NOT NULL,
  PRIMARY KEY (payout_import_id, slot_id, line_kind, report_id));
CREATE INDEX ever_now_payout_lines_slot_idx ON ever_now_payout_lines (slot_id);

-- No fee tables (commerce lives in Ever Now): Ever Now publishes and applies its 5 % buyer + 10 % seller fee, once;
--   Ever Ops has no fee engine, hosted or self-hosted. Ever Now's seller fee is stored on the pool (channel_fee_minor) and passed
--   through in usage.split so the provider bears it; the buyer's 5 % never enters Ever Ops's books

CREATE TABLE platform_usage_charges (                 -- Ever One usage passed through AT COST to the provider
  id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  provider_id uuid NOT NULL REFERENCES providers(id),
  instance_id uuid REFERENCES agent_instances(id),     -- NULL for provider-level items (images, idle capacity the provider reserved)
  usage_kind text NOT NULL CHECK (usage_kind IN ('machine','storage','egress','inference')),
    -- mapping of the signed CostStatement lines (the ONLY booked Ever One cost): compute → machine, volume + object_storage →
    --   storage, ipv4 + traffic → egress, inference → inference
  period_start timestamptz NOT NULL, period_end timestamptz NOT NULL,
  cost_minor bigint NOT NULL CHECK (cost_minor >= 0),  -- from Ever One's signed monthly CostStatement (cost.statement_closed), no mark-up
  source_ref text NOT NULL,                            -- CostStatement line id
  payout_id uuid,                                      -- FK payout_statements when deducted
  ledger_reference text,
  created_at timestamptz NOT NULL DEFAULT now(),
  UNIQUE (source_ref));
CREATE INDEX platform_usage_provider_idx ON platform_usage_charges (provider_id, period_start);

CREATE TABLE provider_payout_accounts (                -- where a provider is paid
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  provider_id uuid NOT NULL REFERENCES providers(id),
  rail rail_kind NOT NULL CHECK (rail IN ('stripe_connect','bank')),
  stripe_account_id text UNIQUE,                       -- acct_… (Connect, payee in p_payments_stripe)
  bank_details_ref text,                               -- OpenBao path; never stored in the DB
  currency char(3) NOT NULL DEFAULT 'USD',
  status text NOT NULL DEFAULT 'pending' CHECK (status IN ('pending','verified','restricted','disabled')),
  is_default boolean NOT NULL DEFAULT false,
  created_at timestamptz NOT NULL DEFAULT now(), updated_at timestamptz NOT NULL DEFAULT now());
CREATE UNIQUE INDEX provider_payout_default_key ON provider_payout_accounts (provider_id) WHERE is_default AND status <> 'disabled';

CREATE TABLE payout_statements (                      -- billing spec §11A.2 / §13.6: one row per payout run per provider;
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(),      --   the numbers come only from the ledger (provider_id dimension); the worker moves money
  provider_id uuid NOT NULL REFERENCES providers(id),
  payout_account_id uuid REFERENCES provider_payout_accounts(id),   -- NULL: no Connect account yet (payables accrue, nothing is paid)
  period char(7) NOT NULL,                             -- the calendar month paid on the 15th (PAYOUT_SCHEDULE monthly, net 15)
  opening_payable_minor bigint NOT NULL,
  gross_ever_now_minor bigint NOT NULL DEFAULT 0,      -- consumed minutes at the price paid (incl. the provider's block discounts)
  gross_everworks_minor bigint NOT NULL DEFAULT 0,
  channel_fees_minor bigint NOT NULL DEFAULT 0,        -- Ever Now's 10 % (and Ever Works' take) borne by the provider through the split
  trial_fees_minor bigint NOT NULL DEFAULT 0,          -- $9 trial verification fees, received in full, never held back
  ever_one_usage_minor bigint NOT NULL DEFAULT 0,      -- Ever One usage recharged AT COST (usage.recharge)
  holdback_withheld_minor bigint NOT NULL DEFAULT 0, holdback_released_minor bigint NOT NULL DEFAULT 0,
  clawbacks_minor bigint NOT NULL DEFAULT 0,
  receivables_netted_minor bigint NOT NULL DEFAULT 0,
  payout_minor bigint NOT NULL DEFAULT 0,              -- 0 when below PAYOUT_MIN_MINOR (rolled over) or negative (stays a receivable)
  closing_payable_minor bigint NOT NULL, closing_receivable_minor bigint NOT NULL DEFAULT 0,
  currency char(3) NOT NULL DEFAULT 'USD',
  sections jsonb NOT NULL,                             -- Ever Now (per order), Trials, Direct engagements (hours, no money), By engagement /
                                                       --   team / agent / human (per member for per_member teams), Disputes and clawbacks,
                                                       --   Ever One usage — billing spec §13.6; no Ever Ops fee section (there is none)
  status text NOT NULL DEFAULT 'draft'
    CHECK (status IN ('draft','approved','processing','paid','failed','held','rolled_over','informational')),
    -- 'informational': EVER_OPS_MONEY_MODE statements_only (self-hosted; Ever Now pays the workspace owner)
  approved_by uuid REFERENCES users(id), approved_at timestamptz,   -- Ever Ops staff (platform.payouts.run); two-person over threshold
  stripe_transfer_id text UNIQUE, rail_call_id text,
  paid_at timestamptz, pdf_object_key text, csv_object_key text,
  created_at timestamptz NOT NULL DEFAULT now(), updated_at timestamptz NOT NULL DEFAULT now(),
  UNIQUE (provider_id, period));
ALTER TABLE platform_usage_charges ADD CONSTRAINT platform_usage_payout_fk FOREIGN KEY (payout_id) REFERENCES payout_statements(id);

CREATE TABLE provider_usage_invoices (                 -- billing spec §11A.4: AT-COST Ever One usage invoices TO PROVIDERS (prefix CMU-) —
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(),      --   cost recovery, not buyer commerce: a provider whose balance stayed negative for
  provider_id uuid NOT NULL REFERENCES providers(id), --   NEGATIVE_BALANCE_INVOICE_DAYS (60) — typically a direct-only provider — or at exit
  number text NOT NULL UNIQUE CHECK (number ~ '^CMU-'),
  platform_entity text NOT NULL,                       -- the issuing entity ('ever-co', fallback 'ever-technologies-ltd')
  period_from date NOT NULL, period_to date NOT NULL,
  lines jsonb NOT NULL,                                -- Ever One usage per instance / engagement at cost (machine, storage, egress, inference),
                                                       --   clawback remainders; settled by netting against a payout or bank transfer (no card)
  subtotal_minor bigint NOT NULL, tax_minor bigint NOT NULL DEFAULT 0, total_minor bigint NOT NULL,
  amount_paid_minor bigint NOT NULL DEFAULT 0,
  amount_due_minor bigint GENERATED ALWAYS AS (total_minor - amount_paid_minor) STORED,
  tax_note text,                                       -- reverse charge / domestic VAT / outside scope (billing spec §7.4)
  issue_date date NOT NULL, due_date date NOT NULL,    -- net 15
  status text NOT NULL DEFAULT 'issued' CHECK (status IN ('issued','partially_paid','paid','written_off','void')),
  pdf_object_key text, ledger_reference text,          -- receivable.settle on payment ('recpay:<invoice id>')
  created_at timestamptz NOT NULL DEFAULT now(), updated_at timestamptz NOT NULL DEFAULT now(),
  CHECK (total_minor = subtotal_minor + tax_minor));

CREATE TABLE accounting_periods (
  period char(7) PRIMARY KEY CHECK (period ~ '^\d{4}-\d{2}$'),
  status text NOT NULL CHECK (status IN ('open','closing','closed')),
  starts_at timestamptz NOT NULL, ends_at timestamptz NOT NULL,
  closed_at timestamptz, closed_by uuid REFERENCES users(id), trial_balance jsonb);

CREATE TABLE reconciliation_runs (
  id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  check_code text NOT NULL CHECK (check_code ~ '^R([1-9]|1[0-2])$'),   -- R1–R12 (billing spec §6.7)
  run_at timestamptz NOT NULL DEFAULT now(), period_from date, period_to date,
  ok boolean NOT NULL, mismatches int NOT NULL, sample jsonb);

CREATE TABLE tax_rules (                              -- VAT on at-cost Ever One usage invoices to PROVIDERS only (billing spec §7.4) —
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(),      --   the only tax Ever Ops handles; VAT on buyer purchases is Ever Now's
  seller_entity text NOT NULL, provider_region text NOT NULL,   -- 'BG' | 'EU' | 'NON_EU' | ISO country of the provider
  requires_valid_vat_id boolean, rate_bp int NOT NULL CHECK (rate_bp BETWEEN 0 AND 10000),
  jurisdiction text NOT NULL, note text,               -- e.g. "Reverse charge — Art. 196 Directive 2006/112/EC"
  valid_from date NOT NULL, valid_until date);

CREATE TABLE fx_rates (                               -- EUR display only (billing spec §7.3; every recorded amount is USD)
  day date NOT NULL, base char(3) NOT NULL, quote char(3) NOT NULL,
  rate numeric(18,8) NOT NULL, source text NOT NULL DEFAULT 'ecb',
  PRIMARY KEY (day, base, quote));

CREATE TABLE stripe_transfer_import (                 -- R10 source: Stripe Connect transfers to providers and their
  id text PRIMARY KEY,                                 --   balance transactions (no buyer charges exist in Ever Ops); filled by job stripe.transfer_import
  created_at timestamptz NOT NULL, type text NOT NULL,
  amount_minor bigint NOT NULL, fee_minor bigint NOT NULL, net_minor bigint NOT NULL,
  currency char(3) NOT NULL, source_id text, imported_at timestamptz NOT NULL DEFAULT now());

CREATE TABLE gauzy_links (                            -- off by default (flag gauzy.sync). The Gauzy connector lives in EVER NOW (seller-level, fed by Ever Ops's usage
  provider_id uuid NOT NULL REFERENCES providers(id),  --   reports); Ever Ops uses the same connector crate only for engagements that never
                                                       --   touched Ever Now (direct / self-hosted), enabled per provider via
                                                       --   provider_integrations (kind 'gauzy') — never a platform-wide sync
  local_kind text NOT NULL CHECK (local_kind IN ('org','engagement','instance','person','time_log')),
  local_id text NOT NULL,                              -- uuid, or '<instance>:<hour_bucket>' for time logs
  gauzy_entity text NOT NULL, gauzy_id uuid,
  payload_hash bytea, version int NOT NULL DEFAULT 1,
  status text NOT NULL CHECK (status IN ('pending','synced','unknown','error','zeroed','superseded_by_adjustment')),
  last_error text, synced_at timestamptz,
  PRIMARY KEY (local_kind, local_id));
CREATE INDEX gauzy_links_status_idx ON gauzy_links (status) WHERE status IN ('pending','unknown','error');

CREATE TABLE gauzy_week_totals (                      -- written by timesheets.reconcile_gauzy (R5)
  gauzy_employee_id uuid NOT NULL, week_start date NOT NULL, gauzy_seconds int NOT NULL,
  fetched_at timestamptz NOT NULL DEFAULT now(), PRIMARY KEY (gauzy_employee_id, week_start));
```

### 4.10 Costs and audit

```sql
CREATE TABLE llm_usage_hourly (                       -- filled hourly from Ever One's Inference API usage read (inference.pull_usage)
  instance_id uuid NOT NULL REFERENCES agent_instances(id),
  provider_id uuid NOT NULL,                           -- agency (for its margin report); the LLM vendor is `vendor`
  hour_bucket timestamptz NOT NULL, model text NOT NULL, vendor text NOT NULL,
  requests int NOT NULL, input_tokens bigint NOT NULL, cache_read_tokens bigint NOT NULL,
  cache_write_tokens bigint NOT NULL, output_tokens bigint NOT NULL,
  cost_micro_usd bigint NOT NULL,                      -- list-price cost, 1e-6 USD
  PRIMARY KEY (instance_id, hour_bucket, model));

CREATE TABLE platform_cost_hours (                   -- EVIDENCE only (never booked): Ever One's hourly GET /v1/cost-report rows,
  instance_id uuid NOT NULL REFERENCES agent_instances(id),   --   columns named as CostReportRow; feeds margin_instance_hour and staff health
  provider_id uuid NOT NULL REFERENCES providers(id),
  hour_bucket timestamptz NOT NULL,
  compute_minor bigint NOT NULL DEFAULT 0, volume_minor bigint NOT NULL DEFAULT 0, ipv4_minor bigint NOT NULL DEFAULT 0,
  object_storage_minor bigint NOT NULL DEFAULT 0, traffic_minor bigint NOT NULL DEFAULT 0, inference_minor bigint NOT NULL DEFAULT 0,
  currency char(3) NOT NULL DEFAULT 'EUR',             -- Ever One reports est_cost_eur
  fetched_at timestamptz NOT NULL DEFAULT now(),
  PRIMARY KEY (instance_id, hour_bucket));

CREATE VIEW machine_cost_hourly AS
SELECT m.id AS machine_id, g.hour_bucket, m.cost_minor_per_hour
FROM machines m
CROSS JOIN LATERAL generate_series(date_trunc('hour', m.created_at),
                                   date_trunc('hour', coalesce(m.destroyed_at, now())),
                                   interval '1 hour') AS g(hour_bucket);

CREATE TABLE operator_cost_rates (                    -- provider-entered; visible to that provider and Ever Ops finance only
  provider_id uuid NOT NULL REFERENCES providers(id),
  person_id uuid NOT NULL REFERENCES people(id),
  valid_from timestamptz NOT NULL, valid_until timestamptz,
  loaded_cost_minor_per_hour bigint NOT NULL,
  PRIMARY KEY (person_id, valid_from));

CREATE TABLE audit_events (
  id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  at timestamptz NOT NULL DEFAULT now(),
  org_id uuid,                                         -- NULL for platform-level events
  provider_id uuid,                                    -- set when the event concerns a provider (provider-visible audit)
  actor_kind text NOT NULL CHECK (actor_kind IN ('user','staff','operator','provider_member','instance','worker',
                                                 'webhook','platform','system')),   -- platform = Ever One event
  actor_id text NOT NULL,
  scope text,                                          -- platform.* or provider.* scope used
  action text NOT NULL,                                -- 'billing.adjust', 'session.attach', 'secret.read', …
  target_kind text NOT NULL, target_id text NOT NULL,
  before jsonb, after jsonb, reason text,
  severity text NOT NULL DEFAULT 'info' CHECK (severity IN ('info','notice','high')),
  request_id text, ip inet);
CREATE INDEX audit_events_org_time_idx ON audit_events (org_id, at DESC);
CREATE INDEX audit_events_provider_time_idx ON audit_events (provider_id, at DESC) WHERE provider_id IS NOT NULL;
CREATE INDEX audit_events_target_idx ON audit_events (target_kind, target_id, at DESC);
CREATE TRIGGER audit_events_append_only BEFORE UPDATE OR DELETE ON audit_events
  FOR EACH ROW EXECUTE FUNCTION refuse_mutation();
```

### 4.11 Catalogue media, technology facets and revisions

```sql
CREATE TABLE media_assets (                           -- avatars, photos, team art, provider logos, technology icons
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  provider_id uuid REFERENCES providers(id),           -- owner; NULL = platform asset (technology icons, defaults)
  path text NOT NULL UNIQUE,                           -- public path on the Ever Ops media host, or a legacy '/assets/…' path
  storage text NOT NULL CHECK (storage IN ('repo','object_store')),   -- object_store = Ever Ops's storage (EVER_OPS_STORAGE = s3 | fs; ops-media.ever.co)
  object_key text, mime text NOT NULL, bytes int, width int, height int,
  alt jsonb NOT NULL DEFAULT '{}'::jsonb,               -- {en: 'alt text'}
  dark_media_id uuid REFERENCES media_assets(id),      -- light/dark pair; avatars and logos require it or same_in_dark
  same_in_dark boolean NOT NULL DEFAULT false,
  variants jsonb NOT NULL DEFAULT '[]'::jsonb,          -- [{w, format: avif|webp|png|jpeg, object_key}] from job media.variants
  dominant text,                                       -- dominant colour '#1f2937' for placeholders
  focal_point jsonb,                                   -- {x, y} 0–1
  legacy_path text,                                    -- original Strapi/site path for imported files
  sha256 bytea, legacy_strapi_file_id int UNIQUE,
  archived_at timestamptz,
  created_at timestamptz NOT NULL DEFAULT now());
CREATE INDEX media_assets_provider_idx ON media_assets (provider_id) WHERE archived_at IS NULL;

CREATE TABLE tech_categories (                        -- platform-wide facets (curated by Ever Ops staff; providers propose)
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  slug citext NOT NULL UNIQUE,                         -- 'back-end-stack' (Strapi techId)
  icon_label text, icon_path text, position_order int NOT NULL DEFAULT 0,
  tr jsonb NOT NULL, legacy_strapi_document_id text UNIQUE);

CREATE TABLE technologies (                           -- the chip vocabulary shared by every provider's catalogue
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  slug citext NOT NULL UNIQUE,                         -- 'rxjs'
  icon_label text, icon_path text, icon_media_id uuid REFERENCES media_assets(id),
  tech_category_id uuid REFERENCES tech_categories(id),
  tr jsonb NOT NULL,                                   -- {en:{title, description}}
  legacy_strapi_document_id text UNIQUE);
ALTER TABLE profile_technologies ADD CONSTRAINT profile_tech_fk FOREIGN KEY (technology_id) REFERENCES technologies(id);

CREATE TABLE entity_revisions (                       -- admin-spec §5.1: every catalogue save, immutable
  entity_type text NOT NULL CHECK (entity_type IN ('person','agent_profile','team','provider','catalog_category',
                                                   'tech_category','technology','legal_version')),
  entity_id uuid NOT NULL,
  rev int NOT NULL CHECK (rev > 0),
  provider_id uuid,                                    -- owner, for RLS (NULL for platform entities)
  data jsonb NOT NULL, i18n jsonb NOT NULL DEFAULT '{}'::jsonb,
  author_user_id uuid NOT NULL REFERENCES users(id), note text,
  created_at timestamptz NOT NULL DEFAULT now(),
  PRIMARY KEY (entity_type, entity_id, rev));
CREATE TRIGGER entity_revisions_append_only BEFORE UPDATE OR DELETE ON entity_revisions
  FOR EACH ROW EXECUTE FUNCTION refuse_mutation();

-- Revision and per-locale publishing columns, present on people, agent_profiles, teams, providers,
-- catalog_categories, tech_categories and technologies (stated once here, not repeated in each DDL):
--   published_rev int, draft_rev int, publish_at timestamptz, unpublished_at timestamptz,
--   legacy_hidden boolean NOT NULL DEFAULT false, needs_fixes boolean NOT NULL DEFAULT false,
--   published_locales locale_code[] NOT NULL DEFAULT '{en}',   -- locales the listing API serves
--   machine_translated locale_code[] NOT NULL DEFAULT '{}'      -- locales filled by machine translation, unreviewed
-- (both locale arrays may alternatively be derived from entity_revisions.i18n; stored columns win
--  because the listing API filters on them)

CREATE TABLE legal_versions (                         -- Ever Ops's own documents (platform terms, customer terms, DPA,
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(),      --   provider agreement); agencies' site legal pages are theirs
  kind text NOT NULL CHECK (kind IN ('platform_terms','customer_terms','dpa','subprocessors','privacy','cookie',
                                     'trial_terms','operated_agents_addendum','provider_agreement',
                                     'gate_waiver_provider_decides','gate_waiver_no_gate','deploy_consent')),
    -- operated_agents_addendum covers automated agents too.
    -- Ever Ops's documents cover operations; commerce terms (checkout, refunds, the $9 trial fee) are Ever Now's
  version text NOT NULL, effective_at timestamptz NOT NULL,
  package_ref text NOT NULL,                           -- legal package version + path; the text is never typed in admin
  material boolean NOT NULL DEFAULT false,             -- re-acceptance required (customers at onboarding S2, providers at portal sign-in)
  summary_md text,
  publication publication_state NOT NULL DEFAULT 'draft',
  created_at timestamptz NOT NULL DEFAULT now(),
  UNIQUE (kind, version));

CREATE TABLE legal_acceptances (
  id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  legal_version_id uuid NOT NULL REFERENCES legal_versions(id),
  org_id uuid REFERENCES organizations(id), provider_id uuid REFERENCES providers(id),
  user_id uuid NOT NULL REFERENCES users(id),
  accepted_at timestamptz NOT NULL DEFAULT now(), ip_hash bytea,
  CHECK (num_nonnulls(org_id, provider_id) = 1));
CREATE TRIGGER legal_acceptances_append_only BEFORE UPDATE OR DELETE ON legal_acceptances
  FOR EACH ROW EXECUTE FUNCTION refuse_mutation();
ALTER TABLE waiver_acceptances ADD CONSTRAINT waiver_acceptances_legal_fk FOREIGN KEY (legal_version_id) REFERENCES legal_versions(id);
ALTER TABLE deploy_consents ADD CONSTRAINT deploy_consents_legal_fk FOREIGN KEY (legal_version_id) REFERENCES legal_versions(id);
```

#### Not in Ever Ops: agency website content

Agency website content — project categories, project tags, case studies (and their categories, tags, people and
relations), testimonials, company logos, jobs and job applications, packages, team stats, footer products, nav
links, page metadata and redirects — is **not part of Ever Ops**. It belongs to each agency's own site and CMS. A site that integrates with Ever Ops directly reads
Ever Ops only through the catalogue read API (api-spec §4.4): operational facts and Ever Now links; live prices and
availability come from **Ever Now's embed API**. Cross-references
that remain: a site's case study may name a person by its Ever Ops slug; a site's "packages" (Hire Us) read live
prices from Ever Now; when a catalogue slug changes, the catalogue feed emits `catalog.slug_changed` so the site
adds its own redirect.

### 4.12 Legacy import bookkeeping

Used once per provider that brings an existing catalogue from its own CMS (§10).

```sql
CREATE TABLE legacy_import_runs (
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  provider_id uuid NOT NULL REFERENCES providers(id),  -- whose catalogue the run imports
  export_sha256 bytea NOT NULL, export_created_at timestamptz NOT NULL,   -- Strapi DTS export metadata
  started_at timestamptz NOT NULL DEFAULT now(), finished_at timestamptz,
  status text NOT NULL CHECK (status IN ('running','succeeded','failed')),
  report jsonb);                                       -- counts per type/locale, parity results

CREATE TABLE legacy_import_raw (                      -- every Strapi row verbatim: the zero-loss guarantee
  run_id uuid NOT NULL REFERENCES legacy_import_runs(id),
  strapi_type text NOT NULL,                           -- 'api::employee.employee'
  document_id text NOT NULL, locale text NOT NULL,
  published boolean NOT NULL, row_id int NOT NULL,
  data jsonb NOT NULL, links jsonb NOT NULL DEFAULT '[]'::jsonb,
  PRIMARY KEY (run_id, strapi_type, document_id, locale, published));

CREATE TABLE legacy_id_map (
  strapi_type text NOT NULL, document_id text NOT NULL,
  target_table text NOT NULL, target_id uuid NOT NULL,
  first_run_id uuid NOT NULL REFERENCES legacy_import_runs(id),
  PRIMARY KEY (strapi_type, document_id, target_table));
```

### 4.13 Operations, notifications, settings and plugin schemas

Tables the console, customer app, admin and provider portal screens need. Every row a provider
owns carries `provider_id`; every customer row `org_id`; RLS per §8.

```sql
-- operator console (operator-console spec §3, §8.3, §10, §11.1)
CREATE TABLE needs_a_look_items (
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  provider_id uuid NOT NULL REFERENCES providers(id),
  kind text NOT NULL, subkind text,                    -- console §3.2 catalogue
  dedupe_key text NOT NULL,
  engagement_id uuid REFERENCES engagements(id), org_id uuid REFERENCES organizations(id), team_id uuid REFERENCES teams(id),
  instance_id uuid REFERENCES agent_instances(id), task_id uuid REFERENCES tasks(id), approval_id uuid REFERENCES approvals(id),
  owner_operator_person_id uuid REFERENCES people(id),
  priority text NOT NULL CHECK (priority IN ('P0','P1','P2','P3')),
  severity text NOT NULL CHECK (severity IN ('critical','warn','info')),
  title text NOT NULL CHECK (length(title) <= 120), detail text CHECK (length(detail) <= 600),   -- redacted at write
  payload jsonb NOT NULL DEFAULT '{}'::jsonb,
  raised_at timestamptz NOT NULL DEFAULT now(), last_seen_at timestamptz NOT NULL DEFAULT now(),
  sla_policy text, sla_due_at timestamptz, sla_paused_ms bigint NOT NULL DEFAULT 0,
  state text NOT NULL DEFAULT 'open' CHECK (state IN ('open','in_progress','pending_cosign','waiting_client','snoozed',
                                                      'resolved','superseded')),
  claimed_by uuid REFERENCES users(id), claimed_at timestamptz, snoozed_until timestamptz, snooze_reason text,
  resolution text CHECK (resolution IN ('approved','edited_approved','rejected','taken_over','asked_client','auto_cleared',
                                        'superseded','dismissed')),
  resolution_reason text, resolved_by uuid REFERENCES users(id), resolved_at timestamptz,
  source_event_id text);
CREATE UNIQUE INDEX needs_a_look_open_key ON needs_a_look_items (provider_id, dedupe_key)
  WHERE state IN ('open','in_progress','pending_cosign','waiting_client','snoozed');
CREATE INDEX needs_a_look_queue_idx ON needs_a_look_items (provider_id, state, priority, sla_due_at);

CREATE TABLE oncall_shifts (                          -- weekly rotation per provider (provider_id NULL = Ever Ops's own rotation)
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  provider_id uuid REFERENCES providers(id),
  person_id uuid REFERENCES people(id), staff_user_id uuid REFERENCES users(id),
  role text NOT NULL CHECK (role IN ('primary','secondary')),
  shift tstzrange NOT NULL,
  CHECK (num_nonnulls(person_id, staff_user_id) = 1),
  EXCLUDE USING gist (provider_id WITH =, role WITH =, shift WITH &&));

CREATE TABLE report_schedules (                       -- daily report per engagement: send time and channels
  engagement_id uuid PRIMARY KEY REFERENCES engagements(id),
  provider_id uuid NOT NULL REFERENCES providers(id), org_id uuid NOT NULL REFERENCES organizations(id),
  send_at_local time NOT NULL DEFAULT '18:00', timezone text NOT NULL, channels jsonb NOT NULL DEFAULT '[]'::jsonb,
  enabled boolean NOT NULL DEFAULT true, updated_at timestamptz NOT NULL DEFAULT now());

CREATE TABLE engagement_notes (                       -- operators' internal notes (pinned notes feed hand-overs); never shown to customers
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  engagement_id uuid NOT NULL REFERENCES engagements(id),
  provider_id uuid NOT NULL REFERENCES providers(id), org_id uuid NOT NULL REFERENCES organizations(id),
  instance_id uuid REFERENCES agent_instances(id),
  author_user_id uuid NOT NULL REFERENCES users(id), body_md text NOT NULL, pinned boolean NOT NULL DEFAULT false,
  created_at timestamptz NOT NULL DEFAULT now(), archived_at timestamptz);

CREATE TABLE operator_availability (                  -- leave and coverage (console §8.3); feeds operator_slots generation
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  provider_id uuid NOT NULL REFERENCES providers(id),
  person_id uuid NOT NULL REFERENCES people(id),
  period tstzrange NOT NULL,
  kind text NOT NULL CHECK (kind IN ('leave','sick','training','other')),
  coverage_operator_person_id uuid REFERENCES people(id), engagement_id uuid REFERENCES engagements(id),
  note text, created_by uuid REFERENCES users(id), created_at timestamptz NOT NULL DEFAULT now());

CREATE TABLE notification_prefs (                     -- per user (customers, provider members, staff): event × channel, quiet hours
  user_id uuid PRIMARY KEY REFERENCES users(id),
  events jsonb NOT NULL DEFAULT '{}'::jsonb,           -- {<event>: {in_app, email, slack}}
  daily_report jsonb NOT NULL DEFAULT '{"enabled": true}'::jsonb,
  quiet_hours jsonb, updated_at timestamptz NOT NULL DEFAULT now());

-- customer app and API (customer-app spec §6, §11, §13; api-spec §5)
CREATE TABLE notifications (                          -- the in-app bell
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  user_id uuid NOT NULL REFERENCES users(id), org_id uuid REFERENCES organizations(id), provider_id uuid REFERENCES providers(id),
  kind text NOT NULL, title text NOT NULL, body text, url text,
  dedupe_key text, created_at timestamptz NOT NULL DEFAULT now(), read_at timestamptz);
CREATE INDEX notifications_unread_idx ON notifications (user_id, created_at DESC) WHERE read_at IS NULL;

CREATE TABLE support_requests (                       -- "Request a change" / "Contact Ever Ops"
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  org_id uuid NOT NULL REFERENCES organizations(id), provider_id uuid REFERENCES providers(id),
  engagement_id uuid REFERENCES engagements(id),
  kind text NOT NULL CHECK (kind IN ('staff_change','memory_export','platform','other')),
  routed_to text NOT NULL CHECK (routed_to IN ('provider','ever_ops')),
  message text NOT NULL, status text NOT NULL DEFAULT 'open' CHECK (status IN ('open','in_progress','done','declined')),
  owner_user_id uuid REFERENCES users(id), created_by uuid NOT NULL REFERENCES users(id),
  created_at timestamptz NOT NULL DEFAULT now(), updated_at timestamptz NOT NULL DEFAULT now());

CREATE TABLE exports (                                -- customer data and diary exports (zip/CSV/JSON in Ever Ops's object storage); NOT the
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(),      --   workspace export, which is Ever One's (agent_instances.workspace_export_id)
  org_id uuid NOT NULL REFERENCES organizations(id), instance_id uuid REFERENCES agent_instances(id),
  kind text NOT NULL CHECK (kind IN ('org_full','diary')), params jsonb NOT NULL DEFAULT '{}'::jsonb,
  status text NOT NULL DEFAULT 'queued' CHECK (status IN ('queued','building','ready','failed','expired')),
  progress_pct int NOT NULL DEFAULT 0, object_key text, expires_at timestamptz,
  requested_by uuid NOT NULL REFERENCES users(id), created_at timestamptz NOT NULL DEFAULT now(), ready_at timestamptz);

CREATE TABLE analytics_events (                       -- own-DB copy before PostHog (13-month retention)
  id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  distinct_id uuid,                                    -- the user id; NULL after an opt-out
  anon_id text, org_id uuid, name text NOT NULL, props jsonb NOT NULL DEFAULT '{}'::jsonb,   -- props allow-listed, no PII
  path text, locale locale_code, at timestamptz NOT NULL, forwarded_at timestamptz);
CREATE INDEX analytics_events_unforwarded_idx ON analytics_events (id) WHERE forwarded_at IS NULL;

CREATE TABLE webhook_endpoints (                      -- outbound Standard Webhooks of customers (§5.5) and providers (§5A.1)
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  org_id uuid REFERENCES organizations(id), provider_id uuid REFERENCES providers(id),
  url text NOT NULL CHECK (url LIKE 'https://%'), events text[] NOT NULL,
  secret_ciphertext bytea NOT NULL, kek_version int NOT NULL,   -- under the connectors KEK; the raw secret is shown once
  status text NOT NULL DEFAULT 'active' CHECK (status IN ('active','disabled')), consecutive_failures int NOT NULL DEFAULT 0,
  created_by uuid NOT NULL REFERENCES users(id), created_at timestamptz NOT NULL DEFAULT now(), disabled_at timestamptz,
  CHECK (num_nonnulls(org_id, provider_id) = 1));

CREATE TABLE webhook_deliveries (
  id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
  endpoint_id uuid NOT NULL REFERENCES webhook_endpoints(id), outbox_id text NOT NULL,
  event_type text NOT NULL, attempts int NOT NULL DEFAULT 0, next_attempt_at timestamptz,
  last_status int, delivered_at timestamptz, given_up_at timestamptz,
  UNIQUE (endpoint_id, outbox_id));

CREATE TABLE instance_instructions (                  -- the customer's extra instructions per instance (operator reviews before use)
  instance_id uuid NOT NULL REFERENCES agent_instances(id),
  version int NOT NULL CHECK (version > 0),
  org_id uuid NOT NULL REFERENCES organizations(id), provider_id uuid NOT NULL REFERENCES providers(id),
  text text NOT NULL CHECK (length(text) <= 4000),
  status text NOT NULL DEFAULT 'pending_review' CHECK (status IN ('pending_review','active','rejected','superseded')),
  authored_by uuid NOT NULL REFERENCES users(id), reviewed_by_person_id uuid REFERENCES people(id),
  created_at timestamptz NOT NULL DEFAULT now(), reviewed_at timestamptz,
  PRIMARY KEY (instance_id, version));

-- staff admin (admin spec §4A, §8)
CREATE TABLE provider_applications (                  -- the public application form; its own table, not a provider status
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  agency_name text NOT NULL, website_url text NOT NULL, country char(2) NOT NULL,
  contact_name text NOT NULL, work_email citext NOT NULL, team_size text,
  what_they_sell text[] NOT NULL CHECK (what_they_sell <@ ARRAY['agents','humans','teams']::text[]),
  integrates_via text NOT NULL CHECK (integrates_via IN ('ever_now_only','direct_only','ever_now_and_direct')),
  consent jsonb NOT NULL, email_verified_at timestamptz,
  status text NOT NULL DEFAULT 'new' CHECK (status IN ('new','invited','declined','withdrawn')),
  decided_by uuid REFERENCES users(id), decided_at timestamptz, decline_reason text,
  provider_id uuid REFERENCES providers(id),           -- set by "Invite to onboard"
  anonymised_at timestamptz,                           -- contact PII overwritten 12 months after close
  created_at timestamptz NOT NULL DEFAULT now(), updated_at timestamptz NOT NULL DEFAULT now());
ALTER TABLE providers ADD CONSTRAINT providers_application_fk FOREIGN KEY (application_id) REFERENCES provider_applications(id);

CREATE TABLE tiers (                                  -- platform tiers; prices are Ever Now's
  tier tier PRIMARY KEY, label jsonb NOT NULL, trial_eligible boolean NOT NULL DEFAULT true,   -- every tier
  default_token_budget_usd_per_hour numeric(10,2), operator_ratio_target int, default_size_class text,
  updated_by uuid REFERENCES users(id), updated_at timestamptz NOT NULL DEFAULT now());

CREATE TABLE slas (                                   -- default SLA rows per tier; providers may tighten (provider_id set), never loosen
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  tier tier NOT NULL, provider_id uuid REFERENCES providers(id),
  chat_ack_s int NOT NULL, review_window_min int NOT NULL, response_min int NOT NULL,
  business_hours jsonb NOT NULL, holiday_calendar text,
  updated_by uuid REFERENCES users(id), updated_at timestamptz NOT NULL DEFAULT now(),
  UNIQUE (tier, provider_id));

CREATE TABLE moderation_rules (                       -- what needs Ever Ops moderation (no price rules: prices are not moderated)
  key text PRIMARY KEY,                                -- 'first_publication', 'title_change', 'team_composition', 'switch_to_automated'
  enabled boolean NOT NULL DEFAULT true, params jsonb NOT NULL DEFAULT '{}'::jsonb,
  auto_approve_internal boolean NOT NULL DEFAULT true, turnaround_hours int NOT NULL DEFAULT 16,
  updated_by uuid REFERENCES users(id), updated_at timestamptz NOT NULL DEFAULT now());

CREATE TABLE flags (                                  -- feature flags (admin /settings/flags)
  key text PRIMARY KEY CHECK (key ~ '^[a-z_]+\.[a-z_]+$'),   -- 'auth.staff_magic_link', 'gauzy.sync' (off by default)
  description text NOT NULL, owner text NOT NULL,
  values jsonb NOT NULL DEFAULT '{"dev": false, "stage": false, "prod": false}'::jsonb,
  rules jsonb NOT NULL DEFAULT '{}'::jsonb,            -- org / provider allow-lists, percentage by stable hash
  expires_on date, updated_by uuid REFERENCES users(id), updated_at timestamptz NOT NULL DEFAULT now());

CREATE TABLE platform_settings (                      -- staff-editable config constants, every change audited: payout cadence and
  key text PRIMARY KEY, value jsonb NOT NULL,          --   holdback (identical for every provider), approval expiries (24 h actions, 7 d
  updated_by uuid REFERENCES users(id), updated_at timestamptz NOT NULL DEFAULT now());   --   plans), retention default, slot horizon …

CREATE TABLE pending_actions (                        -- two-person confirmations (admin §9; destroy inside retention, payouts, deletions)
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
  action text NOT NULL, target_kind text NOT NULL, target_id text NOT NULL, payload jsonb NOT NULL,
  requested_by uuid NOT NULL REFERENCES users(id), requested_at timestamptz NOT NULL DEFAULT now(), reason text NOT NULL,
  confirmed_by uuid REFERENCES users(id), confirmed_at timestamptz,
  status text NOT NULL DEFAULT 'pending' CHECK (status IN ('pending','confirmed','rejected','expired','executed')),
  expires_at timestamptz NOT NULL,
  CHECK (confirmed_by IS NULL OR confirmed_by <> requested_by));

-- Ever Now and integrations
CREATE TABLE listing_push (                           -- a provider-entered listing value pushed to Ever Now on its behalf, open until
  id uuid PRIMARY KEY DEFAULT gen_random_uuid(),      --   Ever Now accepts it and the mirror shows what Ever Now stored (integrations §1.5)
  provider_id uuid NOT NULL REFERENCES providers(id),
  ever_now_profile_link_id uuid NOT NULL REFERENCES ever_now_profile_links(id),
  values jsonb NOT NULL,                               -- {price, blocks[], billing_mode, member_rates, trial{offered, hours}, …}
  entered_by uuid NOT NULL REFERENCES users(id), entered_at timestamptz NOT NULL DEFAULT now(),
  status text NOT NULL DEFAULT 'pending' CHECK (status IN ('pending','accepted','rejected','superseded')),
  closed_at timestamptz, ever_now_response jsonb);

CREATE TABLE provider_integrations (                  -- per-provider connector settings (secrets in OpenBao / ciphertext, never here)
  provider_id uuid NOT NULL REFERENCES providers(id),
  kind text NOT NULL CHECK (kind IN ('gauzy','posthog','slack_ops')),   -- 'gauzy': direct engagements only, off by default
  settings jsonb NOT NULL,                             -- gauzy: {base_url, tenant_id, organization_id}; slack_ops: the provider's internal workspace
  secret_ref text, enabled boolean NOT NULL DEFAULT false,
  updated_by uuid REFERENCES users(id), updated_at timestamptz NOT NULL DEFAULT now(),
  PRIMARY KEY (provider_id, kind));
```

**Plugin schema `gateway`** (the connector gateway's own tables, owned by
[connector-gateway-spec §3.1](connector-gateway-spec.md#31-tables-all-have-created_atupdated_at),
migrated as the gateway's plugin set, not counted below; as built they live in `public`, created by
`20261101003300_gateway.sql`, with `connection_states` in place of `gw_outbox`): `provider_apps`, `agent_identities`, `provider_freezes`,
`actor_identities`, `thread_bindings`, `gw_events`, `gw_event_deliveries`, `gw_actions`, `gw_dead_letters`,
`raw_payloads`, `gw_outbox` (11). `connections`, `connection_secrets` and `routes` are **core** (§4.5); the gateway
reads them. `approvals`, `audit_events` and `needs_a_look_items` are core too.

---

## 5. Table count and grouping

| Group | Tables | Count |
|---|---|---|
| Infrastructure (Ever Now) | `ops_outbox`, `ops_topic_seq`, `ops_job`, `ops_rail_call`, `webhook_inbox`, `mail_outbox` | 6 |
| Ledger (Ever Now) | `ledger_account`, `ledger_entry`, `ledger_posting`, `ledger_idempotency` | 4 |
| Identity & tenancy | `users`, `identities`, `organizations`, `providers`, `provider_members`, `provider_invitations`, `memberships`, `invitations`, `auth_sessions`, `login_tokens`, `api_keys`, `staff_scope_grants`, `user_totp`, `user_recovery_codes`, `billing_profiles` (billing day/week, statement recipients) | 15 |
| Catalogue | `people`, `catalog_categories`, `agent_profiles`, `agent_releases`, `teams`, `team_members`, `profile_technologies`, `ever_now_price_mirror`, `availability`, `operator_slots`, `operator_certifications`, `catalog_sync`, `ever_now_profile_links` | 13 |
| Engagements, gate, slots | `leads`, `handoff_tokens`, `engagements`, `engagement_members`, `waiver_acceptances`, `deploy_consents`, `slot_bookings` | 7 |
| Fleet | `machines` (Ever One mirror), `agent_instances`, `instance_state_transitions`, `enrollment_tokens`, `assignments` | 5 |
| Connectivity | `connections`, `connection_secrets`, `routes` | 3 |
| Work | `tasks`, `task_events`, `sessions`, `approvals` | 4 |
| Diary | `work_diary_entries`, `daily_reports` | 2 |
| Metering | `meter_events`, `meter_boot_anchors`, `meter_dirty`, `meter_anomalies`, `working_intervals`, `incidents`, `billable_minutes`, `team_hour_buckets` (= the billing spec's `team_billable_minutes`), `billing_days` | 9 |
| Pools, usage out, payouts | `entitlement_pools`, `trial_applications`, `trial_grants`, `trial_blocked_domains`, `pool_pins`, `pool_consumptions`, `usage_reports`, `usage_statements`, `usage_statement_lines`, `billing_caps`, `billing_notifications`, `human_time_entries`, `external_hours`, `billing_adjustments`, `billing_disputes`, `settlement_statements` (Ever Works), `ever_now_payout_import`, `ever_now_payout_lines`, `platform_usage_charges`, `provider_payout_accounts`, `payout_statements`, `provider_usage_invoices`, `accounting_periods`, `reconciliation_runs`, `tax_rules` (provider usage invoices), `fx_rates`, `stripe_transfer_import`, `gauzy_links`, `gauzy_week_totals` | 29 |
| Costs & audit | `llm_usage_hourly`, `platform_cost_hours` (evidence, `CostReportRow` columns), `operator_cost_rates`, `audit_events` | 4 |
| Catalogue media, facets, revisions, legal | `media_assets`, `tech_categories`, `technologies`, `entity_revisions`, `legal_versions`, `legal_acceptances` | 6 |
| Legacy import | `legacy_import_runs`, `legacy_import_raw`, `legacy_id_map` | 3 |
| Operations, notifications, settings (§4.13) | console: `needs_a_look_items`, `oncall_shifts`, `report_schedules`, `engagement_notes`, `operator_availability`, `notification_prefs`; customer: `notifications`, `support_requests`, `exports`, `analytics_events`, `webhook_endpoints`, `webhook_deliveries`, `instance_instructions`; admin: `provider_applications`, `tiers`, `slas`, `moderation_rules`, `flags`, `platform_settings`; `pending_actions`, `listing_push`, `provider_integrations` | 22 |
| **Core total** | | **132** |
| Plugin schema `gateway` (connector-gateway spec §3.1; not in the core count) | `provider_apps`, `agent_identities`, `provider_freezes`, `actor_identities`, `thread_bindings`, `gw_events`, `gw_event_deliveries`, `gw_actions`, `gw_dead_letters`, `raw_payloads`, `gw_outbox` | 11 |
| Plugin schema `p_payments_stripe` (built on Ever Now's: Connect payouts only, D9) | `event`, `payee` — no buyer tables (`customer`, `customer_pending`, `instrument`, `hosted_session`) | 2 |
| Views | `weekly_instance_minutes`, `engagement_day_minutes` (usage-report minutes per engagement per day), `purchases_in` (Ever Now purchase pools with their Ever Now ids), `machine_cost_hourly`, `team_member_day_minutes` (per_member rollup), materialized `margin_instance_hour` (billing spec §13.1; grouped by provider too), `provider_catalog_feed` (the catalogue read API's source, §11 item 23) | 7 |
| Not in Ever Ops (agency site content, §4.11 note) | `project_categories`, `tags`, `case_studies` (+4 link tables), `testimonials`, `company_logos`, `jobs`, `job_applications`, `packages`, `team_stats`, `footer_products`, `nav_links`, `pages_meta`, `redirects` | (17) |

---

## 6. ER overview (text)

```
providers 1─* provider_members *─1 users ─0..1 people ; providers 1─* people, agent_profiles, teams (supply side)
providers 1─* platform_usage_charges ; providers 1─* provider_payout_accounts 1─* payout_statements ; providers 1─* provider_usage_invoices (CMU-)
users 1─* identities (issuer rauthy | ever_id | magic_link)
organizations 1─* memberships *─1 users            (demand side; one user may be in both)
organizations 1─* api_keys, invitations, connections, leads(0..1) ; providers 1─* api_keys (ops_prov_)
teams 1─* team_members *─1 people | agent_profiles  (one provider per team) ; team_members *─0..1 people (operator_person_id, operated agents)
agent_profiles | people | teams 1─0..1 ever_now_profile_links 1─* catalog_sync(target ever) ; ever_now_profile_links 1─* ever_now_price_mirror (versions)
people 1─* operator_slots ; slot_bookings *─* operator_slots (operator_slot_ids) ; slot_bookings ─→ engagements | trial_grants
handoff_tokens (agency_handoff | ever_now_activation | everworks_link | trial_lead) ─→ organizations, engagements, leads
organizations 1─* engagements *─1 providers ; engagements *─0..1 teams ; engagements *─0..1 ever_now_profile_links
engagements 1─* waiver_acceptances (gate_mode provider_decides | no_gate) ; engagements 1─* deploy_consents (no_gate standing deploy approval)
engagements 1─* agent_instances *─1 agent_profiles 1─* agent_releases ; agent_instances *─0..1 team_members (team_member_ref)
                      │                 │  └─*1 machines (Ever One mirror) ; agent_instances 1─* assignments *─1 people(operator, same provider)
                      └─* engagement_members *─1 people (humans)
agent_instances 1─* routes *─1 connections 1─1 connection_secrets ; agent_instances 1─* tasks 1─* task_events ; 1─* approvals ; 1─* sessions
agent_instances 1─* meter_events → (fold) working_intervals → (rollup) billable_minutes ─(day)─ billing_days
team_rate engagements: member billable_minutes + team_lead human_time_entries → (union) team_hour_buckets ─(day)─ billing_days
per_member engagements: billable_minutes (billed_via team_member) → team_member_day_minutes ─(day)─ billing_days
human engagements (kind human): human_time_entries → billable_minutes (person) ─(day)─ billing_days → usage_reports (human minutes)
Ever Now events (time.slot_won, sale_type auction | buy_now) → entitlement_pools (ever_now_slot, keyed by slot_id; view purchases_in) *─0..1 engagements
trial.applied → trial_applications ; time.slot_won (sale_type trial) → trial_grants 1─1 entitlement_pools (trial)
organizations × providers 1─* entitlement_pools ; pools 1─* pool_pins *─1 agent_instances ; pools 1─* pool_consumptions
billable_minutes | team_hour_buckets ─(allocate)─ pool_consumptions ; engagement_day_minutes ─(day)─ usage_reports → Ever Now
billing_days *─0..1 usage_reports ; organizations × providers 1─* usage_statements 1─* usage_statement_lines
incidents ─(time overlap, scope)─ working_intervals
ever_now_payout_import 1─* ever_now_payout_lines ─(slot_id)─ entitlement_pools | trial_grants ; settlement_statements (Ever Works)
providers 1─* provider_applications (0..1) ; providers 1─* needs_a_look_items, oncall_shifts, operator_availability, provider_integrations, listing_push
provider payables (ledger) → payout_statements (− Ever One usage at cost, holdbacks, clawbacks) → Stripe transfer ; provider_usage_invoices
entitlement_pools, pool_consumptions, usage_reports, payout_statements ──(reference strings + ledger_entry.pool_ref)── ledger_entry 1─* ledger_posting *─1 ledger_account
people *─* agent_profiles via operator_certifications ; agent_profiles/people/teams *─* technologies via profile_technologies
technologies *─1 tech_categories ; catalogue rows 1─* entity_revisions
gauzy_links (per provider, direct engagements only) ─(local_kind, local_id)─ orgs, engagements, instances, people, time logs
legacy_id_map ─(strapi document)→ imported catalogue row ; legacy_import_raw keeps every exported row of the imported types
```

The ledger deliberately has **no foreign keys** into domain tables (Ever Now design: "the ledger must not
depend on any of them"); the link is the `reference` string format of billing spec §6.3 plus the `pool_ref` /
`provider_id` dimensions on `ledger_entry`. Ever Ops books **no buyer revenue and no fee**: an Ever Now purchase
posts `ever.import` (Dr `asset:recv:ever` net · Dr `exp:channel_fee:ever` Ever Now's seller fee · Cr
`liab:prepaid:<org>:<pool>` gross); day close posts `usage.recognize` into the pass-through
`rev:provider_services:<p>:…` accounts and, in the same transaction, `usage.split` to `exp:channel_fee:ever` (the fee
share) and `provider:payable:<p>` (with `holdback.withhold`); the $9 trial fee posts `trial.verification_fee` straight
to the provider's payable; Ever Now's remittance posts `ever.payout` (rail `ever_now`); refunds and disputes post
`ever.refund`, `purchase.revoke`, `ever.clawback` / `provider.clawback`; Ever One usage at cost posts `usage.recharge`;
a payout posts `provider.payout` (rail `stripe_connect`). Minutes are memo postings in `MIN` (`ever.import_min`,
`usage.consume`, `direct.consume`, …). Account names follow the billing spec §6.2.

---

## 7. Migration plan

**Runner:** the `sqlx` migrator embedded in `crates/db` (`MIGRATOR`, `crates/db/src/lib.rs`): ordered, checksummed
(an applied migration that changed is refused), under a Postgres advisory lock — two runs at once cannot race. Core
migrations live in `crates/db/migrations/`; plugin migration sets (`crates/plugins/<plugin>/migrations/`, registered
through the plugin's `migrations()`) are not built, so the core set is the only one. `ever-ops-admin migrate` applies
pending migrations as `ever_ops_owner`, on a database that already holds data only with `--i-have-a-backup`; the
server checks at boot that the database is at its head and refuses to start otherwise. **Migrations are immutable
once applied anywhere, comments included** — corrections are new files. File name
`YYYYMMDDHHMMSS_<snake_name>.sql`.

| # | File | Contents |
|---|---|---|
| 1 | `20261101000000_core_preflight.sql` | assert `btree_gist`, `citext` exist (created here when the role may, else beforehand by the database admin, D2; `DO $$ … RAISE EXCEPTION` if missing); create functions `set_updated_at`, `refuse_mutation` |
| 2 | `20261101000100_core_enums.sql` | every `CREATE TYPE` of §2; `check_tr_locales()` |
| 3 | `20261101000200_core_outbox_jobs.sql` | §3.1 (`ops_outbox`, `ops_topic_seq`, `ops_job`) |
| 4 | `20261101000300_core_rail_calls.sql` | `ops_rail_call` (Ever Now rail dispatch + resolution winner) |
| 5 | `20261101000400_core_ledger.sql` | §3.3 incl. all Ever Now triggers and the `provider_id`/`org_id` account columns; `ledger_entry_period_open` is created in `20261101001300_accounting_guard.sql` (needs `accounting_periods`) |
| 6 | `20261101000500_core_inbox_mail.sql` | `webhook_inbox`, `mail_outbox` |
| 7 | `20261101000600_identity_tenancy.sql` | §4.1 (`users`, `identities`, `organizations`, `providers`, `provider_members`, `provider_invitations`, …) except the `users.person_id` / `provider_members.person_id` FKs; `app_org_ids()`, `app_provider_ids()`; trigger keeping `users.rauthy_sub` / `ever_id_sub` in step with `identities` |
| 8 | `20261101000700_catalog.sql` | §4.2 incl. `teams`, `team_members` (managed / operator / mirrored rates), `ever_now_price_mirror`, `operator_slots`, `ever_now_profile_links` (adds `users_person_fk`, `provider_members_person_fk`, `agent_profiles_release_fk`, same-provider triggers, `teams_publishable()`, `price_mirror_sync_team()`); `profile_technologies` FK to `technologies` deferred to `20261101001500_catalogue_media.sql` |
| 9 | `20261101000800_commercial.sql` | §4.3 incl. `handoff_tokens`, `engagements` (gate mode, deploy envs, retention), `waiver_acceptances`, `deploy_consents`, `slot_bookings` (their `legal_versions` FKs are added in `20261101001500_catalogue_media.sql`, the `trial_grants` FK in `20261101001200_pools_usage_payouts.sql`) |
| 10 | `20261101000900_fleet_connectivity.sql` | §4.4, §4.5 (incl. `connection_secrets`) |
| 11 | `20261101001000_work_diary.sql` | §4.6, §4.7 |
| 12 | `20261101001100_metering.sql` | §4.8 incl. `team_hour_buckets`, immutability triggers and the views (`weekly_instance_minutes`, `team_member_day_minutes`, `engagement_day_minutes`) |
| 13 | `20261101001200_pools_usage_payouts.sql` | §4.9 (`entitlement_pools` … `gauzy_week_totals`: pools, consumptions, `usage_reports`, `usage_statements`, `ever_now_payout_import`, `payout_statements`, `provider_usage_invoices`, `stripe_transfer_import`) and the view `purchases_in`; FK `billing_days.reported_in`, FK `slot_bookings.trial_grant_id`; trigger `ledger_entry_names_its_provider()` |
| 14 | `20261101001300_accounting_guard.sql` | `ledger_entry_period_open()` trigger; inserts the current and next `accounting_periods` rows as `open`/`closing` per the close runbook |
| 15 | `20261101001400_costs_audit.sql` | §4.10 (incl. `platform_cost_hours`) |
| 16 | `20261101001500_catalogue_media.sql` | §4.11 (`media_assets`, `tech_categories`, `technologies`, `entity_revisions`, `legal_versions`, `legal_acceptances`), then `profile_tech_fk`, the media FKs of §4.1/§4.2 and the `legal_versions` FKs of `waiver_acceptances` / `deploy_consents` |
| 17 | `20261101001600_legacy_import.sql` | §4.12 |
| 17a | `20261101001650_operations_settings.sql` | §4.13 (console, customer, admin, `pending_actions`, `listing_push`, `provider_integrations`; FK `providers.application_id`) |
| 18 | `20261101001700_rls.sql` | §3.4 policies (customer / shared / provider / catalogue) per the §8 "RLS" column; grants to the four roles |
| 19 | `20261101001800_report_views.sql` | `margin_instance_hour` materialized view + unique index `(instance_id, hour_bucket)` for concurrent refresh; `provider_catalog_feed` view |
| P1 | `crates/plugins/payouts-stripe-connect/migrations/…_connect_schema.sql` | built on Ever Now's `20260902130000_stripe_schema.sql`: `event` and `payee` only (schema `p_payments_stripe`); no instrument tables (D9) |
| G1… | `crates/plugins/gateway/migrations/` | schema `gateway` (connector-gateway spec §3.1) |

As built, the set continues after #19 with one file per feature, from `20261101001900_api_auth.sql` to
`20261101003600_ever_now_at_handle_urls.sql`; the gateway's tables (G1) are the core migration
`20261101003300_gateway.sql`, and P1 is not built.

Test: `crates/integration-tests/tests/migrations.rs` applies the set to an empty database and to a database at an
earlier head that holds data (upgrade path, compared with a fresh migrate); `ledger_constraints.rs` and `tenancy.rs`
run the ledger integrity and RLS tests. The RLS suite seeds **two providers and two customer orgs**
and proves for every tenant table that a member of provider A (or org A) reads and writes nothing of
provider B (or org B), that a shared row is visible to its org and its provider and to nobody else, and
that a draft catalogue row of provider A is invisible to provider B and to the public role.

---

## 8. Row-level notes, soft delete and retention per table

"RLS" names the §3.4 policy shape: **customer** (`org_id`), **shared** (`org_id` OR `provider_id`),
**provider** (`provider_id`), **catalogue** (published+approved for all, drafts for the owner). Retention
"∞" means kept for the life of the business (accounting and evidence); rows are never removed, and nothing
outside the purges listed here is purged without an explicit retention decision.

| Table(s) | RLS | Soft delete | Retention |
|---|---|---|---|
| organizations, memberships, invitations | customer (orgs: `id`) | `archived_at` / `revoked_at` | ∞; invitations 90 days after expiry → pseudonymise e-mail |
| providers | catalogue-style on `id`: `status = 'active'` rows readable by all (the public `ProviderCard`), the full row and writes only for its own members | status `offboarded` / `archived_at` | ∞; declined/withdrawn applications: applicant PII anonymised 12 months after close (`anonymised_at`) |
| provider_members, provider_invitations, provider_payout_accounts, ever_now_profile_links, operator_slots | provider | `archived_at` / `revoked_at` / status `closed` / slot state | ∞; provider invitations as customer invitations |
| platform_usage_charges | provider | none (append) | ∞ (≥ 10 years) |
| waiver_acceptances, deploy_consents, slot_bookings | shared | `withdrawn_at` / booking state | ∞ (consent evidence) |
| identities | no (own user via app; staff for linking conflicts) | `revoked_at` | ∞ |
| api_keys | customer or provider (by which key is set) | `revoked_at` | ∞ |
| users, auth_sessions, login_tokens | no (own user only via app) | `archived_at`; sessions `revoked_at` | sessions/tokens 90 days after expiry (purge job) |
| staff_scope_grants, user_totp, user_recovery_codes | no | `revoked_at` | ∞ |
| people, agent_profiles, agent_releases, teams, team_members, ever_now_price_mirror, availability, catalog_sync, operator_certifications | catalogue (certifications, sync: provider) | `archived_at`, `publication`, `moderation` | ∞ |
| catalog_categories, tech_categories, technologies, media_assets (platform), legal_versions | no (public read, staff write) | `archived_at` / `publication` | ∞ |
| leads, handoff_tokens | provider (NULL provider → staff only) | status `lost`/`spam`; tokens expire | applicant PII anonymised 12 months after the lead closed or on request (`anonymised_at`); redeemed/expired tokens kept (hash only) |
| engagements, engagement_members, agent_instances, assignments, routes | shared | `archived_at` / `ended_at` | ∞ (rows only); client data lives in client tools / memory repo / the workspace export, kept `retention_days` (7–180, default 30) and then wiped; agent machines are destroyed only after a verified export |
| connections | customer (a provider sees connection metadata of its engagements through the API, never the row) | `revoked_at` | ∞ |
| tasks, task_events, approvals, sessions, work_diary_entries, daily_reports | shared | none (append) | ∞ for metadata; `task_events.payload` message bodies pseudonymised 24 months after engagement end |
| meter_*, working_intervals, billable_minutes, team_hour_buckets, billing_days | shared (meter_* via instance → app checks) | none, append-only | ∞ — billing evidence (BG Accountancy Act: 10 years minimum) |
| incidents | no (staff; provider-scoped incidents readable by that provider through the API) | none | ∞ |
| entitlement_pools, pool_pins, pool_consumptions, usage_reports, usage_statements (+ lines), billing_adjustments, billing_disputes, trial_applications, trial_grants | shared | none | ∞ (≥ 10 years); trial applicant PII anonymised 12 months after close (`anonymised_at`) |
| ledger_*, payout_statements, provider_usage_invoices, settlement_statements, ever_now_payout_import (+ lines), stripe_transfer_import | staff only (a provider reads its payout statements, usage invoices and settlements through the API) | none | ∞ (≥ 10 years) |
| audit_events | org-scoped read for customers, provider-scoped read for providers | none | ∞ |
| connection_secrets | none for `ever_ops_app` (gateway / worker role only) | rows kept, ciphertext rotated | until the connection is revoked + 30 days, then crypto-shredded (KEK) |
| needs_a_look_items, oncall_shifts, operator_availability, report_schedules, engagement_notes, listing_push, provider_integrations | provider (engagement-bound rows: shared without customer read for `engagement_notes`) | state / `archived_at` | ∞ (resolved items shown 90 days) |
| notifications, notification_prefs | own user via the app | `read_at` | 13 months |
| support_requests, exports, instance_instructions, webhook_endpoints, webhook_deliveries | customer (provider rows of `webhook_endpoints`: provider; `support_requests` routed to a provider: shared) | status | exports: files expire (24 h links), rows ∞; deliveries 90 days |
| analytics_events | no (worker) | `distinct_id` nulled on opt-out | 13 months |
| provider_applications, tiers, slas, moderation_rules, flags, platform_settings, pending_actions | no (staff routes; providers read their own SLA rows through the API) | status | ∞; application PII anonymised 12 months after close |
| platform_cost_hours | provider (own margin) + staff | none | ∞ |
| llm_usage_hourly, operator_cost_rates | provider (own margin) + staff | none | ∞ |
| entity_revisions, legal_acceptances | catalogue owner / customer or provider | none (append) | ∞ |
| ops_job, ops_outbox, webhook_inbox, mail_outbox | no | none | completed > 90 days → archive to Ever Ops's object storage |
| legacy_import_* | no | none | ∞ (the zero-loss proof) |

Job applications are agency website content (§4.11 note). The applicant-PII rule (anonymise in place 12 months
after close) applies to Ever Ops's own applicant rows above.

---

## 9. Seed data (`ever-ops-admin seed --set <name>`, idempotent upserts from `crates/db/seeds/*.sql`)

Seeds are data, not migrations (after seeding, the rows change through the admin and the provider portal). Each upsert
is keyed by a natural key (`slug`, `(provider, subject_kind, subject_ref, valid_from)`), so re-running is a no-op. Every
catalogue seed below belongs to provider **`sample-agency`** (a made-up agency for local and demo use); nothing else in
the seed set is Sample Agency-specific.

0. **`providers`**: `sample-agency` — display name "Sample Agency", legal name per the operations terms, country `BG`,
   kind `internal` (catalogue auto-approval only — **same fees as every provider**), status `active`,
   `onboarding_source = 'seed'`, `integrates_via = 'ever_now_only'` (sample-agency.example.com never calls the listing /
   hand-off API), `website_url = 'https://sample-agency.example.com'` (the "operated by" link), `site_origins = '{}'`
   (no direct embed or hand-off; other agencies fill theirs), `github_org = 'sample-agency'` (the agent-repo org), a
   `provider_integrations` row `gauzy` = its Gauzy tenant (direct engagements only, **disabled** by default; Ever Now's
   connector feeds Gauzy), `ever_now_workspace_ref` (workspace / provider page handle `sample-agency`) = Sample Agency's
   Ever Now seller workspace (filled when it is linked; payee `ever_ops`) — each listed profile gets its own
   `ever_now_profile_links` row through "List on Ever Now"; `provider_members`: Rhea S. `provider_owner` + `operator`,
   the other seven humans `operator` (their users are linked on first sign-in by verified e-mail); moderation of its
   catalogue `approved` (internal provider). Its catalogue is imported (§10) and listed on Ever Now from Ever Ops.
1. **`periods`**: `accounting_periods` for the current and next month.
2. **Listing prices** (**not a table**): the provider enters its prices in Ever Now, never in Ever Ops.
   **`ever_now_price_mirror` rows are never seeded in hosted environments** — they appear when Ever Now echoes the
   listing; the `demo` set (item 12) inserts them as if mirrored.
3. **`tax_rules`** (at-cost provider usage invoices only): BG→BG 2000 bp `bg_vat`; BG→EU with valid VAT id 0 bp
   "Reverse charge — Art. 196 Directive 2006/112/EC"; BG→EU without VAT id 2000 bp; BG→NON_EU 0 bp "Outside the scope of
   EU VAT".
4. **`catalog_categories`** (platform-wide): agent: `full-stack`, `frontend`, `devops`, `qa`, `product`, `design`; human:
   `engineering`, `design`, `management`; team: `product-pod`, `mobile`, `devops`.
5. **`trial_blocked_domains`**: gmail.com, googlemail.com, outlook.com, hotmail.com, live.com, yahoo.com,
   icloud.com, me.com, proton.me, protonmail.com, gmx.com, gmx.de, mail.ru, yandex.ru, aol.com, zoho.com.
6. **`people`** (provider `sample-agency`) — the 8 humans (Sample Agency's roster, `publication = 'published'`, order as
   listed): Rhea S. (`lead_engineer`), Yuna V. (`designer`), Aino T., Otto W., Musa E., Arvid G., Cleo H., Remy D.
   (`senior_engineer`; the missing position of the last one set to "Full Stack Engineer"). All 8 `is_operator = true`,
   `sold_alone_in_ops = true`; Rhea S.'s Ever Now human profile handle is **`agency-lead`** (`now.ever.co/@agency-lead`)
   — the one handle set explicitly instead of the slug. The other 23 legacy employee rows (22 contractors + one former
   employee) come from the import as `publication = 'hidden'` — never deleted.
7. **`agent_profiles`** (provider `sample-agency`) — the 25 agents of Sample Agency's roster (name, title as `tr.en.title`, `tech_list` verbatim,
   avatar path, featured flag, `derived_from_person_id` = the contractor's imported `people` row):

| Slug | Tier | Default operator | ★ | | Slug | Tier | Default operator | ★ |
|---|---|---|---|---|---|---|---|---|
| keel-vireo | specialist | Arvid G. | ★ | | nutmeg-vole | senior | Otto W. | |
| jolt-crane | senior | Rhea S. | ★ | | copper-marten | engineer | Musa E. (+ Yuna V.) | |
| talon-rook | senior | Remy D. | | | eider-dune | lead | Rhea S. | ★ |
| ridge-osprey | engineer | Otto W. | | | velvet-avocet | senior | Aino T. | |
| spruce-newt | senior | Cleo H. | ★ | | lantern-quail | lead | Rhea S. | ★ |
| onyx-vortex | senior | Rhea S. | ★ | | pebble-alder | senior | Musa E. | |
| marble-sparrow | specialist | Rhea S. | | | kiln-thrush | engineer | Cleo H. | |
| dapple-otter | specialist | Musa E. | ★ | | ochre-vale | senior | Remy D. | |
| thistle-vane | senior | Aino T. | | | satin-drake | senior | Arvid G. | ★ |
| javelin-heron | engineer | Otto W. | | | rattan-magpie | engineer | Cleo H. | |
| inlet-tern | specialist | Rhea S. | | | anvil-torrent | engineer | Remy D. | |
| zircon-kestrel | engineer | Musa E. | | | topaz-kite | engineer | Otto W. | |
| basalt-shrike | engineer | Aino T. | | | | | | |

   `operator_certifications` rows (provider `sample-agency`) for each default operator; `agent_releases` gets a `0.0.0` placeholder
   (`status = 'blocked'`, eval report empty) until real releases are published, so no instance can start on
   an unbuilt agent. `repo_full_name = 'sample-agency/agent-<slug>'`, `repo_public = false`.
7a. **`teams`** (provider `sample-agency`; teams-spec §6; `publication =
   'published'`, `moderation = 'approved'`, `billing_mode = 'team_rate'` as the proposal pushed to Ever Now (the
   provider may switch a team to `per_member` in Ever Now; the mirror follows), `concurrency = 1`,
   `min_block_hours = 4`). Every agent member is **operated** (`managed = true`) with the operator below
   (`operator_person_id`); member rates are proposed to Ever Now with the listing and mirrored back into
   `hourly_rate_minor` for "Billed per member" (humans: their human-role rate — Lead $49, Senior $39):

| Team slug | Lead (`lead_operator_person_id`) | Members (`team_members`: kind · role · instances · operator · rate $/h) | Team rate $/h |
|---|---|---|---|
| `jigsaw-squad` | Rhea S. | Rhea S. human · lead · 49; `eider-dune` agent · engineer · 1 · op. Rhea S. · 39; `lantern-quail` agent · engineer · 1 · op. Rhea S. · 39; `dapple-otter` agent · qa · 1 · op. Musa E. · 19 | 85 |
| `lattice-pod` | Aino T. | Aino T. human · lead · 39; `jolt-crane` agent · engineer · 1 · op. Rhea S. · 29; `keel-vireo` agent · design · 1 · op. Arvid G. · 29; `marble-sparrow` agent · pm · 1 · op. Rhea S. · 29 | 69 |
| `mosaic-unit` | Musa E. | Musa E. human · lead · 39; `satin-drake` agent · engineer · 1 · op. Arvid G. · 29; `pebble-alder` agent · engineer · 1 · op. Musa E. · 29; `dapple-otter` agent · qa · 1 · op. Musa E. · 19 | 69 |
| `outpost-crew` | Otto W. | Otto W. human · lead · 39; `onyx-vortex` agent · engineer (DevOps) · 1 · op. Rhea S. · 29; `ochre-vale` agent · engineer · 1 · op. Remy D. · 29 | 59 |

   Operators are the agents' default operators of §7 (Jigsaw Squad' as written in teams-spec §6); seeding adds
   any missing `operator_certifications` row for those (operator, agent) pairs with `evidence = {"seed":
   "teams-spec §6"}` — the lead is **not** certified for agents someone else drives. `dapple-otter` sits in two teams: allowed (each engagement provisions its own instance). No
   price floor is checked.
8.–9. *Website content (packages, team stats) is seeded by the agency's own site, not by Ever Ops (§4.11 note).*
10. **`organizations`**: `sample-agency-internal` (kind `internal`, `internal_of_provider_id` = `sample-agency`) for
    dogfooding instances — Sample Agency as a customer of itself.
11. **`legal_versions`**: current platform terms, customer terms, DPA, provider agreement, trial terms
    (package refs), `publication = 'published'`.
12. **dev only** (`--set demo`): a second provider `demo-agency` (`integrates_via = 'ever_now_and_direct'`; one
    human sold alone, two agents — one operated, one **automated** with the provider's acceptance — and one mixed
    team billed `per_member`), two client orgs (one with engagements at both providers incl. a **human-only**
    direct engagement with a `direct` pool and no money, one with a `team_rate` team engagement), an Ever Now trial
    (`trial.applied` → approval → `time.slot_won` with `sale_type = trial` → grant booked into the next free operator slot),
    two Ever Now purchases (`ever_now_slot` pools, one a first block, one with a money-back refund), a
    `ever_now_payout_import` covering them, `ever_now_price_mirror` rows as if echoed by Ever Now, operator slot
    calendars for a fortnight, a `CMU-` provider usage invoice for the direct-only demo provider, one
    engagement in each gate mode (with waivers, and one standing `deploy_consents` row under `no_gate`), a pending
    buyer approval from the automated agent, an Ever Now activation token and an agency handoff token,
    `ever_now_profile_links` rows in `active` and `error`, a week of `usage_reports` (provisional and final, acked, one
    late-event adjustment version), a weekly `usage_statements` row, a month of `platform_usage_charges` and a draft
    `payout_statements` row, and
    a week of synthetic meter events (from the instance-agent simulator) so the metering, both team rollups, usage
    reports and payout golden scenarios have data in a browser.
13. **self-host** (`--set selfhost`): categories, trial blocked domains, legal versions marked "replace with your
    own", and one provider created from `EVER_OPS_SELFHOST_PROVIDER_*` env values (`onboarding_source = 'self_host'`;
    its Ever Now seller workspace, when it sells, from `EVER_OPS_EVER_NOW_*`, payee `workspace_owner`). No fee
    rules (there are none), no Sample Agency rows, no demo data.

---

## 10. Legacy import (a Strapi export → the provider's catalogue)

The tables exist; the importer is not built. The design:

Command: `ever-ops-admin import-legacy-catalog --provider <slug> <export-dir> [--dry-run]`. Input: a
Strapi 5 DTS export (`entities_*.jsonl`, `links_*.jsonl`, `schemas`, `assets/uploads`) of the agency's
CMS. **Ever Ops imports only the catalogue types** — the people, the technology facets and the files those rows use — as
that provider's catalogue. Every other Strapi type (case studies, categories, project tags, testimonials, logos,
subscription packages, jobs, applications, team stats, footer products, navigation, links, SEO, page copy,
redirects) is website content: it is imported by the site's own importer, never into Ever Ops. Algorithm:

1. Compute the export's SHA-256; create `legacy_import_runs (provider_id = <provider>)`. Re-running with the same hash is a no-op.
2. Load **every** row of the imported types, every locale, draft and published, into `legacy_import_raw`
   with its re-attached links (relations/media from `links`, ordered by `pos`). Together with the site
   importer's own raw store this keeps the zero-loss guarantee for the whole export.
3. Map the **published** rows into typed tables per §10.1 (English into `tr.en`, other locales into
   `tr.<locale>` matched by `documentId`), all with the run's `provider_id` and `moderation = 'approved'`.
   Drafts that differ from their published row are reported, not imported into typed tables.
4. Record `legacy_id_map` for every typed row; upsert by `legacy_strapi_document_id`, so a second run updates
   rather than duplicates.
5. Copy the referenced photos and icons (Strapi uploads and the site paths used by
   people/technologies) into Ever Ops's object storage (`EVER_OPS_STORAGE`, served by the media host) under `providers/<slug>/…`; create `media_assets` rows
   with `sha256` and `legacy_path`.
6. Run the parity checks (§10.2); write the report into `legacy_import_runs.report`; exit non-zero on failure.

### 10.1 Mapping

| Strapi entity | Target | Column mapping |
|---|---|---|
| `api::employee.employee` | `people` | `firstName`/`lastName` → `first_name`/`last_name`; `name` → `display_name`; `isContractor` → `kind` (`contractor`/`employee`); `description` → `tr.<l>.title`; `otherDescription` → `tr.<l>.skills_line`; `position` → `tr.<l>.position_label`; `country`; `imageLink` → `photo_path`; `image (media)` → `photo_media_id`; `socialLinks` → `social_links`; `isActive` → `publication` (`published` / `hidden`); `documentId` → `legacy_strapi_document_id` |
| `employee.ever_projects`, `project_managers` (relations) | raw only | case-study relations are the site's; kept in `legacy_import_raw` with the employee row |
| `api::tech-category.tech-category` | `tech_categories` (platform facets) | `techId` → `slug`; `title`, `description` → `tr`; icons |
| `api::techno.techno` | `technologies` (platform facets) | `iconLabel` → `slug`; `title`, `description` → `tr`; `iconLink` → `icon_path`; `icon (media)` → `icon_media_id` |
| `plugin::upload.file` used by the rows above | `media_assets` (technology icons: `provider_id` `NULL`) | `url` → `path` + `legacy_path`; `mime`, `size`, `width`, `height`, `alternativeText` → `alt.en`; `id` → `legacy_strapi_file_id` |
| agents and teams (not in the export) | `agent_profiles`, `teams` | from the provider's roster; `derived_from_person_id` may point to an imported person |
| everything else in the export | **not imported into Ever Ops** | → the site importer; listed per type in the run report as `skipped: site content` so nothing is silently dropped |

### 10.2 Parity checks (fail the import on any mismatch)

1. **Row counts:** for every imported Strapi type and locale, `count(published rows)` = `count(typed rows
   having that locale in tr)`.
2. **Every document mapped:** each published `documentId` of an imported type appears in `legacy_id_map`.
3. **Field hash:** for every mapped text field, `sha256(strapi value)` = `sha256(stored value)` (verbatim
   copy; typo fixes happen in later catalogue edits, never in the importer).
4. **Media:** every referenced path exists in Ever Ops's object storage; `sha256` equal to the source file.
5. **Raw completeness:** `count(legacy_import_raw)` = total rows of the imported types in the export (all
   locales, drafts); the run report lists the counts of the skipped site types so the site import can be
   reconciled against the same export hash.
6. **Catalogue listing parity** (separate CI job): every imported person / agent / team that is listed in Ever Ops has a
   `catalog_sync (target 'ever')` row and, once Ever Now's profile push exists, an `active` `ever_now_profile_links`
   row, and the Ever Now profile (fake in CI) shows the same name, title, photo, chips and badges, and the mirrored
   price equals what the fake Ever Now holds. **The agency's own pages are not compared against Ever Ops**: a listing
   site renders from Ever Now's embed API.

---

## 11. Access patterns and the indexes that serve them

| # | Access pattern (who, how often) | Query shape | Index |
|---|---|---|---|
| 1 | Public catalogue: list a provider's agents / humans / teams for its site (cached 60 s) | `WHERE provider_id=? AND publication='published' AND moderation='approved' AND listed ORDER BY featured DESC, position_order` | `agent_profiles_public_idx`, `people_public_idx`, `teams_public_idx` |
| 2 | Mirrored Ever Now price for a profile / team (display; Ever Works valuation) | newest `ever_now_price_mirror WHERE subject_kind=? AND subject_ref=? ORDER BY read_at DESC LIMIT 1` | `ever_now_price_mirror_current` |
| 3 | Gateway routing: event for (connection, target) → instances (per message) | `routes WHERE connection_id=? AND target=? AND active` | `routes_lookup_idx` |
| 4 | Meter ingest dedupe (per event) | PK `event_id`; unique `(instance_id, boot_id, seq)` | PK + unique |
| 5 | Fold window (per instance per minute) | `meter_events WHERE instance_id=? AND effective_at >= ? ORDER BY effective_at` | `meter_events_fold_idx` |
| 6 | Rollup: intervals overlapping a day | `working_intervals WHERE instance_id=? AND started_at < ? AND coalesce(ended_at, provisional_end) > ?` | `working_intervals_time_idx` (+ exclusion GiST) |
| 7 | Incidents overlapping a window | `tstzrange(started_at, ended_at) && ?` | `incidents_window_idx` |
| 8 | Allocation: eligible pools for an org at a provider (billing spec §5.2; "Buy more on Ever Now" at 0) | `entitlement_pools WHERE org_id=? AND provider_id=? AND status='active' ORDER BY kind, purchased_at, id` | `pools_eligible_idx` |
| 9 | Portal usage per org per day range | `billable_minutes WHERE org_id=? AND billing_day BETWEEN … AND is_current` | `billable_minutes_day_idx` |
| 10 | Day close: open days per org | `billing_days WHERE org_id=? AND billing_day=? AND status='open'` | `billing_days_open_idx` |
| 11 | Hours balance per client (all providers) | `purchases_in WHERE org_id=? AND status='active'` (view over `entitlement_pools`) grouped by provider and engagement; prepaid value `ledger_account WHERE key LIKE 'liab:prepaid:<org>:%'` | `pools_eligible_idx`, `ledger_account_key_prefix` |
| 12 | Ledger by reference (idempotency, staff lookup) | `ledger_entry WHERE reference=?` | `ledger_entry_reference` |
| 13 | Operator queue (per provider; managed instances only) | `approvals WHERE provider_id=? AND state='pending' AND approver_kind='operator' ORDER BY requested_at` (+ instance → assignment join) | `approvals_queue_idx`, `assignments_operator_idx` |
| 13a | Buyer approvals (customer app; automated instances under `buyer_approves`, production deploys) | `approvals WHERE org_id=? AND state='pending' AND approver_kind='buyer' ORDER BY requested_at` | `approvals_buyer_queue_idx` |
| 14 | Instance live view | `task_events WHERE instance_id=? ORDER BY occurred_at DESC LIMIT 100` | `task_events_instance_time_idx` |
| 15 | Diary for a day | `work_diary_entries WHERE instance_id=? AND hour_bucket >= ? AND < ?` | PK |
| 16 | Usage reports not yet acknowledged by Ever Now (retry, alert; R6) | `usage_reports WHERE delivery_state IN ('pending','sent','rejected','failed') ORDER BY billing_day` | `usage_reports_unacked_idx` |
| 17 | Job claim (workers, continuously) | Ever Now `claim_job` | `ops_job_claimable` |
| 18 | Outbox dispatch (API, continuously) | `ops_outbox WHERE dispatched_at IS NULL ORDER BY id` | `ops_outbox_undispatched` |
| 19 | Audit trail per org (portal) | `audit_events WHERE org_id=? ORDER BY at DESC` | `audit_events_org_time_idx` |
| 20 | Gauzy sync backlog | `gauzy_links WHERE status IN ('pending','unknown','error')` | `gauzy_links_status_idx` |
| 21 | Trial uniqueness | unique partial indexes | `trial_applications_one_open`, `trial_one_per_company_key` |
| 21a | Provider trial-approval queue (provider portal, staff admin) | `trial_applications WHERE provider_id=? AND status='submitted' ORDER BY created_at` | `trial_applications_queue_idx` |
| 22 | *(none: site content pages belong to the agency site, §4.11 note)* | — | — |
| 23 | Catalogue read API feed for an agency site that integrates directly (`/v1/public/providers/{slug}/catalog`, ETag; **not called by sample-agency.example.com**): operational facts + Ever Now links | `provider_catalog_feed WHERE provider_id=? AND locale = ANY(published_locales)`; ETag = hash of (max `published_rev`, max link change) — no prices, no availability | the `*_public_idx` indexes |
| 24 | Team engagement view (team tab, console team view) | `agent_instances WHERE engagement_id=? AND team_member_ref IS NOT NULL`; by mode: `team_hour_buckets WHERE engagement_id=? AND hour_bucket BETWEEN …` (team_rate) or `team_member_day_minutes WHERE engagement_id=?` (per_member) | `agent_instances_team_idx`, PK, `billable_minutes_day_idx` |
| 25 | Provider portal: engagements of my customers | `engagements WHERE provider_id=? AND state IN (…)` | `engagements_provider_idx` |
| 26 | Payout run: provider payable balance | `ledger_account WHERE key = 'provider:payable:<p>'` then postings | `ledger_account_key_prefix`, `ledger_posting_account` |
| 27 | Door redemption | `handoff_tokens WHERE token_sha256=? AND redeemed_at IS NULL AND expires_at > now()` | PK |
| 28 | Sign-in: resolve an identity (every login) | `identities WHERE issuer_url=? AND subject=? AND revoked_at IS NULL` | unique `(issuer_url, subject)` |
| 29 | Purchase dedupe (every Ever Now event) | insert into `entitlement_pools` — a replayed `time.slot_won` fails on `UNIQUE (ever_now_slot_id)`, and `ledger_idempotency` on `ever:<slot id>`; deliveries also dedupe on the outbox `id` | unique keys |
| 30 | Ever Now link sync (worker, per "List on Ever Now" and every 15 min) | `ever_now_profile_links WHERE sync_state IN ('requested','creating','error') ORDER BY updated_at` | `ever_now_profile_links_provider_idx` |
| 31 | Human engagement time log (provider portal, customer app) | `human_time_entries WHERE engagement_id=? ORDER BY started_at DESC` | `hte_engagement_idx` |
| 32 | Next free operator slot (Ever Now push, trial booking, customer app "Starts …") | `operator_slots WHERE provider_id=? AND state='open' AND lower(slot) >= now() ORDER BY lower(slot)` joined to certified operators | `operator_slots_free_idx` |
| 33 | Gate check (every gated action) | `engagements.gate_mode` + `waiver_acceptances WHERE engagement_id=? AND withdrawn_at IS NULL` + `deploy_consents WHERE engagement_id=? AND env=? AND withdrawn_at IS NULL` | `waiver_acceptances_current`, `deploy_consents_current` |

---

## 12. Volumes, growth and operations

### 12.1 Estimates (sizing for year 1: 100 concurrent instances, 8 working h/day each)

| Table | Rows / month | Row size | Growth / year |
|---|---|---|---|
| `meter_events` | heartbeats 60/h × 8 h × 22 d × 100 + state changes ≈ **1.1 M** | ~300 B + indexes | ~13 M rows, ~6 GB incl. indexes |
| `working_intervals` | ~20/instance-day → 44 k | 120 B | 0.5 M |
| `billable_minutes` | 24 buckets × 22 d × 100 (non-zero ~10) ≈ 22–53 k (+ versions) | 120 B | ≤ 0.7 M |
| `usage_reports` | one per engagement per day (+ adjustments) ≈ 2 k | ~1 KB (lines) | 25 k |
| `ledger_entry` / `ledger_posting` | memo minutes per report + settlements and payouts ≈ 3 k / 8 k | 250 B | 36 k / 100 k |
| `task_events` | ~200 per instance-day ≈ 0.45 M | ~1 KB (payload) | ~5 M, ~6 GB |
| `llm_usage_hourly` | 2 models × 8 h × 22 d × 100 ≈ 35 k | 120 B | 0.4 M |
| `audit_events` | ~0.2 M | 400 B | 2.4 M |
| `work_diary_entries` | ~18 k | ~2 KB | 0.2 M |
| `team_hour_buckets` | ≤ 24 × 22 × (team engagements, ~10) ≈ 5 k | 200 B | 60 k |
| catalogue (all providers) | < 10 k total | | negligible |

Total year 1 ≈ **15–20 GB** including indexes: no partitioning. Partition `meter_events` and `task_events`
by month (declarative range on `received_at` / `recorded_at`, with the dedupe keys moved to `(…, received_at)`)
when either passes 50 M rows.

### 12.2 Connection budget

API pool 16, worker pool 8 per pod (Ever Now defaults), 2 API + 2 worker pods per env → 48 connections in prod;
go through a PgBouncer pooler in **session** mode only for the worker (advisory locks and
`SET LOCAL` are transaction-scoped and work in transaction mode for the API; the migration advisory lock
needs session mode → migrations connect directly to the primary).

### 12.3 Backup and restore (before data and before every migration)

- Take regular backups with a tool that can restore to a point in time (continuous WAL archiving plus a base backup), or
  at least a daily `pg_dump`, and keep a copy on other storage. Check them **before the first data**.
- **Before any migration of a database that holds data**, check that the newest backup finished without an error and
  that WAL archiving is current, and note the restore point.
- Migrations are additive (new tables/columns/enum values); destructive changes are forbidden by policy and
  impossible for the ledger/meter/audit tables by trigger.
- **Restore drill** (for example quarterly, to a scratch server): restore to a timestamp, then run
  `ever-ops-admin verify-ledger` (hash chain intact), reconciliation R1–R3 (billing spec §6.7) and row counts
  of the append-only tables against the source; keep the results.
- Logical export for the accountant: monthly CSVs from the month-end close (billing spec §6.6) are an
  independent copy of the money data.
- **Self-host mode:** the compose file ships Postgres 17 with a named volume and a nightly
  `pg_dump` sidecar into `./backups/` (documented as the operator's responsibility to copy offsite);
  `ever-ops-admin migrate` refuses to run a pending migration unless the newest dump is < 26 h old or
  `--i-have-a-backup` is passed. Same migrations, same immutability triggers.
