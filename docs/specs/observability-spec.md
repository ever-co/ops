# Spec — observability for Ever Ops and Ever One (metrics, logs, traces, SLOs, alerts, dashboards)

*Cross-cutting: every service implements its part. Stack: Prometheus + Grafana + Loki, OpenTelemetry traces (Tempo
or the deployment's chosen backend), PostHog for product analytics with an own-DB copy of every event and one
listed outbound path (§7), **GlitchTip (self-hosted) for error tracking; no Sentry SaaS.***

> **What is built.** `/metrics`, `/healthz` and `/readyz` (§1), the metrics marked in §2.1, and GlitchTip with the
> `/_errors` tunnel (§8). **Not built:** OpenTelemetry traces, the product analytics path of §7 (the `analytics_events`
> table exists, nothing writes it), the dashboards and alert rules of §4 and §5 as files in this repository, and the
> example scrape config of §9.

## 1. Conventions

- Every service exposes `/metrics` (Prometheus) and `/healthz` (liveness) + `/readyz` (readiness with
  dependency checks: db, valkey, openbao token validity, Ever One API reachability for the worker). The server's
  `/readyz` (metrics port) answers JSON
  `{status, checks: {db, ever_one, valkey, openbao}}` — `db` on every role, `ever_one` wherever a provisioner is
  configured (a Provisioner read as the caller, refreshed in the background every 30 s with a 2 s timeout; it fails
  readiness only for a worker-only process — jobs simply stay due, api-spec §8A); `valkey` and
  `openbao` always read `not_used`: neither is probed, and no role holds an OpenBao token (secrets reach the pods
  through ESO). An unreachable database answers `503`. The web servers serve `/metrics` on their own port
  (`EVER_OPS_WEB_METRICS_PORT` / `EVER_OPS_ADMIN_METRICS_PORT`).
- Structured JSON logs (`tracing` in Rust, pino-style in Node) with fields: `ts, level, service, env,
  trace_id, span_id, provider_id?, customer_id?, engagement_id?, team_id?, instance_id?, task_id?, actor?,
  event, msg`; **never** secrets, tokens, prompt bodies or customer message bodies (redaction middleware;
  tests assert on fixtures).
- Traces: W3C `traceparent` propagated web → api ↔ worker ↔ gateway → (Ever One) provisioner /
  inference gateway / agent runtime over the mesh; third-party calls as client spans with token counts as
  attributes.
- **Cardinality and privacy**: metric labels limited to `env, service, route, status, tier, kind
  (human|agent|team), channel_kind, connector, model, backend, isolation, provider_h` (plus the closed per-metric
  enums listed in §2). **`backend`** = `kubernetes|hetzner|proxmox|other_cloud|nodes`; **`isolation`** =
  `sandbox|vm` (the machine request's `machine.isolation`: a gVisor pod is `sandbox`, KubeVirt and every VM
  backend are `vm`). **`provider_h`** = a stable hash of
  `provider_id` (first 8 hex of HMAC-SHA256 with a per-env key), allowed **only** on business metrics whose
  series count is bounded (≤ 50 providers × the other labels; enforced by a recording-rule budget test);
  `customer_id`, `engagement_id`, `instance_id`, `team_id` never as metric labels — logs, traces and exemplars
  only. A provider sees its own unhashed numbers in the provider portal (from Postgres), never through
  Grafana.

## 2. Metric registry — the one list (names are the contract)

**This section is the only metric registry for Ever Ops and the Ever One series Ever Ops consumes**. Rules:

- **Prefixes:** `ever_ops_` = emitted by Ever Ops (api, instance, hooks, worker roles, web, admin); **`ever_ops_gw_`** = emitted by
  the connector gateway role; **`co_`** = **emitted by Ever One** (provisioner, agent runtime, inference gateway) —
  Ever Ops only consumes them, and Ever One's specs are canonical for their names (Ever One's instance agent spec
  §10.1 lists its `co_runtime_*` series). No other prefix exists, and no metric is unprefixed.
- **One name per fact:** the heartbeat age exists **once**, as `ever_ops_instance_heartbeat_age_seconds` (Ever Ops's view of
  the instance link; Ever One does not publish a second one).
- **Shared labels** are the ones of §1 (`backend`, `isolation=sandbox|vm`, `provider_h`, …); a spec that needs a new
  metric or label adds it here first and links to this section.

### 2.1 Ever Ops (`ever_ops_`, `ever_ops_gw_`)

