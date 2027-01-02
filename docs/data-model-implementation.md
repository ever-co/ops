# Data model — how it is implemented

The contract is [`specs/data-model.md`](specs/data-model.md). This page gives the **slot map** of the migrations, says
**where the schema differs from the spec and why**, lists the **grants** given to `ever_ops_app`, and says **how
isolation and the no-commerce rule are proven**.

## Slot map (data-model §7)

The numbers are the slots of the data-model §7 table; the files after `…001800` have no slot number there.

| Slot | File | Contents |
|---|---|---|
| 1 | `20261101000000_core_preflight.sql` | preflight |
| 2 | `20261101000100_core_enums.sql` | enums |
| 3 | `20261101000200_core_outbox_jobs.sql` | `ops_outbox`, `ops_topic_seq`, `ops_job`; default sequence USAGE for the worker |
| 4 | `20261101000300_core_rail_calls.sql` | `ops_rail_call` (payout transfers only, first resolution wins) |
| 5 | `20261101000400_core_ledger.sql` | the ledger with its invariants as constraints, `ledger_post()`, `ledger_verify_chain()`; enum value `ever.expiry_settle` |
| 6 | `20261101000500_core_inbox_mail.sql` | `webhook_inbox`, `mail_outbox` |
| 7 | `20261101000600_identity_tenancy.sql` | identity and tenancy |
| 8 | `20261101000700_catalog.sql` | data-model §4.2 + its RLS |
| 9 | `20261101000800_commercial.sql` | §4.3: leads, hand-off tokens, engagements (gate mode, deploy envs, retention), waivers, deploy consents, slot bookings, engagement members; view `engagement_gate_config` |
| 10 | `20261101000900_fleet_connectivity.sql` | §4.4, §4.5: machines, instances (`team_member_ref`), transitions, enrollment tokens, assignments, connections, secrets, routes |
| 11 | `20261101001000_work_diary.sql` | §4.6, §4.7: tasks, task events, sessions, approvals (operator and buyer), diary, daily reports |
| 12 | `20261101001100_metering.sql` | §4.8: meter events, anchors, intervals, incidents, billable minutes, team-hour buckets, billing days; views |
| 13 | `20261101001200_pools_usage_payouts.sql` | §4.9: pools, trials, consumptions, usage reports / statements, settlements, Ever Now payouts in, Ever One usage at cost, payout statements, `CMU-` provider usage invoices, periods, reconciliation runs, tax, FX, Stripe transfer import, Gauzy |
| 14 | `20261101001300_accounting_guard.sql` | open-period guard, current + next periods, the ledger's RLS |
| 15 | `20261101001400_costs_audit.sql` | §4.10: LLM usage, Ever One cost evidence, machine-cost view, operator cost rates, audit |
| 16 | `20261101001500_catalogue_media.sql` | §4.11: media, technology facets, revisions, legal versions and acceptances; the deferred FKs |
| 17 | `20261101001600_legacy_import.sql` | §4.12 |
| 17a | `20261101001650_operations_settings.sql` | §4.13, incl. `operator_availability` |
| 18 | `20261101001700_rls.sql` | RLS of the identity and tenancy tables only |
| 19 | `20261101001800_report_views.sql` | `margin_instance_hour` (materialized, by provider too), `provider_catalog_feed` (no prices, no availability) |
| | `20261101001900_api_auth.sql` | `api_idempotency`: the `Idempotency-Key` store of api-spec §1.7 (claimed in the handler's own transaction, 24 h; [`api-implementation.md`](api-implementation.md)); `login_tokens.origin` (a magic link opens a session only on the origin it was requested for) |
| | `20261101002000_catalogue_guards.sql` | one live seat per person / agent per team (partial unique indexes on `team_members`; the API refuses a member list naming someone twice) |
| | `20261101002100_engagement_parties.sql` | `engagement_parties()` / `instance_agent()`: `SECURITY DEFINER` reads of the other party's names (org, provider, team; agent, release) that answer only a party of the engagement / instance (`app_org_ids()` / `app_provider_ids()`; parameters referenced positionally); execute granted to `ever_ops_app`, `ever_ops_worker`, `ever_ops_ro` |
| | `20261101002200_meter_ledger_api.sql` | `meter_reason` gains `billing_suspend` (the vocabulary of `ever-one-instance-proto`, api-spec §7); `meter_anomalies.kind` gains `event_rejected` (a refused event is recorded with its `seq`, so the ack can settle it); `GRANT SELECT ON payout_statements TO ever_ops_app` (for the `provider_isolation` policy on that table) |
| | `20261101002300_catalogue_import.sql` | release versions accept a semver pre-release (`0.1.0-rc.1`, agent.v1.json `semver`); `agent_releases` gains `channel` (`dev` \| `stage` \| `stable`), `lock_sha256`, `manifest_sha256`, `runtime_digest` (agent-repo-spec §9.1), immutable like the rest of a release ([`catalogue-implementation.md`](catalogue-implementation.md)) |
| | `20261101002400_provider_onboarding.sql` | `provider_applications` gains `verify_token_hash` (unique), `verify_expires_at`, `request_ip_hash` (an HMAC, never the address) and an index for the per-IP day count; `provider_invitations` gains `roles provider_role[]` and `person_id` (consent invitations: the invitee accepts in their own session); the provider agreement 2026.11 in the platform seed is a placeholder summary, not the final text |
| | `20261101002500_ever_now_listing.sql` | `provider_integrations.kind` gains `ever_now`: the seller-workspace credential and the webhook secret, sealed under `EVER_OPS_CONNECTORS_KEK`; `ever_now_push_waiting(link)` (`SECURITY DEFINER`, one boolean per link id: the app role may only INSERT into `ops_job`) and a partial index on waiting pushes, so a link has at most one push waiting ([`catalogue-implementation.md`](catalogue-implementation.md)) |
| | `20261101002600_purge_unconfirmed_applications.sql` | `purge_unconfirmed_provider_applications()` (`SECURITY DEFINER`, execute granted to the worker, which has no DELETE on the table): removes a new application whose e-mail was never confirmed, whose confirmation link expired and which was filed more than a day ago, so the per-IP day count still sees it |
| | `20261101002700_approvals_decisions.sql` | `approvals_guard` also requires the operator's review before the client decides an operated agent's merge, and has a production deploy or a merge decided by an org **owner**, never a member; trigger `t_close_items` resolves the open console items of an approval once it leaves `pending` (definer function: a customer's decision closes the provider's item) |
| | `20261101002800_daily_reports_sent.sql` | trigger `t_sent`: a sent daily report never changes |
| | `20261101002900_instance_names.sql` | unique index `(org_id, lower(display_name))` among the instances that are not `destroyed` or `failed` |
| | `20261101003000_time_log_disputes.sql` | `human_time_entries` gains `dispute_reason` (≥ 20 characters), `minutes_disputed`, `disputed_at`, `disputed_by`, `corrected_at` and `person_name`; status `disputed`, with a check that a disputed entry carries its time, reason and minutes; the guard records the person's display name on every new entry |
| | `20261101003100_webhook_deliveries.sql` | `webhook_deliveries` gains `created_at`, `last_attempt_at`, `last_error`; `webhook_endpoints` gains `last_tested_at` and `disabled_reason` (`owner` \| `dead_deliveries`); `webhook_subscribed(org, provider, event)` (`SECURITY DEFINER`, app and worker): whether an event has an active endpoint to go to |
| | `20261101003200_platform_events.sql` | `ever_one_event_cursors` (the worker's pull position per Ever One stream); `machines` gains `provider_server_id`, `ipv4`, `tailnet_ip`, `state_detail`; `agent_instances` gains `cert_expires_at`, `cert_issued_at`; an index on Ever One's unacknowledged inbox rows |
| | `20261101003300_gateway.sql` | the connector gateway's tables (connector-gateway-spec §3.1): `provider_apps`, `agent_identities`, `connection_states`, `actor_identities`, `thread_bindings`, `raw_payloads`, `gw_events`, `gw_event_deliveries`, `gw_actions`, `provider_freezes`, `gw_dead_letters`; `connections` gains `app_user_ref`, `settings`, `last_verified_at`, `last_error` and is unique per app and workspace (an app's active install in a workspace is one customer's); `routes` gains `listen` and `scope_kind`; guards that copy the instance's org, provider, engagement and team; a column grant on `provider_apps`; `gateway_sweep()` (definer, worker) |
| | `20261101003400_ever_now_sales.sql` | `ever_now_sales` (one row per slot Ever Now sold, keyed by its slot id, matched or not); `organizations.ever_now_buyer_ref`; the named check `entitlement_pools_ever_now_values` (a purchase pool states its fee and net together or not at all); an index on activation tokens ([`specs/now-sync-spec.md`](specs/now-sync-spec.md)) |
| | `20261101003500_engagement_offboarding.sql` | `engagement_offboarding_steps` (one row per step of the offboarding runbook, [`specs/offboarding-spec.md`](specs/offboarding-spec.md)); a step that is done or skipped stays so; read-only for the app role |
| | `20261101003600_ever_now_at_handle_urls.sql` | data only: stored Ever Now profile URLs (`people.ever_now_url`, `ever_now_profile_links.profile_url`) in the old form `https://now.ever.co/<handle>` (also on the test origins) are rewritten to `https://now.ever.co/@<handle>` (the address without the `@` answers 404); idempotent |
| | `20261101003700_gateway_rules.sql` | triggers only (connector-gateway-spec §0A.2, §3.1, §5.3, §7.7): a connection carries its app's owning provider and a branded one is routed to that provider's instances only; an app with connections keeps its tool, key, agent and owner; the operator, task and event a gateway row names fit its instance; `gw_actions.status` moves along the state machine and a final action never changes; a linked requester is a member of the connection's organization |

sqlx applies every missing version, so slots numbered below slot 18 can be applied after it.
`crates/integration-tests/tests/migrations.rs` proves that a database holding data and only slots 1, 2, 7 and 18 takes
all the others (only with `--i-have-a-backup`) and ends with exactly the schema of a fresh migrate (columns, constraints,
indexes, policies, grants, triggers, functions, enums), and that a database at `…003300` holding the demo data takes
`…003400` and `…003500` the same way without losing a row, and that `…003600` rewrites the old-form Ever Now URLs of
such a database and nothing else.

**RLS placement.** Slot 18 is immutable, so each later group carries its row-level security and app grants **at the end
of its own migration**: a table never exists without its policy, even after a partial run.

## Where the schema differs from data-model.md

| Where | What the schema does | What data-model.md says | Why |
|---|---|---|---|
| §4.2 `teams.team_hourly_minor`, `team_members.hourly_rate_minor` | **no such columns**; the current rates come from the view `ever_now_listing_current` (newest mirror row per subject, with `source = 'ever_now'`, `source_version`, `read_at`) | mirrored rates copied into the catalogue by `price_mirror_sync_team()` | Ever Now is the commerce master: Ever Ops stores no price it did not read from Ever Now, and a copy without `read_at` is a price with no provenance. The API fields `team_hourly_usd` and `hourly_rate` are served from the view |
| §4.2 `price_mirror_sync_team()` | keeps **`teams.billing_mode`** in step; a trigger also refuses a `billing_mode` that differs from the newest mirrored mode | keeps rate and mode in step | the mode is an Ever Now listing attribute: Ever Ops mirrors it, never decides it |
| §4.2 `ever_now_price_mirror.hourly_minor` | `CHECK (hourly_minor > 0)` only | `CHECK (hourly_minor % 100 = 0)` (whole dollars, metering-billing-spec A2) | the mirror accepts whatever Ever Now reports; purchase valuation uses the pool's own gross (metering-billing-spec §5.2) |
| §4.2 `profile_technologies` | `(subject_kind, subject_id, technology_id)` + `provider_id` (filled and checked by trigger) and catalogue RLS | `(subject_kind, subject_id, technology_id)` | every row a provider writes carries `provider_id` (D5, §4.13); without it a provider could edit another provider's chips |
| §4.2 `agent_releases.version` and columns | a semver pre-release is accepted; the row also keeps `channel`, `lock_sha256`, `manifest_sha256`, `runtime_digest` | `^\d+\.\d+\.\d+$`, without those columns | agent-repo-spec §8.1 and §9.1 ([`catalogue-implementation.md`](catalogue-implementation.md)) |
| §3.4 (d) catalogue children | RLS policies that call `catalogue_subject_public(kind, id)` (SECURITY DEFINER) | `SECURITY BARRIER` views over the parent's flags | one mechanism for every child table; the probe covers them like any other table |
| §8 `ever_now_profile_links` | catalogue-shaped: readable when the linked subject is published, written only by the owning provider | RLS "provider" | the public catalogue feed (data-model §11 item 23) and "Buy more on Ever Now" need the link of a published profile; internal columns are hidden by the DTOs |
| §4.2 `agent_profiles.default_operator_person_id` | `CHECK (NOT managed OR default_operator_person_id IS NOT NULL)` | "NULL allowed only when NOT managed" (trigger) | a check constraint is cheaper and cannot be bypassed |
| §3.2 `webhook_inbox.provider_id` ("FK §4.1"), `ops_rail_call.provider_id` | a dimension without FK; listed in `tools/tenancy-exempt.txt` | FK to `providers` | slot 6 runs before `providers` exists (slot 7); infrastructure stays independent of domain tables, like the ledger. The app may INSERT into the inbox but never SELECT it |
| §3.1 `ops_rail_call` | its own DDL: payout transfers only (`stripe_connect`, `bank`), `UNIQUE (subject, operation)`, terminal state frozen by trigger | modelled on Ever Now's rail migrations | Ever Ops keeps only what it needs: payout transfers |
| all views | `WITH (security_invoker = true)` | plain views | a view owned by the table owner would bypass RLS for the app |
| §4.3 `waiver_ref`, `production_deploy_approved` (api-spec §7) | **derived** in the view `engagement_gate_config` (current waiver of the engagement's mode; a current `production` consent under `no_gate` for an enabled env) | engagement fields the runtime reads | a stored copy could drift from the consent and waiver rows; the view is the single truth |
| §4.3 `engagement_members.hourly_rate_minor` | `ever_now_mirror_id` → `ever_now_price_mirror` | the mirrored rate frozen at start | the frozen rate keeps its Ever Now provenance (`read_at`) instead of being copied (M9) |
| §4.3 gate rules | **constraints**: trusted kinds only class R / G and never `deploy.preview` (agent-repo-spec §3.5); a mode other than `buyer_approves` needs a current waiver of that mode with the same trusted list (deferred, at commit); waivers and consents accepted by an org **owner**, withdraw-only, naming a published legal document of the right kind; deploy consents only under `no_gate`, for an enabled env, on an engagement with an automated agent; leaving `no_gate` withdraws them; team concurrency at commit; `retention_until = ended_at + retention_days` | rules in prose, triggers named in comments | the API cannot bypass the gate by a missed check |
| §4.6 approvals | the CHECKs plus: one state machine (a decided approval never changes); `gate_mode` frozen from the engagement at insert; `pr.merge` only with "agent may merge"; `deploy.production` only to an enabled env and approved by the client (`approvals_client_decides_class_c`, null-safe) or the standing consent; operated instances: R / G actions by their operator in every mode, production deploys and merges after the operator's review; automated instances: the buyer, or a trusted-kind / `no_gate` / standing-consent pass; buyer decisions by an owner (members when `members_can_approve`), production deploys and merges always by an owner | the CHECKs + `approvals_deploy_guard()` | the gate rules enforced as constraints |
| §4.4 instances | + never on a human-only engagement; a team engagement's instance fills a seat of its team, and only then; only on an `available` release of its own agent; `managed` frozen from the seat or profile at insert; identity immutable after insert | same-provider trigger | the database holds the fleet rules |
| §8 `instance_instructions` | shared | RLS customer | the provider's operator reviews them before use |
| §3.3 ledger | its own constraints: append-only; at commit per entry ≥ 2 postings, Σ = 0, one unit (USD *or* MIN), `rail:funds` names its rail, provider-attributable accounts (`provider:*`, `rev:provider_services:*`, `rev:platform_usage:*`, `exp:channel_fee:*`, `min:pool:*`) need the entry's provider **and must be that provider's** (R11 as a constraint); account provider / org derived from the key (pool accounts from the pool); chain: entries serialised by an advisory lock and numbered in commit order, `prev_hash` = predecessor's `hash`, `hash` = canonical v1 sha256 of header + **all** postings (verified at commit, so a posting added to an old entry later is refused); `ledger_post()` is the writer with the idempotency of metering-billing-spec §6.4; `ledger_verify_chain()` is R7 | Ever Now's `crates/ledger` triggers + Rust `hash_entry` | the canonical hash form v1 is documented in the migration; a Rust implementation must reproduce it |
| §3.3 ledger RLS | RLS enabled (provider policy, SELECT) with **no app grant**, created in slot 14 (`app_provider_ids()` exists only from slot 7) | staff only | defence in depth |
| §4.9 `ever_now_payout_lines.report_id` | `NOT NULL DEFAULT ''` | nullable, in the primary key | a primary-key column cannot be NULL in Postgres |
| §4.9 `stripe_transfer_import` | + `provider_id` (transfer metadata), exempt from RLS (worker only) | no provider column, while R10 groups by provider | R10 needs it |
| §4.9 `usage_statement_lines` | + `org_id` / `provider_id` copied from the statement (trigger) | no tenant key | RLS scopes the lines like their statement |
| §4.9 `reconciliation_runs.check_code` | `R1`–`R12` | `R1`–`R7` | metering-billing-spec §6.7 defines twelve checks |
| §4.9 money | **constraints**: only `ever_now_slot` / `everworks_postpaid` pools carry purchase values (reported: gross − fee = net, fee and net stated together or not at all); direct / trial / credit pools none; pool ↔ engagement channel fit; minutes conserved (`remaining + refunded + expired + revoked ≤ total`); trial pools ≤ 240 min; pools' reported values immutable; usage reports only for Ever Now engagements, frozen except delivery, adjustment version n states version n−1's minutes; a `statements_only` payout statement pays nothing; a paid / informational / rolled-over statement is final; an Ever One usage charge is booked once at cost; an Ever Now payout's `matched_minor` = Σ its lines (R4); CMU invoice totals add up; a trial grant follows an approved application | prose | D13 "no commerce in Ever Ops" enforced, not described |
| §4.8 metering | meter events: only `effective_at`, set once; closed billable minutes / team-hour buckets: only `is_current` true → false; one current version per bucket (unique index); billing days only move forward (open → closed → reported) and keep their minutes once closed; team-hour buckets only for a `team_rate` engagement of that team; rows carry their subject's org / provider | immutability triggers named | metering-billing-spec §4.10 |
| §4.13 `slas`, `provider_applications`, `notifications`, `analytics_events`, §4.12 `legacy_import_runs` | **no app grant**, listed in `tools/tenancy-exempt.txt` with the reason | various | staff / worker / system-pool tables; `notifications` are per user and RLS has no user key |
| §7 plugin set `G1…` (connector gateway) | the gateway's tables live in `public` under their spec names, created by the core migration `…003300` | `crates/plugins/gateway/migrations/`, schema `gateway` | the tenancy gate and the isolation probe cover them like every other table |
| §9 seed files | SQL files embedded in `ever-ops-db` (`crates/db/seeds/`) | `crates/cli/seeds/*.toml` | SQL is set-based (the scale corpus uses `generate_series`), reviewable next to the DDL, and needs no loader per table |

The payout statement arithmetic (opening + gross − fees + trial fees − Ever One usage ± holdbacks − clawbacks −
netting − payout = closing) is not a CHECK; only non-negativity and the statements-only rule are. The ledger is the
source of truth (metering-billing-spec §13.6), and reconciliation checks each statement against it.

## Grants to `ever_ops_app` (the API, `instance` and `hooks` roles; RLS applies)

The worker (`ever_ops_worker`, BYPASSRLS) and reporting (`ever_ops_ro`) roles get table grants from slot 18 (fresh database)
or its default privileges (upgraded database); sequences created from slot 3 on are usable by the worker. **No role has
DELETE** (D6): the few rows that do go (unconfirmed applications, the gateway's raw deliveries and connect states) are
removed by definer functions the worker calls. The app is granted table by table:

| Tables | App privileges | RLS shape |
|---|---|---|
| `ops_outbox`, `ops_job` | INSERT (append in the domain transaction) | none (no tenant key; the app never reads them) |
| `ops_topic_seq` | SELECT, INSERT, UPDATE | none |
| `api_idempotency` | SELECT, INSERT, UPDATE | none (no tenant key: rows are addressed by the principal, `user:<uuid>` / `key:<uuid>`, in every query) |
| `webhook_inbox`, `mail_outbox` | INSERT | none (`webhook_inbox` exempt, see above) |
| `ops_rail_call` | — | exempt (worker only) |
| `people`, `agent_profiles`, `teams` | SELECT, INSERT, UPDATE | catalogue: published + approved + not archived for all, everything for the owning provider |
| `agent_releases`, `team_members`, `profile_technologies`, `availability`, `ever_now_profile_links` | SELECT, INSERT, UPDATE | catalogue through the published parent / subject |
| `ever_now_price_mirror` | **SELECT only** (written only by the Ever Now sync, worker; append-only trigger) | catalogue through the subject |
| `operator_slots`, `operator_certifications` | SELECT, INSERT, UPDATE | provider |
| `catalog_sync`, `ever_now_sales` | SELECT | provider |
| `catalog_categories`, view `ever_now_listing_current` | SELECT | none / invoker's RLS |
| `leads`, `handoff_tokens` | SELECT, INSERT, UPDATE | provider (a NULL provider = staff only) |
| `engagements`, `slot_bookings`, `agent_instances`, `routes`, `tasks`, `approvals`, `support_requests`, `webhook_endpoints`, `instance_instructions` | SELECT, INSERT, UPDATE | shared (org or provider) |
| `waiver_acceptances`, `deploy_consents` | SELECT, INSERT, UPDATE (withdraw only) | shared read; **write only by the customer** (WITH CHECK on org) |
| `engagement_members`, `assignments`, `sessions`, `work_diary_entries`, `daily_reports` | SELECT, INSERT, UPDATE | shared read; write only by the provider |
| `engagement_offboarding_steps` | SELECT | shared (written by the worker and the API's system pool) |
| `instance_state_transitions`, `task_events` | SELECT, INSERT (append-only) | shared |
| `connections`, `exports` | SELECT, INSERT, UPDATE | customer |
| `media_assets` | SELECT, INSERT, UPDATE | catalogue: platform assets and active providers' assets for all, own for the provider |
| `entity_revisions`, `legal_acceptances` | SELECT, INSERT (append-only) | provider / shared |
| `needs_a_look_items`, `oncall_shifts`, `report_schedules`, `engagement_notes`, `operator_availability`, `listing_push`, `provider_integrations` | SELECT, INSERT, UPDATE | provider (engagement notes never reach customers) |
| `tech_categories`, `technologies`, `legal_versions`, `tiers`, view `engagement_gate_config` | SELECT | none / invoker's RLS |
| `meter_events` | INSERT only (the instance link appends) | none (no tenant key; the app never reads) |
| `incidents`, `llm_usage_hourly`, `platform_cost_hours`, `platform_usage_charges` | SELECT | provider |
| `billable_minutes`, `team_hour_buckets`, `billing_days`, `entitlement_pools`, `trial_grants`, `pool_consumptions`, `usage_reports`, `usage_statements`, `usage_statement_lines`, `external_hours`, `billing_adjustments` | SELECT | shared |
| `trial_applications`, `human_time_entries`, `billing_disputes` | SELECT, INSERT, UPDATE | shared |
| `billing_caps` | SELECT, INSERT, UPDATE | customer |
| `pool_pins` | SELECT, INSERT | customer |
| `provider_payout_accounts`, `operator_cost_rates` | SELECT, INSERT, UPDATE | provider |
| `audit_events` | SELECT, INSERT (append-only) | shared read; insert only inside the caller's scope |
| `trial_blocked_domains`, `fx_rates`, views `purchases_in`, `team_member_day_minutes`, `weekly_instance_minutes`, `engagement_day_minutes`, `machine_cost_hourly`, `provider_catalog_feed` | SELECT | none / invoker's RLS |
| `provider_apps` | SELECT on `id`, `tool`, `app_key`, `display_name` only (never the sealed credentials) | none |
| `connection_states`, `agent_identities`, `actor_identities`, `thread_bindings`, `gw_events`, `gw_event_deliveries`, `gw_actions`, `provider_freezes` | — (RLS on with SELECT policies, no grant) | customer / provider / shared; the gateway and instance roles read and write them through the system pool |
| ledger, `payout_statements`, `provider_usage_invoices`, `settlement_statements`, `ever_now_payout_lines`, `gauzy_links`, `billing_notifications` | — (RLS on, no grant), except SELECT on `payout_statements` | staff / worker; providers read their statements through the API's system pool |
| `ever_now_payout_import`, `accounting_periods`, `reconciliation_runs`, `tax_rules`, `stripe_transfer_import`, `gauzy_week_totals`, `meter_boot_anchors`, `meter_dirty`, `meter_anomalies`, `working_intervals`, materialized `margin_instance_hour`, `ever_one_event_cursors`, `raw_payloads`, `gw_dead_letters` | — | worker / gateway / staff / reporting |
| `machines`, `enrollment_tokens`, `connection_secrets`, `webhook_deliveries`, `notification_prefs`, `moderation_rules`, `flags`, `platform_settings`, `pending_actions` + the exempt tables above | — | worker / gateway / staff routes |

## How tenancy is proven

- **Static gate** `tools/check-tenancy.mjs` (preflight, CI): every table with an `org_id` / `provider_id` column (parsed
  from the whole column list, not only line starts) has RLS and a policy, or an exemption **with a reason** in
  `tools/tenancy-exempt.txt` (stale exemptions fail). Known-bad controls in `tools/fixtures/tenancy/`: `bad-migration`,
  `bad-query`, `bad-inline-column`, `bad-exempt`.
- **Runtime probe** `crates/integration-tests` (`tests/tenancy.rs`): discovers every `public` table from the catalogue
  (nothing listed by hand) and, as `ever_ops_app` with the scope of provider A + org A, checks per table: no row of B
  visible (a table's tenant keys are read from its policy *shape* — `customer_` / `provider_` / `shared_` /
  `key_isolation`, `catalogue_*` — so a provider-only table with an `org_id` column is not expected to show to that org;
  a policy without a shape name is itself a finding), all own rows visible, nothing private of B visible without a
  scope, non-catalogue tables invisible without a scope, provider C's published catalogue visible (over-restriction),
  cross-tenant UPDATEs refused; plus explicit cross-tenant INSERTs, every policy `TO ever_ops_app` only and checking a
  tenant key on write, exempt tables unreadable by the app. The fixture `fixtures/tenancy-world.sql` must put rows of A
  and B into every tenant table (a table without fixture rows is a finding: green by absence is red).
- **Control** `control_rls_off_is_detected`: with RLS switched off, **every** probed table must report a leak, and a
  cross-tenant write must get through. `EVER_OPS_TEST_RLS_OFF=1 cargo test -p ever-ops-integration-tests --test tenancy`
  shows the red run by hand.

## How "no commerce" is proven in the schema (M9)

`tools/check-no-commerce.mjs` parses every migration: commerce tables are refused by name (price lists, fee rules,
invoices, payments, refunds, hour blocks, carts, coupons …); every **column** whose name speaks the price / fee / charge
vocabulary must be listed in `tools/no-commerce-columns.txt` with a category (`mirror`, `reported`, `pass-through`,
`at-cost`, `provider-invoice`, `display`) and a reason; a `mirror` column must sit in a table with
`read_at timestamptz NOT NULL`; buyer / platform / seller fees, list or unit prices, fee rules, payment intents, cards,
checkout and coupons can never be listed. Known-bad control: `tools/fixtures/no-commerce/bad-schema` (an unlisted team
rate, a buyer fee, a mirror without `read_at`, a stale entry).

The list holds 16 columns: the three price columns of `ever_now_price_mirror` (`mirror`); what Ever Now or Ever Works
reported for a purchase, a trial fee or a partner settlement, and Stripe's fee on a Connect transfer (`reported`); the
fees passed through to the provider (`pass-through`); the VAT rate of the at-cost CMU invoices (`provider-invoice`); and
the EUR display rate (`display`).

## Seeds (data-model §9; `ever-ops-admin seed --set …`)

Seed sets are SQL files embedded in `ever-ops-db` (`crates/db/seeds/`, applied by `ever_ops_db::seeds::apply` in ONE
transaction on the system pool, session time zone UTC).

| Set | Contents |
|---|---|
| `platform` | accounting periods of the seed epoch (2026-11/12), catalogue facets, free-mail domains blocked for trials, VAT rules for the at-cost CMU invoices, tiers, default SLAs, moderation rules, flags (`gauzy.sync`, `auth.staff_magic_link` off), platform settings (payout cadence, holdback 1000 bps / 60 d, approval expiries, retention 30 d, slot horizon, trial 240 min), Ever Ops's legal documents 2026.11 |
| `sample-agency` | `platform` + the built-in provider (kind internal, `ever_now_only`), its owner (`--owner-email`, provider owner + operator), 8 humans, 25 agents (the tiers of data-model §9, all operated), a `0.0.0` **blocked** placeholder release each (no instance can start on an unbuilt agent), 26 certifications, 5 teams with 13 agent seats (billed as a team, concurrency 1), the internal org, the disabled Gauzy integration |
| `demo` | `sample-agency` + the data-model §9 item 12 scenario: `demo-agency` (operated + automated agent, a per-member mixed team, a human sold alone), `acme-demo` / `globex-demo`, one engagement per gate mode (waivers, standing production consent under `no_gate`), a pending buyer approval, an Ever Now trial booked into the next free operator slot, two Ever Now purchases (one with a money-back refund), Ever Now payouts, mirrored listings with `read_at`, a fortnight of operator calendars, hand-off tokens, links in `active` / `error`, a week of metering (team_rate union: 90 min/day from two members' 60 + 60), usage reports (provisional, final, acked, a late-event v2), a weekly statement, Ever One usage at cost, a draft payout statement, a CMU invoice and the ledger entries behind the money; fills at least 94 tables |
| `scale` | `platform` + the testing-strategy §3.5 corpus at `--factor` (1.0 = 500 providers, 2k teams, 10k orgs, 50k instances with direct engagements, 10M meter events) |
| `selfhost` | `platform` + the self-hosting agency as its one provider, created by the CLI; its owner gets every staff scope |

Deterministic and idempotent: ids are `md5('ever-ops-seed:<key>')::uuid`, timestamps fixed to the epoch, ledger entries
carry fixed ULIDs, every insert is `ON CONFLICT DO NOTHING`, every update guarded. `tests/seeds.rs` proves a second run
changes nothing (every column of every table) and two fresh databases end identical apart from the columns the database
fills with `now()`; it also reconciles the demo money (R1, R2, R7, R8 / R9, payable = draft statement).

No personal e-mail is invented for the seeded humans other than the owner: they become operators (`is_operator`) when
they first sign in (identity linking by verified e-mail). Human and team category slugs that collide with agent ones get
a suffix (`design-human`, `devops-team`), because facet slugs are global. No `ever_now_price_mirror` row is seeded
outside `demo`: prices come from Ever Now and are never loaded into the database from a file.

## Database constraint tests

`crates/integration-tests/tests/catalogue_constraints.rs`, `ledger_constraints.rs` (ledger, pools, usage reports,
payouts, metering, periods, trials) and `gate_constraints.rs` (engagements, gate modes, fleet, work) run each rule as
`ever_ops_worker` (BYPASSRLS: the triggers and constraints still apply) and expect its own refusal message. Positive
controls prove the valid shapes are accepted: a replay returns the original entry, `ledger_verify_chain()` finds the
chain intact, pool accounts take their pool's provider, a standing consent passes an automated agent's production deploy
on `no_gate`, `engagement_gate_config` shows the waiver and the flag, and leaving `no_gate` withdraws the consent and
drops the flag. They cover a NULL case: `approvals_client_decides_class_c` compares `auto_decision` with
`IS NOT DISTINCT FROM 'deploy_consent'`, because a plain `=` is NULL (a pass) when `auto_decision` is NULL, which would
let an operator approve a production deploy alone.