Each metric is written as `` `name` type (labels) ``. The **type** is one of `counter`, `gauge` or `histogram`; a
histogram uses the shared buckets 5 ms … 60 s (`crates/core/src/metrics.rs`), and a p95 is computed from its
`_bucket` series. A label written as `label=a|b|c` is a **closed enum**: no other value is ever emitted.
`tools/check-metrics.mjs` holds the code to this table: every metric the code declares (`# TYPE`) or writes (a
sample line) must appear here, declarations with the same type; its known-bad control must fail.

A name in this table that the code does not emit is **reserved, not built**. The code emits: the API's two request
metrics, the worker's `ever_ops_jobs_total`, `ever_ops_job_duration_seconds` and `ever_ops_jobs_queued`,
`ever_ops_ever_one_event_pulls_total`, `ever_ops_signins_total`, `ever_ops_gw_inbound_requests_total`,
`ever_ops_gw_events_total`, `ever_ops_gw_degraded_mode`, `ever_ops_form_submissions_total`,
`ever_ops_web_ttfb_seconds` and the two `ever_ops_glitchtip_*` metrics.

**Closed enums used across rows** (unless a row lists its own set):

| Label | Values |
|---|---|
| `outcome` | `ok` \| `failed` |
| `status` | as the row lists; the HTTP `status` is the numeric code |
| `result` (usage reports) | `sent` \| `acknowledged` \| `rejected` \| `failed` |
| `from` / `to` (instance transitions) | the `instance_state` enum (migration `core_enums`): `requested` \| `provisioning` \| `enrolling` \| `ready` \| `working` \| `waiting` \| `paused` \| `suspended` \| `archiving` \| `destroyed` \| `failed` |
| `kind` (engagement kinds) | `agent` \| `team` \| `human` |
| `tier` | `engineer` \| `senior` \| `lead` |
| `mode` (agent mode) | `operated` \| `automated` |

| Area | Metrics |
|---|---|
| API | `ever_ops_http_requests_total` counter (route, method, status) · `ever_ops_http_request_duration_seconds` histogram (route, method, status) — the route label is the matched template, never the raw path |
| Worker | `ever_ops_jobs_total` counter (kind, outcome=ok\|failed — a failed attempt is retried later or parked) · `ever_ops_job_duration_seconds` histogram (kind) · `ever_ops_jobs_queued` gauge (kind: neither done nor parked) · `ever_ops_outbox_lag_seconds` gauge (age of the oldest undispatched outbox event; not emitted: the outbox dispatcher is not built) |
| Ever One events in (api-spec §8A) | `ever_ops_ever_one_event_pulls_total` counter (stream=provisioner\|inference, outcome=ok\|busy\|reset\|failed — a stream that only fails means Ever One's events stopped arriving); pushes count as `ever_ops_form_submissions_total{form="ever_one_event"}` and their application as `ever_ops_jobs_total{kind="platform.handle_event"}` |
| Activation | `ever_ops_activations_total` counter (channel=ever_now\|ever_works\|direct, kind, outcome) · `ever_ops_activation_duration_seconds` histogram (from purchase or hand-off to engagement `ready`) |
| Instances (Ever Ops view) | `ever_ops_instances` gauge (state, tier, kind, mode, backend, isolation=sandbox\|vm) · `ever_ops_instance_transitions_total` counter (from, to) · **`ever_ops_instance_heartbeat_age_seconds`** gauge (the maximum; alerted on; the only heartbeat-age series) · `ever_ops_instance_link_connections` gauge (the open `/v1/instance/link` WebSockets on `ops-instance`) · `ever_ops_enrollments_total` counter (outcome=ok\|refused, reason — the `enrollment_refused` reason codes) · `ever_ops_platform_requests_total` counter (op, outcome) · `ever_ops_platform_reconcile_diffs` gauge |
| Teams | `ever_ops_team_engagements` gauge (state, billing_mode=per_member\|team_rate) · `ever_ops_team_partial_ready_seconds` histogram (from the first member ready to all ready) · `ever_ops_team_hours_total` counter (team_rate: the union of members' activity per day, nearest 6 min) · `ever_ops_team_member_minutes_total` counter (per_member) |
| Trials | `ever_ops_trial_applications_total` counter (source=ever_now\|direct, kind=agent\|team, tier, status=submitted\|approved\|rejected\|expired, provider_h) · `ever_ops_trial_decision_seconds` histogram (submitted → decided) · `ever_ops_trial_grants_total` counter (source) · `ever_ops_trial_start_wait_seconds` histogram (mode; grant → scheduled start). Trials run on every tier and on teams. The $9 fee is charged by Ever Now and appears only as a payout line. |
| **Operator slot scheduler** | `ever_ops_slot_scheduler_runs_total` counter (outcome) · `ever_ops_slot_publish_lag_seconds` histogram (from an availability change to Ever Now's next slot being updated) · `ever_ops_operator_slots_free` gauge (provider_h, horizon=24h\|7d) · `ever_ops_next_slot_lead_seconds` histogram (kind=hire\|trial, mode) · `ever_ops_slot_conflicts_total` counter (a sold slot that is no longer free) |
| **Gate modes** | `ever_ops_engagements_gate_mode` gauge (mode=buyer_approves\|provider_decides\|no_gate) · `ever_ops_waiver_acceptances_total` counter (mode) · `ever_ops_gated_actions_total` counter (mode, outcome=approved\|trusted\|ungated\|rejected\|expired) · `ever_ops_gate_approval_latency_seconds` histogram (mode, approver=operator\|buyer, tier) · `ever_ops_deploys_total` counter (outcome, approval=per_deploy\|no_gate_opt_in) · `ever_ops_deploy_approval_latency_seconds` histogram |
| Human engagements | `ever_ops_time_logs_total` counter (status=pending\|approved\|disputed\|billed) · `ever_ops_time_log_minutes_total` counter (status) · `ever_ops_time_log_disputes_total` counter |
| Identity | `ever_ops_signins_total` counter (issuer=ever\|ever_id\|magic_link, outcome=success\|failure) · `ever_ops_identity_link_conflicts_total` counter |
| Providers | `ever_ops_provider_applications_total` counter (outcome=submitted\|confirmed\|declined\|invited\|activated) · `ever_ops_providers` gauge (status=onboarding\|active\|suspended\|offboarded) · `ever_ops_moderation_queue` gauge (kind=agents\|humans\|teams) · `ever_ops_moderation_turnaround_seconds` histogram |
| Meter | `ever_ops_meter_events_total` counter (kind) · `ever_ops_meter_lag_seconds` histogram (its SLO is a p95) · `ever_ops_billable_minutes_total` counter (tier, kind, provider_h) · `ever_ops_rollup_duration_seconds` histogram |
| Gateway (`ever_ops_gw_`) | `ever_ops_gw_inbound_requests_total` counter (tool, result=stored\|nothing_new\|challenge\|signature_invalid\|stale\|malformed\|unknown_app\|not_configured\|unavailable — a tool whose deliveries turn `signature_invalid` has a rotated or wrong secret) · `ever_ops_gw_degraded_mode` gauge (component=valkey: 1 while the router polls Postgres because Valkey is absent or down) · `ever_ops_gw_events_total` counter (channel_kind, kind) · `ever_ops_gw_actions_total` counter (kind — the agent-repo-spec §3.5 action kinds, outcome, approval_required=true\|false) · `ever_ops_gw_connector_errors_total` counter (connector, code) · `ever_ops_gw_delivery_latency_seconds` histogram · `ever_ops_gw_dead_letter_total` counter · `ever_ops_gw_stream_lag` gauge · `ever_ops_gw_token_unwrap_total` counter (connector-token data-key unwraps under the connectors KEK; anomaly alert, security spec §6.3.1) |
| Approvals | `ever_ops_approvals_open` gauge (kind, approver=operator\|buyer) · `ever_ops_approval_latency_seconds` histogram (kind, tier, approver) · `ever_ops_buyer_approvals_expired_total` counter |
| Purchases in | `ever_ops_ledger_entries_total` counter (type) · `ever_ops_evernow_purchases_imported_total` counter (outcome, trial=true\|false) · `ever_ops_evernow_purchase_to_activation_seconds` histogram · `ever_ops_hours_exhausted_total` counter (kind). There are no checkout, invoice or fee metrics: Ever Ops sells nothing. |
| **Usage reports out** | `ever_ops_usage_reports_total` counter (result) · `ever_ops_usage_report_ack_lag_seconds` histogram (sent → acknowledged) · `ever_ops_usage_reports_unacked` gauge (days waiting) · `ever_ops_usage_report_revisions_total` counter (reason=late_event\|incident_credit\|takeover\|dispute) · `ever_ops_usage_report_minutes_total` counter (kind, provider_h) |
| Payouts | `ever_ops_evernow_settlements_usd_total` counter (provider_h) · `ever_ops_settlement_unmatched_usd` gauge (Ever Now's payout against acknowledged reports) · `ever_ops_payouts_total` counter (status — the `payout_statements.status` set: draft\|approved\|processing\|paid\|failed\|held\|rolled_over\|informational; provider_h) · `ever_ops_payout_amount_usd_total` counter (provider_h) · `ever_ops_trial_fee_passthrough_usd_total` counter (provider_h) · `ever_ops_usage_passthrough_usd_total` counter (kind=machine\|storage\|egress\|inference — the signed `CostStatement` kinds; provider_h) · `ever_ops_payout_hold_usd` gauge · `ever_ops_stripe_connect_webhook_failures_total` counter. Ever Now pays Ever Ops; Ever Ops pays providers. |
| Catalogue | `ever_ops_catalog_sync_total` counter (target=evernow\|everworks, outcome) · `ever_ops_catalog_sync_lag_seconds` histogram (target) · `ever_ops_catalog_published` gauge (kind, target, provider_h) · `ever_ops_evernow_profile_links` gauge (status=requested\|creating\|active\|paused\|suspended\|error\|closed) · `ever_ops_evernow_listing_pushes_total` counter (outcome) · `ever_ops_evernow_mirror_age_seconds` gauge (the maximum) |
| **Retention and export-before-destroy** | `ever_ops_exports_total` counter (reason=offboarding\|hibernate\|trial_end\|incident, outcome=verified\|failed) · `ever_ops_export_before_destroy_success_ratio` recording rule (verified exports ÷ destroy requests, 1 h) · `ever_ops_destroy_blocked_no_export_total` counter · `ever_ops_hibernate_exports_pending` gauge · `ever_ops_retention_deletions_total` counter (kind=export\|memory\|recording) · `ever_ops_retention_overdue` gauge (must be 0) · `ever_ops_applicants_anonymised_total` counter |
| Forms | `ever_ops_form_submissions_total` counter (form=sign_in\|provider_application\|ever_now_webhook, outcome=accepted\|honeypot\|rate_limited\|unverified\|signature_invalid) |
| Errors | `ever_ops_glitchtip_events_forwarded_total` counter (app=ever-ops-web\|ever-ops-admin — browser events the `/_errors` tunnel delivered) · `ever_ops_glitchtip_up` gauge (app; 1 while deliveries succeed, emitted only where a DSN is configured) |
| Operators | `ever_ops_operator_load_instances` gauge (operator hashed, provider_h) · `ever_ops_review_latency_seconds` histogram (tier) · `ever_ops_sla_breaches_total` counter (kind, tier — so "an approval SLA breach on the Lead tier pages" can be written) |
| Web | `ever_ops_web_ttfb_seconds` histogram (route_group=public\|app\|console\|provider\|admin), served by the web and admin servers on their own metrics ports (`EVER_OPS_WEB_METRICS_PORT` 9091, `EVER_OPS_ADMIN_METRICS_PORT` 9092) · `ever_ops_lighthouse_score` gauge (CI measure results, public routes only). RUM web vitals come from a first-party beacon on public routes; they are stored in `analytics_events` and forwarded as PostHog `$web_vitals` by the §7 path. |
| Analytics forwarding (§7) | `ever_ops_analytics_events_total` counter (source) · `ever_ops_posthog_forward_total` counter (outcome) · `ever_ops_posthog_forward_lag_seconds` histogram |

### 2.2 Ever One (`co_`) — emitted by Ever One, see its specs

*Emitted by `ever-co/one` and only consumed by Ever Ops dashboards; the Ever One specs are canonical for the names
(its provisioning spec, inference gateway spec, and instance agent spec §10.1 for the `co_runtime_*` series). Listed
here so the registry is complete.*

| Area | Metric | Type / labels |
|---|---|---|
| Provisioning | `co_instance_state` (state, backend=kubernetes\|hetzner\|proxmox\|other_cloud\|nodes, isolation=sandbox\|vm, region, size), `co_instance_provision_duration_seconds` (backend), `co_instance_provision_failures_total`, `co_instance_job_duration_seconds` (op), `co_backend_capacity_used_ratio` (backend, region), `co_tenant_quota_used_ratio`, `co_instance_cost_eur_hour`, `co_cost_statement_total_usd` (provider_h) | |
| Exports and destroy | `co_instance_export_bytes`, `co_instance_export_duration_seconds`, `co_instance_wipe_duration_seconds`, `co_orphaned_resources` | export-before-destroy |
| Agent runtime (the full list: Ever One's instance agent spec §10.1) | `co_runtime_tasks_total` (adapter=claude-code\|codex\|openclaw\|openhands\|ever-zero, outcome), `co_runtime_spool_depth`, `co_runtime_version` (info), `co_runtime_secret_leases_total` (outcome) — **no heartbeat-age series here**: it is `ever_ops_instance_heartbeat_age_seconds` (§2.1) | |
| Inference | `co_inf_requests_total` (model_provider, model, class, status), `co_inf_tokens_total` (kind=input/output/cache_read/cache_write, model), `co_inf_cost_usd_total` (model, tier, provider_h), `co_inf_latency_seconds`, `co_inf_budget_events_total` (level), `co_inf_cap_used_ratio`, `co_inf_fallbacks_total`, `co_inf_kill_switch` (scope) | |

## 3. SLOs (prod)

| SLO | Target | Window | Alert when |
|---|---|---|---|
| API availability (`/v1/public/*`, `/v1/client/*`, `/v1/provider/*`) | 99.9 % | 30 d | burn rate > 2 for 1 h or > 10 for 5 min |
| Web TTFB p75 (`ops-app.ever.co`) | < 400 ms (SSR) | 7 d | p75 > 600 ms for 30 min |
| Provisioning `ready` (Ever One) | p95 < 8 min | 7 d | any instance > 15 min |
| Heartbeat freshness | 100 % of `working` instances < 2 min | — | age > 5 min (page operator) |
| Meter lag | p95 < 2 min | 7 d | > 10 min |
| Gateway inbound → instance delivery | p95 < 5 s | 7 d | > 30 s or dead letters > 0 |
| Approval review latency | per tier SLA (onboarding §7) | daily | breach (pager to on-call operator of that provider) |
| Inference gateway error rate (Ever One) | < 2 % | 1 h | > 5 % for 5 min (model provider) |
| Usage reports acknowledged | 100 % of closed days acknowledged by Ever Now within 24 h | daily | any day unacknowledged > 24 h |
| Slot publication | p95 < 15 min from an availability change to Ever Now's next slot | 7 d | > 1 h |
| Export-before-destroy | 100 % of destroys preceded by a verified export | — | any destroy without one (page; must never happen) |
| Usage and payout correctness | 0 diffs (meter vs usage reports vs Ever Now acknowledgements vs Ever Now settlements) | monthly | any diff |

## 4. Alert rules (routing label `notify`; severities page/ticket/info)

Page: heartbeat lost, approval SLA breach (Lead tier), connector error storm, db/valkey down, inference budget anomaly
> 2× daily cap, security kill switch triggered, payout transfer failed, Ever Now import failure (purchase paid but no
engagement within 15 min), **a destroy without a verified export** (`ever_ops_destroy_blocked_no_export_total` rising is the
gate working; any `instance.destroyed` without an export id pages), a usage report unacknowledged > 24 h (payouts and
refunds depend on it), `ever_ops_retention_overdue` > 0. Ticket: provision failed, "List on Ever Now" push failing > 1 h,
price mirror older than 1 h for a listed profile, slot publication lag > 1 h, trial applications waiting > provider SLA,
buyer approvals expiring > 20 % in a day, hibernation export failed, settlement unmatched > $0 for 48 h, Stripe Connect
webhook failures, dead letters, meter lag, catalogue sync failing > 1 h per target, platform reconcile diffs, image
drift, cert expiry < 14 d, disk > 85 % on a machine, parked jobs, GlitchTip down, form abuse spike.
Info: deploys, new release listed, trial started, new provider published, an engagement switched to
`provider_decides` / `no_gate`, an agent deploy to a production environment.

Provider-facing alerts (operators of one provider) are routed by the Ever Ops notifier from Postgres state,
not from Alertmanager, so no provider identity is needed in Prometheus labels.

## 5. Dashboards (Grafana, folder "Ever Ops")

1. **Overview** — SLO panels, request rates, error budgets, deploy markers.
2. **Activation and catalogue** — activations by channel, purchase → ready funnel (incl. Ever Now → Ever Ops),
   "List on Ever Now" pushes and price-mirror age, catalogue sync lag per target, published entities by kind.
3. **Instances and teams** — states by tier/kind/isolation, team readiness, heartbeat ages, platform requests and
   reconcile diffs, exports and export-before-destroy ratio, retention deletions; links to the Ever One folder.
4. **Gateway** — events/actions per channel, connector errors, delivery latency, approvals open, dead letters.
5. **Inference spend** (from `co_inf_*`) — tokens and USD by model/tier/provider_h, budget events, fallback
   rate, cost per billable hour (joined with `ever_ops_billable_minutes_total`).
6. **Usage and payouts** — purchases imported, usage reports sent / acknowledged / rejected / failed and ack lag,
   revisions by reason, Ever Now settlements vs acknowledged reports, payouts, trial pass-through lines and Ever One
   usage at cost by provider_h, holds. No buyer billing panels — checkout, fees and refunds are Ever Now's.
7. **Operators and gates** — load per operator, review latency by tier, SLA breaches, queue age; **slot scheduler**
   (free slots, next-slot lead time for hires and trials, publication lag); **gate modes** (engagements per mode,
   approval latency by mode and approver, trusted/ungated executions, deploys and deploy-approval latency) per
   provider_h.
8. **Web** — TTFB per route group, public-route RUM and Lighthouse gate history, 404s.

Folder "Ever One" (owned by `ever-co/one`): machines by backend/region, provisioning funnel,
capacity, cost, runtime versions and spool depth, inference gateway health.

## 6. Logs and retention

Loki: 30 d hot for app logs, 90 d for audit-relevant logs (the audit *events* themselves are in Postgres per
the security spec, 2 years); machine logs shipped by Ever One with `instance_id`, customer data
redacted; gateway message bodies are **not** logged (the diary holds the customer-visible record). Traces
14 d.

## 7. Product analytics (PostHog + own copy)

Events: `activation_started`, `activation_completed` (channel), `trial_applied`, `trial_approved`,
`trial_granted`, `trial_started`, `trial_converted`, `buyer_approval_decided`, `gate_mode_selected` (mode),
`deploy_permission_enabled`, `retention_set`, `time_log_approved`, `provider_applied`, `listed_on_ever_now`,
`evernow_purchase_imported`, `buy_more_hours_clicked` (link out to Ever Now), `team_hired`, `agent_viewed`,
`team_viewed`, `connection_installed` (connector), `approval_decided`, `diary_viewed`, `payout_statement_viewed`,
`cta_clicked` (location) — each also inserted into `analytics_events` (data-model spec) by the API so no
third party is the only copy; consent-gated on public routes; no PII in properties beyond hashed customer
and provider ids.

**Outbound path (the only one):** browser → first-party `/v1/public/events` (and the RUM beacon) on the app
origin → the `api` role writes `analytics_events` → the `worker` role's `analytics.forward` job batches the rows to
PostHog (`EVER_OPS_POSTHOG_HOST` — PostHog EU cloud or a self-hosted PostHog; project key `EVER_OPS_POSTHOG_KEY`). **No PostHog browser SDK and no direct browser → PostHog request**; the worker's
NetworkPolicy egress lists the PostHog host; unset host = no forwarding
(self-host default, §9); forwarding failures retry and never block the own-DB write.

## 8. Error tracking

**Self-hosted GlitchTip**, Sentry SDKs pointed at it (Rust `sentry` crate, browser SDK). One GlitchTip project per app and env
(`ever-ops-web`, `ever-ops-admin`, `ever-ops-api`, `ever-ops-worker`, `ever-ops-gateway`); DSNs from the environment
(`EVER_OPS_GLITCHTIP_DSN*`); browser events through the app origin's `/_errors` tunnel (no third-party request from
the page); release tagging with image sha; the server tags every event with its `role` and the environment
(`EVER_OPS_ENV`, else from the public host), and a process running one role reports to
`EVER_OPS_GLITCHTIP_DSN_<ROLE>` when that DSN is set (deployment-spec §2.3), else to the shared server DSN; alert to the `notify` channel on a new issue in prod; PII scrubbing enabled;
event retention 90 days. Ever One's apps get their own projects (Ever One specs). No Sentry SaaS.

## 9. Self-hosted instances

The all-in-one image exposes the same `/metrics`, `/healthz`, `/readyz` and JSON logs; a self-hosting agency
scrapes them with its own stack (no example Prometheus or Grafana files ship with the release). GlitchTip DSN optional
(`EVER_OPS_GLITCHTIP_DSN`). **No telemetry is sent to
Ever**; PostHog forwarding (§7) is off unless the agency sets its own `EVER_OPS_POSTHOG_HOST`
and key. The `provider_h`
hash key is generated per instance on first boot.
