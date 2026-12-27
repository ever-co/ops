# Ever Ops operator console — specification (`ops-app.ever.co/console`)

> The console lives under **`/console`**: `ops-app.ever.co/console/*` and `ops-admin.ever.co/console/*`; the
> `ever_ops_web_ttfb_seconds` route group is `console`.

The operator console is the work surface of provider staff (operators, lead operators, provider admins) and of Ever
Ops staff. It implements architecture §6 (operator plane). Provider staff use it at `ops-app.ever.co/console` on the
one `ops-app.ever.co` session, authorised with **provider scopes** through `/v1/provider/{p}/console/*`; Ever Ops
staff use `ops-admin.ever.co/console` with `platform.*` scopes. **Operators see only their provider's instances;
Ever Ops staff see all.** Only **operated** agents (badge **Operated**) have an operator and produce needs-a-look work
items; **automated** agents (badge **Automated**) have none (§3.2A). Companion runbooks live in
[`../runbooks/`](../runbooks).

> **What is built.** The queue page `/console` on `ops-app.ever.co`: the open items, most urgent first; an operator claims
> an item and approves or rejects the approval it carries. The API behind it also edits a held payload
> (`…/console/queue/{id}/edit`) and serves the daily reports (read, edit the draft, mark as sent). Items come from Ever Now
> sales and activations, Ever One machine events and offboarding; agents' own requests do not reach the queue, because the
> agent endpoints of the Instance API are not served. Operators' certifications are managed in the provider portal.
> **Not built:** every other route of §4.2, the other actions of §3.6, SLA timers and escalation (§3.3, §3.4), the instance,
> engagement and team views (§5, §6), sessions, the report's draft, composer and delivery (§7), load, slots and coverage
> (§8), notifications (§10), and the console on `ops-admin.ever.co`. Those sections are the design.

## 0. Assumptions

| # | Assumption (source) |
|---|---|
| A1 | Routes under `/console` inside `ops-app.ever.co` (customer app + provider portal + console, one SolidStart app, Ever Ops README §6) for provider staff, on the **one `ops-app.ever.co` session** holding a provider membership **and a TOTP presented within the 12 h provider window** — always for the `provider_owner` / `provider_admin` / `provider_billing` roles, for operators when the provider's policy requires it (api-spec §1.3, §1.3.2), origin guard, and a scope gate that renders a real 403 naming the missing scope. The API and customer-app specs use one session with an area switcher. The same console module is mounted at `ops-admin.ever.co/console` (own origin) for Ever Ops staff. |
| A2 | Every provider-staff action goes through **`/v1/provider/{provider}/console/*`** and passes `require_provider_scope` (`provider.console.operate`, `provider.instances.attach`, …); Ever Ops staff reach the same handlers through `/v1/staff/console/*` with `platform.console.operate` / `platform.instances.attach` / `platform.act_on_behalf`. Every action writes its `audit_events` row **inside the action's own transaction** (Ever Now's `AuthorisedAction` pattern). No action without its audit row. |
| A3 | Live views use the SSE hub `/rt/sse`; the only socket is the terminal pane, which rides the Fleet session attach path (Ever One's session daemon on the machine). |
| A4 | Each instance machine is an **Ever One** machine whose agent runtime registers it as a Fleet node: health = the node's health snapshot (relayed by Ever One's health stream), interactive sessions = the Fleet session daemon (viewer/driver, recording, re-watch) through Ever Ops's session broker (Ever One's instance agent spec §12). On a machine without them the console falls back to SSH over Tailscale (§5.6). |
| A5 | The item shape extends the Fleet one (`{ id, nodeId, severity, kind, title, detail, action?, since }`) so Fleet producers feed this queue untranslated. |
| A6 | SLAs = onboarding §7. Business hours = the assigned operator's calendar, EET 09:00–18:00 Mon–Fri by default. |
| A7 | Agent time is billed only in `working`; supervision and take-over time are not agent time ([`metering-billing-spec.md`](metering-billing-spec.md)). |
| A8 | Operators are **provider staff** (`provider_members` with an operator role; for Sample Agency, its own staff), signed in by magic link or an OIDC issuer (Ever ID on the hosted service); TOTP per the provider's operator policy, and a fresh second factor or sign-in for P1 approvals. Clients never see tokens or model names. |
| A10 | **Provider scoping.** Every row the console reads carries `provider_id`; a provider-staff session is bound to exactly one provider and every query is filtered by it in the data layer. Ever Ops staff sessions are unscoped and every write they make on a provider's item is flagged and audited. |
| A11 | **Teams** ([`teams-spec.md`](teams-spec.md)): an engagement may carry `team_id`; its instances carry `team_member_ref`; the team's lead operator is accountable for the team's output and sends one daily report (§7.4). Each **operated** agent member has its own operator (`team_members.operator_person_id`; any certified operator of the provider, one human may drive many agents) — the lead is not required to be certified for every member. |
| A12 | **Operated vs Automated.** `agent_instances.managed` is frozen at provisioning. **Operated** instances have an operator, produce needs-a-look items and pass the operator gate **in every gate mode**. **Automated** instances have **no operator and no assignment**; what the gate does with their irreversible actions (deploy, delete, spend, external messages) depends on the engagement's gate mode (§3.5A): `buyer_approves` (default) routes them to the **buyer** (`approvals.approver_kind = buyer`, customer app §3.3); the provider remains responsible. The console never asks an operator to approve an automated agent's action. |
| A13 | **Gate modes.** `engagements.gate_mode` ∈ `buyer_approves` (default) · `provider_decides` · `no_gate`, chosen by the customer per engagement; the latter two need a recorded, versioned **waiver acceptance** (`waiver_acceptances`). The console shows the mode on every instance, item and engagement header and never lets an operator change it. |
| A14 | **Slots.** Operated agents and teams are slot-based like humans: operators and leads keep **slot calendars** (`operator_slots`); trials and hires of operated agents/teams are booked into the next free slot (`slot_bookings`); automated agents start instantly. The calendar is the console's (§8.4); Ever Ops pushes the resulting availability / next slot to the Ever Now listing. |
| A15 | **Look and errors.** Dark theme by default (an absent choice is dark, the OS is not consulted, light only by the toggle, stored per user), the Ever Now kit's system font stack, the kit on every route; client errors reported to self-hosted **GlitchTip** with PII scrubbing, metrics to Prometheus/Grafana, logs to Loki, OpenTelemetry traces (observability spec). |

## 1. Goals and non-goals

**Goals.** One operator runs 4–8 instances across 1–3 engagements from one screen; no side effect
reaches a client without a human decision or approved policy; every decision is audited; SLAs show
before they breach; a daily report takes < 10 min per client (one per team engagement); a provider
never sees another provider's data. **Non-goals:** customer UI (the `ops-app.ever.co` customer
app), catalogue/team/rate-card editing (the provider area, specified with the admin spec), billing
operations and payouts, provider onboarding (Ever Ops staff in `ops-admin`), building agent releases, AI
approvals.

## 2. Users, roles and permissions

### 2.1 Roles

| Role | Who | Owns |
|---|---|---|
| **Operator** | Product Engineer — AI Operator, certified for ≥ 1 agent. | The instances assigned to them; the queue items of those instances; the daily reports of their engagements. |
| **Lead operator** | Senior operator who leads an engagement (runs the diagnosis call and plan, onboarding §3). One per engagement; for a team engagement, the team's lead (teams spec §1). | Everything an operator owns, for all instances of their engagements; assignments within their engagements; certification sign-off for agents they are certified on; on-call rotation membership. |
| **Provider admin** | The provider's owner and ops staff (for Sample Agency: the owner and its ops staff). | Everything **within their provider**; operator records; ratio limits; break-glass; recording policy; offboarding wipe request. |
| **Ever Ops staff** | Platform operations (`ops-admin.ever.co`): on-call, security, support. Not operators. | Read across all providers; platform incidents; kill switches; second-person confirmation of offboarding wipes; acting on a provider's item only with an incident or provider-request reason, labelled "acted as Ever Ops staff". |

These are console roles over the **data-model enum**: *Operator* = `provider_role = operator`; *Lead
operator* = an `operator` (or admin) holding the `assignment_role = lead_operator` on that engagement (an assignment,
not a provider role); *Provider admin* = `provider_owner` or `provider_admin`; `provider_billing` has no console
capability. Interns are **operators with `supervised = true`** (the `provider_members.supervised` bool):
every approval they make on a client-facing item is held as "pending co-sign" until a certified non-supervised
operator on the engagement co-signs (§3.6).

A person may hold several provider roles; scopes are additive within the provider. Ever Ops staff
roles are never combined with provider roles in one session. Clients' own roles (`owner`, `member`,
`viewer`, onboarding §6) never receive console scopes.

### 2.2 Scope vocabulary

Scopes are checked by `require_scope` and mirrored in `authority.ts` for the UI gate:
`queue.read`, `queue.act`, `queue.reassign`, `instance.read`, `instance.control`,
`instance.machine`, `instance.release`, `memory.write`, `session.view`, `session.drive`,
`session.breakglass`, `session.recording.policy`, `post.as_agent`, `report.send`,
`budget.override`, `engagement.read`, `engagement.notes`, `assignment.write`, `cert.signoff`,
`operators.admin`, `offboarding.confirm_wipe`, `audit.read`, plus `team.read` and `team.manage`
(member replacement, §6.1) and the Ever Ops staff scopes `platform.read_all`, `platform.kill_switch`,
`platform.act_on_behalf`. These fine-grained console capabilities are **derived** from the closed API
scope lists (api-spec §1.3.2): `provider.console.operate` grants the queue, instance,
memory, report, team and engagement capabilities per the matrix below and the member's role;
`provider.instances.attach` grants `session.*`; `provider.operators.manage` grants `assignment.write`,
`cert.signoff`, `operators.admin`; Ever Ops staff get theirs from `platform.console.operate`,
`platform.instances.attach`, `platform.read_all`, `platform.kill_switch`, `platform.act_on_behalf` and the
`platform.*` incident scopes — the three console scopes are members of the **closed staff scope list (31 scopes,
canonical in api-spec §1.3.1; admin spec §1.1)**, owned by this spec. In the matrix, **own** = instances where the user is the assigned or
coverage operator (§8.3); **eng** = any instance of an engagement the user leads (for a team: every
member instance); **any** = all instances **of the user's provider**; **all** = every provider
(Ever Ops staff only).

### 2.3 Permissions matrix

| Capability | Operator | Lead operator | Provider admin | Ever Ops staff |
|---|---|---|---|---|
| See queue | own | eng + own | any | all (read) |
| Act on queue item (approve, edit, reject, ask client, snooze) | own | eng + own | any (admin acts are flagged "acted as admin") | snooze/resolve all; approve/edit/reject only with `platform.act_on_behalf` + reason, flagged "acted as Ever Ops staff" |
| Approve an item a supervised operator approved (co-sign) | own engagement, if not supervised | eng | any | — |
| Reassign an item | own → any certified operator of the same provider with capacity | eng | any | — (asks the provider admin) |
| Take over (pause agent + drive session) | own | eng | any | — (break-glass only) |
| Instance controls: pause / resume / hold / restart task / stop task | own | eng | any | pause / hold all (kill switch); others — |
| Restart machine, re-run smoke eval | — | eng | any | all (platform incident) |
| Upgrade / roll back release | — (request via queue) | eng | any | roll back all (yanked release) |
| Edit client memory | own | eng | any | — |
| Attach as viewer | own | eng | any | all, with reason (audited, client-visible) |
| Attach as driver | own | eng | any | — |
| Break-glass SSH | — | eng, with reason | any, with reason | all, with reason (platform incident) |
| Turn recording off | — | — | yes, with reason (client-visible audit entry) | — |
| Post as agent | own | eng | any | — |
| Send daily report | own engagements | eng (team report: the team's lead) | any | — |
| Raise token budget for one task | up to 1.5× | up to 3× | any | all (incident) |
| Engagement view / notes | own engagements | eng | any | all (read) |
| Team view / replace a team member | own (read) | eng | any | all (read) |
| Assign operator to instance | — | eng (certified operators of the provider only) | any | — |
| Certification sign-off | — | agents they are certified on (not for themselves) | any (not for themselves) | — |
| Operator records, ratio limits, on-call | — | read | write | read all |
| Confirm offboarding wipe | — | request | request; or confirm a lead's request (≠ requester) | confirm (second person from a different organization) |
| Read audit log | own actions | eng | any | all |

Denials are audited (`staff.denied`, scope + target) and rendered as a real 403 naming the scope. A
provider-staff request for another provider's resource returns **404**, never 403, so ids do not
leak across providers.

> **Key rules.** Approving an item needs certification on the instance's agent: a lead operator who is not certified
> on it may only snooze or reassign that agent's items. Operator sessions on client instances are always recorded;
> the client sees in its audit trail that a session happened and how long it lasted, and gets the recording itself
> only on request. Minutes credits for incidents or complaints (usage-report adjustments sent to Ever Now; money
> refunds are Ever Now's): a lead operator up to 4 h per engagement per month, a provider admin above that; credits
> for platform incidents (Ever Ops or Ever One at fault) are issued by Ever Ops staff and not charged to the provider.

## 3. Needs-a-look queue

### 3.1 Item model

Stored in the table `needs_a_look_items` (data-model). One row per open problem;
producers upsert by `dedupe_key`, so a repeated signal refreshes `last_seen_at` instead of creating
a duplicate.

```
NeedsALookItem {
  id               UUIDv7
  kind             enum (§3.2)            subkind  text?   (e.g. approval kind)
  dedupe_key       text unique where state in (open, snoozed, in_progress, pending_cosign, waiting_client)
  provider_id      (owning provider; every query filters on it, A10)
  engagement_id, client_org_id, team_id?, instance_id?, task_id?, node_id? (Fleet node; = nodeId in Fleet shape)
  owner_operator_id   (assigned operator at raise time; follows reassignment)
  priority         P0 | P1 | P2 | P3     severity  critical | warn | info   (Fleet-compatible: P0→critical, P1→warn, P2/P3→info)
  title, detail    plain language, ≤ 120 / ≤ 600 chars, no secrets (redacted at write)
  payload          jsonb, per kind (§3.2)
  raised_at, last_seen_at, sla_policy (§3.4), sla_due_at, sla_paused_ms
  state            open | in_progress | pending_cosign | waiting_client | snoozed | resolved | superseded
  claimed_by?, claimed_at?, snoozed_until?, snooze_reason?
  resolution?      approved | edited_approved | rejected | taken_over | asked_client | auto_cleared | superseded | dismissed
  resolution_reason?, resolved_by?, resolved_at?
  source_event_id  (task_event / meter / health / gateway event that raised it)
}
```

Transitions: `open ⇄ in_progress` (soft 10-min claim, renewed while focused) · `⇄ snoozed` ·
`→ pending_cosign` (supervised operator approved) · `→ waiting_client` (ask client) · `→ resolved`
(action done, or producer reports `auto_cleared`) · `→ superseded` (producer withdraws: PR closed,
task cancelled, instance archived). Resolved items stay in the "Done" tab 90 days; audit forever.

### 3.2 Catalogue of item types

Seventeen types; the five marked + exist because the runbooks need them.
Default priority / SLA by tier follow §3.3–3.4.

| # | `kind` | Raised when | Producer | Base priority | SLA policy |
|---|---|---|---|---|---|
| 1 | `review.pr` | Agent marks a PR ready (`pr.ready` in `outbound_requires_approval`) | gateway policy | P2 | `review` |
| 2 | `review.deliverable` + | Held chat reply, doc, ticket comment or e-mail (`message.reply` / `message.post` / `message.external`, `email.send`, `comment.issue` / `comment.pr` — agent-repo §3.5) | gateway policy | P2 (P1 if client is live in the thread) | `review` |
| 3 | `question.client` | Agent drafts a question only the client can answer | instance agent `question.raise{audience:client}` | P2 | `question` |
| 4 | `question.operator` | Agent asks the operator (ambiguity, missing access, harness permission prompt) | instance agent; Fleet `session-needs-you` (`question`, `permission`) | P1 | `question` |
| 5 | `task.stuck` | `working` with no progress for the manifest's `stuck_after_minutes` (default 30: no commit/file change/message, or loop detector), or `waiting(operator)` > 30 min | worker `stuck-detector` over `task_events` | P1 | `incident_soft` |
| 6 | `budget.tokens` | Hourly model budget (`[models.budget]`, priced by the Ever One inference gateway, the "LLM proxy") at 80 % (`budget.soft`) or 100 % (`budget.hard`: the gateway returns 429, task → `waiting_operator`) | LLM proxy (inference gateway) / instance agent | P3 / P1 | none / `incident_soft` |
| 7 | `approval.action` | Agent requests a policy-listed action; `subkind` per §3.5 | gateway policy | per subkind | per subkind |
| 8 | `release.eval_failed` | Post-upgrade smoke eval or nightly canary eval fails | instance agent / worker `eval.canary` | P1 | `incident_soft` |
| 9 | `client.unanswered` | Client message to agent/operator with no human or approved reply at 50 % of the `question` SLA | gateway | P2, escalating | `question` |
| 10 | `instance.unhealthy` | `failed`; heartbeat lost > 3 min; Fleet `disk-low`, `node-throttled`, `node-quarantined`, `node-upgrade-required`; provision smoke fail | instance agent / Fleet / worker | P0 (failed, heartbeat) · P2 (Fleet warn) | `incident_hard` / `review` |
| 11 | `cost.anomaly` | Tokens/working hour > 2× release 7-day p50; spend today > 1.5× engagement 14-day p90; hours today > 1.5× (weekly cap ÷ working days) | worker `cost.watch` hourly | P2 | `review` |
| 12 | `engagement.offboarding_due` | End date ≤ 5 business days; client stop; retention ends ≤ 3 days | worker `lifecycle.watch` daily | P2 (P1 ≤ 1 day) | `deadline` |
| 13 | `trial.expiring` | Trial ≥ 75 % of its hours; idle > 3 business days; ended without purchase for 2 business days | metering / worker | P2 | `deadline` |
| 14 | `hours.threshold` + | Hours balance (the engagement's pools: Ever Now purchases imported as `ever_now_slot` pools, trial, credits) at 80 % / 100 % or weekly cap reached (instance `suspended` at 0 until more hours are bought on Ever Now) | metering | P3 / P1 | `deadline` |
| 15 | `report.due` + | Daily report not sent at T−30 min | worker `report.scheduler` | P2 (P1 after T) | `deadline` |
| 16 | `security.suspicion` + | Outbound redaction hit; injection pattern acted on; tool outside allowlist; unexpected VM egress; out-of-policy secret read; client reports a leak | redactor / instance agent / proxy / Fleet / manual | P0 | `incident_hard` |
| 17 | `engagement.kickoff_due` + | Instance `ready` with no kickoff brief confirmed (for a team: the team's brief, raised against the lead) | Ever Ops provisioning steps 5–6 (architecture §4.3) | P2 | `review` |

### 3.2A Automated (unmanaged) instances

Automated instances never raise **work items** — kinds 1–4, 7, 9 and 15 do not exist for them: their
held actions follow the gate mode (§3.5A; in the default `buyer_approves` they become buyer approvals in the
customer app), questions go to the customer's channel as the agent ("I need your answer to continue"), and
there is no daily report author (the customer gets the automated daily summary). Their **health and safety** signals still need a human of the provider: kinds 5, 6, 8,
10, 11, 13, 14, 16 and 17 are raised with `owner_operator_id = NULL` into the provider admins' **Automated**
lane (a saved view, `queue:provider:<id>` topic), same priorities and SLAs. A read-only
**Buyer approvals pending** lane lists what automated agents are waiting on (age, action kind, customer),
so the provider can nudge its customer; it has no approve button.

Items named in sibling specs map onto these kinds as `signal`/`reason` values: provisioning
`provision_failed`, `memory_mirror_failed`, orphaned machine → 10; `upgrade_failed` → 8; wipe
check failed, suspended 30 days → 12; LLM proxy `budget.soft`/`budget.hard` → 6.
`waiting(x)` in this spec is the `waiting` state with reason `x` (`waiting_operator` elsewhere).

**Payload fields per kind** (in addition to the common fields):

| `kind` | `payload` |
|---|---|
| `review.pr` | `repo`, `pr_number`, `pr_url`, `head_sha`, `base`, `title`, `summary`, `files_changed`, `additions`, `deletions`, `checks`, `bot_reviews` (unresolved threads per bot), `task_link`, `diary_minutes`, `target_on_approve` (`ready_for_review` · `request_review:<user>` · `merge_allowed`) |
| `review.deliverable` | `channel`, `thread_ref`, `in_reply_to` (redacted), `draft_body`, `attachments[]`, `format`, `client_waiting_since` |
| `question.client` | `question`, `context`, `options[]?`, `blocking`, `proposed_channel`, `thread_ref?`, `default_if_no_answer?` |
| `question.operator` | `question`, `context`, `options[]?`, `harness_prompt?`, `fleet_attention_key?` (`fleet-session:<id>:<reason>:<promptId>`), `session_id?` |
| `task.stuck` | `stuck_since`, `last_progress_event`, `detector` (`no_progress`/`loop`/`waiting_operator`/`harness_error`), `last_tool_calls[≤5]` (names), `tokens_since_progress`, `working_minutes_since_progress` |
| `budget.tokens` | `threshold`, `tokens_this_hour`, `budget`, `top_models[]`, `task_id`, `projected_hour_tokens` |
| `approval.action` | `action_kind`, `action_payload` (`Action{instance,kind,payload}`, redacted), `risk_note`, `reversible`, `dry_run?` |
| `release.eval_failed` | `release_from`, `release_to`, `eval_suite`, `failed_cases[]`, `logs_ref`, `auto_rollback_done` |
| `client.unanswered` | `channel`, `thread_ref`, `client_user`, `message_excerpt` (≤ 280, redacted), `received_at`, `agent_ack_sent` |
| `instance.unhealthy` | `signal`, `instance_state`, `last_heartbeat_at`, `health_snapshot`, `fleet_item_id?`, `provider_event?` |
| `cost.anomaly` | `metric`, `observed`, `baseline`, `window`, `top_tasks[]`, `top_models[]` |
| `engagement.offboarding_due` | `reason` (`end_date`/`client_stop`/`retention_ending`), `due_at`, `export_requested`, `checklist_progress` |
| `trial.expiring` | `trial_grant_id`, `hours_used`, `hours_total`, `idle_days`, `purchase_status` |
| `hours.threshold` | `block_id`, `threshold`, `hours_remaining`, `weekly_cap`, `invoicing_mode`, `suspend_at_zero` |
| `report.due` | `report_date`, `scheduled_at_client_tz`, `draft_id?` |
| `security.suspicion` | `signal`, `evidence_ref` (ids, never the secret), `matched_rule`, `content_blocked`, `instance_auto_paused` |
| `engagement.kickoff_due` | `ready_at`, `brief_path`, `confirmed_by?` |

### 3.3 Priority rules

1. Base priority from §3.2. 2. **SLA escalation:** +1 step at 75 % of the window; at breach P1
and on-call notified (§10); P0 pages instead. 3. **Client live:** kinds 2 and 9 on a thread the
client wrote in during the last 15 min → at least P1. 4. **Lead tier:** `review`/`question` items
start one step higher. 5. **Blocking:** an item holding the instance in `waiting(operator)` > 30
min → at least P1. 6. **Sort:** priority, `sla_due_at`, `raised_at`.

### 3.4 SLA timers

| Policy | Clock | Engineer tier | Senior tier | Lead tier |
|---|---|---|---|---|
| `review` (onboarding §7 "operator review window") | business hours | 1 business day | same business day (by 18:00 operator local, or 4 business hours if raised after 14:00) | 4 business hours |
| `question` ("operator response to a question") | business hours | 4 business hours | 2 business hours | 1 business hour |
| `incident_soft` (agent blocked, not dangerous) | business hours | 1 business hour | 1 business hour | 30 business min |
| `incident_hard` (P0) | wall clock, 24/7 | ack 15 min, mitigate 60 min | same | same |
| `deadline` | wall clock | due date − lead time in the payload | same | same |

The clock **pauses** while `waiting_client` or the engagement is paused; snoozing does not pause
it. Timers show remaining time: > 50 % normal, 25–50 % amber, < 25 % red, "breached n min ago".

### 3.5 Approval subkinds (`approval.action.subkind` = an agent-repo-spec §3.5 action kind)

The subkind is always a kind of the **one vocabulary** of agent-repo-spec §3.5; the console has no kinds of its
own (deploys are `deploy.production` / `deploy.preview`, closing a ticket is `issue.close`, a protected-branch write
is `branch.push_default` (platform floor — never approvable), an external call with client credentials is
`secret.read`, and spending is `spend.external`).

| Subkind (§3.5 kind) | Priority | Notes |
|---|---|---|
| `pr.ready` / `message.reply` / `message.post` / `message.external` / `email.send` | → kinds 1 / 2 | instant acks (`auto_ack_chat`) need no approval |
| `pr.merge` | P1 | class C: only when a client owner enabled "agent may merge"; the operator reviews first and Approve **forwards** it to the client, who approves each merge (never trusted, never standing) |
| `deploy.production` / `deploy.preview` | P1 / P2 | **allowed with explicit client approval**, in every gate mode: only to an environment a client owner enabled for the engagement ("agent may deploy to <env>", default off); for `deploy.production` the operator reviews first (Approve here **forwards** it to the client, it never deploys by itself) and the client approves **each** deploy in the customer app — operated instances never run on a standing consent (that exists only for automated agents under `no_gate`); credentials scoped and short-lived; every deploy audited. Runs through the client's CI from a reviewed PR |
| `secret.read` | P1 | leases one secret for one operation (also the gate for third-party API calls with client credentials); never shown in the console |
| `dependency.add` | P2 | new package or major bump; payload has licence + advisory scan |
| `migration.run` | P1 | against any shared (non-ephemeral) database, through the client's CI |
| `issue.close` | P3 | closing/cancelling a client ticket |
| `repo.create` / `webhook.create` / `branch.delete` | P1 | the client asked for it in writing (link); protected-branch writes and force-pushes are the platform floor and refused outright |
| `spend.external` | P1 | anything that costs the client money |

`agent.toml [policy]` picks the subkinds; an engagement may add more, never remove defaults
without a lead operator + provider admin.

### 3.5A Gate modes from the operator's side

The customer picks the mode per engagement in the customer app (`engagements.gate_mode`); `provider_decides` and
`no_gate` exist only with a recorded waiver acceptance (who, when, waiver text version). The console shows the
mode as a chip on the engagement, instance and item headers, with the waiver's version and date on hover.

| Mode | Operated instances | Automated instances | Production deploys (`deploy` to a prod env) |
|---|---|---|---|
| `buyer_approves` (default) | operator gate as §3.5–§3.6; client-facing kinds the policy marks for the client go on to the client after the operator | gated actions → **buyer approvals** (customer app); nothing in the operator queue | allowed with explicit client approval: env enabled by a client owner, operator reviews first (operated), the client approves each deploy |
| `provider_decides` | **the operator gate holds for every gated action** (§3.6) — operated instances keep it in every mode and the provider's `trusted_action_kinds` never bypass it; after the operator's approval a trusted kind needs no further client step, every other client-facing kind goes on to the client | kinds in `trusted_action_kinds` (never `deploy.*` or `pr.merge`) pass, recorded as `auto_decision = trusted_kind`; every other gated action → buyer approval; the customer waived claims against the provider and Ever for actions in this mode | as `buyer_approves`: allowed with explicit client approval |
| `no_gate` | the operator gate stays (operated agents keep it regardless of mode); merges and production deploys still go to the client **each time** — no standing consent for operated instances | **nothing else stops** the agent; each action that would have been gated is executed and logged (`auto_decision = no_gate`), visible in the instance stream and the client audit; merges still need the client | operated: one-off client approval per deploy; automated: one-off per deploy, or the **standing approval** the client gave once at activation as a separate explicit opt-in (consent artefact `deploy_consents`, per enabled environment); the waiver never covers deploys |

Rules: an operator never changes the mode, the trusted list, a waiver or a deploy consent (the provider admin edits
the trusted list; the customer owns the mode and the consents); a mode change applies to actions requested after it
and withdraws any standing deploy consent when the mode leaves `no_gate`; an approve on a `deploy.production` or `pr.merge` item forwards it to
the client and shows "Waiting for the client's approval" until the client decides (operated instances never run on the
standing consent, which exists only for automated agents under `no_gate`).

### 3.6 Actions

| Action | Applies to | Effect | Required input | Resulting events | Audit action |
|---|---|---|---|---|---|
| **Approve** | 1, 2, 7 | Gateway executes the held action with the client's tokens; item resolved; instance leaves `waiting(operator)` — except `deploy` and client-approval kinds of the engagement's gate mode (§3.5A), which are forwarded to the client and execute only on the client's approval | fresh TOTP (≤ 10 min) for P1 subkinds | `approval.granted` → `action.executed` / `action.failed` (re-opens with the error), or `approval.forwarded_to_client` | `staff.queue.approve` |
| **Edit and approve** | 1 (PR title/body/labels/reviewers), 2 (body, attachments), 3 (text), 7 (editable fields) | As Approve with the edited payload; original-vs-sent diff stored | edited payload | `approval.granted{edited, diff_ref}`; diff sent to the agent as feedback | `staff.queue.edit_approve` |
| **Reject with reason** | 1, 2, 3, 7 | Action dropped; reason sent to the agent; mode **return** (continue with feedback) or **drop** (task stops, `waiting(operator)`) | reason ≥ 10 chars; mode | `approval.rejected{mode}`, `task.feedback` | `staff.queue.reject` |
| **Take over** | 1–8, 10, 16 | Instance → `waiting(operator_takeover)` (not billable); harness paused; session opens as driver (§5.6). End: resume with note / done by operator / hand back with feedback | — | `task.taken_over`, `session.attach.drive`, `task.handed_back` | `staff.queue.take_over` |
| **Ask client** | 3, 4, 9, 11, 13, 14 | Message (prefilled from the agent's question) to the client channel as operator or agent; item → `waiting_client`, instance → `waiting(client)` if blocked; the client's reply on the thread resolves it and reaches the agent | message; identity | `client.asked`, `client.answered` | `staff.queue.ask_client` |
| **Answer** | 4 | Free text or one of `options`; for a Fleet permission prompt exactly the CLI's options | answer | `operator.answered` (+ Fleet `session.answer{key,answer}`) | `staff.queue.answer` |
| **Snooze** | all but P0 and 16 | Hidden until `snoozed_until`; SLA keeps running; beyond SLA − 10 % needs a reason | 15 min / 1 h / 4 h / next morning / custom | `nal.snoozed` | `staff.queue.snooze` |
| **Reassign** | all | Item (optionally the whole instance) to an operator certified for the agent and under limit; receiver notified | target; reason | `nal.reassigned` (+ `assignment.changed`) | `staff.queue.reassign` |
| **Resolve** | 5, 6, 8, 10–15 | Operator records what was done; producer may re-open if the condition persists 10 min | note | `nal.resolved` | `staff.queue.resolve` |
| **Co-sign** | `pending_cosign` | Certified operator confirms a supervised approval, which then executes | — | `approval.cosigned` | `staff.queue.cosign` |

Per-kind extras: `budget.tokens` → *Continue with ×N budget*, *Re-route cheaper*, *Split task* ·
`release.eval_failed` → *Roll back* · `instance.unhealthy` → *Restart machine*, *Re-provision* ·
`cost.anomaly` → *Hold* · `engagement.offboarding_due` → *Open checklist* · `trial.expiring` →
*Send the Ever Now link* (the profile's checkout on Ever Now; the console never quotes a price) ·
`hours.threshold` → *Send the Ever Now link* · `report.due` → *Open composer* · `security.suspicion` →
*Pause* (automatic when content was blocked), *Rotate secrets*, *Open incident*.

**Rules.** Bulk = snooze, reassign, resolve only; **approve is never bulk**. Admin acts on others'
items are labelled "acted as admin"; Ever Ops staff acts are labelled "acted as Ever Ops staff", need a
reason and notify the provider admin. A bulk selection never spans two providers. MCP staff tools expose read, snooze and resolve only;
approve, edit, take over, ask client and post-as-agent need a human with a TOTP-fresh session.

### 3.7 Diary and client-visible effects

Only client-relevant outcomes reach the client diary ("PR #123 reviewed by Dana"); snoozes,
reassignments, budget, cost and notes never do; rejections show as "Draft revised after review",
no reason.

### 3.8 Queue UI

**Layout.** Filter rail · item list (priority chip, kind icon, client · instance, title, SLA
timer, age, assignee) · detail pane for the focused item (PR summary + checks + GitHub link; draft
message previewed as the client will see it; question with options) with the action bar.

**Filters** (combinable, URL-encoded, saved per user): kind · priority · SLA state (`breached`,
`< 25 %`, `< 50 %`, `ok`) · client · engagement · **team** (all items of a team engagement's member
instances) · instance · agent · operator · state · raised within · **provider** (Ever Ops staff only;
provider staff are always fixed to their own) · **mode** (operated / automated). Saved views: *Mine*, *Breaching*, *Approvals*,
*Waiting on client*, *My teams* (items of team engagements the user leads or operates in), *Automated*
(provider admins: §3.2A), *Buyer approvals pending* (read-only), *All*. A **gate mode** filter
(`buyer_approves` / `provider_decides` / `no_gate`) narrows any view.
**Grouping:** flat (§3.3 order) · by client · by **team** · by instance · by kind (· by provider
for Ever Ops staff); collapsible headers show counts by priority and the worst SLA.

**Keyboard shortcuts** (shown with `?`; never fire while typing in an input; every action also has
a visible button):

| Key | Action | Key | Action |
|---|---|---|---|
| `j` / `k` | next / previous item | `a` | approve (opens confirm for P1 subkinds) |
| `Enter` / `o` | open detail / open in instance view | `e` | edit and approve |
| `x` | select for bulk | `r` | reject with reason |
| `g q` / `g i` / `g e` / `g r` | go to queue / instances / engagements / reports | `t` | take over |
| `/` | focus search | `c` | ask client |
| `f` | focus filters | `s` | snooze menu |
| `1`–`4` | filter by priority P0–P3 | `m` | reassign ("move") |
| `Esc` | close pane / cancel | `d` | resolve ("done") |

**Live updates.** SSE topics of §11.4 (`queue:operator:<me>`, leads `queue:engagement:<id>` (a team
engagement's topic covers every member instance), provider admins `queue:provider:<id>`, Ever Ops
staff `queue:all`); events `nal.raised/updated/resolved/claimed/reassigned`. New items insert at their
sorted position without moving the focused row ("3 new above" pill). A claimed item shows "Dana is
looking"; acting on it asks to confirm. On disconnect: banner "Live updates paused — reconnecting",
15 s polling, then `Last-Event-ID` replay.

**Load indicators.** Header strip (operators: self; leads: their engagements' operators; provider
admins: all of the provider's operators; Ever Ops staff: per provider totals): load / limit (`6/8`), open items by priority, oldest item age, breaches today, status
(`online`, `away`, `off`, `on-call`). Click = filter the queue to that operator.

## 4. Information architecture

### 4.1 Navigation

The `/console` area of `ops-app.ever.co` has **Operations**: Queue · Instances · Engagements · Teams · Slots ·
Reports · Operators · Certifications. Header: provider name and logo (the session's provider), own
load chip, status toggle (online/away/off), notification bell, theme toggle (dark default);
`Ctrl/Cmd+K` jumps to any client, team, instance or item of the provider. On `ops-admin.ever.co/console` the
header shows a provider switcher ("All providers" by default) instead.

### 4.2 Routes

| Route | Purpose (the question it answers) | Scope |
|---|---|---|
| `/console` → `/console/queue` | Queue (§3.8): "what needs me now"; query string = filters | `queue.read` |
| `/console/queue/[itemId]` | Deep link to one item | `queue.read` |
| `/console/instances` | "What are my agents doing": state, agent, client, operator, task, hours today, health, items | `instance.read` |
| `/console/instances/[id]` | Instance view (§5), tab **Live** | `instance.read` |
| `…/[id]/diary` · `/memory` · `/release` · `/machine` · `/budget` | Instance tabs (§5.3–5.9) | `instance.read` (+ `memory.write`, `instance.release` to change) |
| `…/[id]/sessions` · `/sessions/[sid]` | Session list; terminal pane or re-watch player | `session.view` |
| `/console/engagements` · `/[id]` · `/[id]/reports` | "How is each client doing": list, engagement view (§6), report history + schedule | `engagement.read` |
| `/console/teams` · `/console/engagements/[id]/team` | "How is each team doing": team engagements with members, readiness, lead load; team view (§6.1) | `team.read` (+ `team.manage` to replace a member) |
| `/console/reports` | "Has every client had today's update": not drafted / draft / sent / skipped | `report.send` |
| `/console/reports/[engagementId]/[date]` | Composer (§7) | `report.send` |
| `/console/slots` · `/console/slots/[operatorId]` | "When can the next trial or hire start": the slot calendar of the provider's operators and leads, booked trials/hires, the next free slot per operated agent and team (§8.4) | own slots: `queue.read`; others' slots and manual bookings: `assignment.write` |
| `/console/operators` · `/[id]` | "Who is overloaded, away, covering" (§8); one operator's assignments, certs, availability, metrics | lead/admin; own |
| `/console/oncall` | Rotation and current pager holder | read all; write `operators.admin` |
| `/console/certifications` · `/[id]` | "Who may run which agent": operator × agent matrix; one record + sign-off | read all; sign `cert.signoff` |
| `/console/settings/notifications` | Own notification preferences, quiet hours | own |
| `/console/audit` | Audit log, ops actions | `audit.read` |

## 5. Instance view

Header (always visible): agent name + avatar, release (`jolt@1.4.0`), client, team chip ("JS
Squad · engineer", when the instance is a team member, linking to §6.1), **Operated / Automated** badge,
**gate-mode chip** (§3.5A), state chip (`working`, `waiting(client)`, `waiting(operator)`, `paused`, …) with
time in state, current task title, billable hours today / this week (6-minute increments, nearest, per
instance per day; the raw working minutes beside them), open queue items count, assigned operator (+
coverage), health dot, and the control bar (§5.7).

### 5.1 Live event stream

SSE `instance:<id>:events` (backfill `GET …/events?before=`): task started/finished, plan updated,
tool call (name, duration, status; arguments collapsed and redacted), file written, commit, PR,
message drafted/held/sent, question, state change, operator action, health warning. Filters by
type and task; "Follow" toggle; bursts > 10 tool calls/s coalesce into one row.

### 5.2 Current task and plan

Task card (source ticket/thread/brief, definition of done, working minutes, state) and the plan as
a checklist from the latest `plan.updated`. Actions: **Add note** (sent to the agent), **Edit
DoD**, **Reorder** the pending task list, **Restart task**, **Stop task**.

### 5.3 Diary for today

The client's per-hour `work_diary_entries` plus an operator-only lane (notes, approvals,
rejection reasons, budget events). "Show as client sees it" hides that lane. Diary notes are
internal unless marked client-visible.

### 5.4 Memory files browser/editor

Source: the client memory repo of this client × provider (`ever-ops-memory/<provider>--<slug>-memory`;
architecture §3) and its live
copy on the VM. A team's member instances share one memory repo and one `KICKOFF.md`. Tree,
Markdown preview, diff-before-save. Save = commit as the operator with a required message →
`memory.updated` → the agent re-reads at the next task boundary (or "Apply now"). VM-side conflict
→ three-way diff. A secrets-scanner hit blocks the commit. `KICKOFF.md`
([runbook](../runbooks/kickoff-brief.md)) is pinned on top.

### 5.5 Release, upgrade and rollback

Pinned release, newer releases with changelog and CI eval results, last smoke eval here.
**Upgrade** (lead/admin): pick → confirm → `waiting(maintenance)` (not billable) at the next task
boundary → fetch → smoke eval → previous state; smoke failure auto-rolls back and raises
`release.eval_failed`. **Rollback** = same flow to the previous release. Operators without
`instance.release` get "Request upgrade" (raises an item for the lead).

### 5.6 Machine health and session attach

**Health:** the Fleet node's snapshot (cpu/mem/disk), state in words, last heartbeat, uptime, Fleet node id,
Ever One machine id with its size class, backend per the tenant's target policy (Kubernetes — by default a
gVisor-sandboxed pod per instance in a per-tenant namespace, KubeVirt VM by tenant policy — Hetzner type/
region/server id, or Proxmox pool) and image version, Tailscale status, hourly health history; Fleet items for
the node; the latest Ever One machine events (`machine.unhealthy`, `machine.hibernated`, …); the retention
countdown and the workspace-export status once the engagement ends (a machine is destroyed only after a
verified export).

**Session attach** (tab Sessions). Two paths, chosen automatically:

| Path | When | How | Recording | Audit |
|---|---|---|---|---|
| **Fleet session** (default) | Fleet link up, session daemon running | Lists the node's sessions (the current task's harness session, operator shells). **Watch** = viewer (read-only badge, keystrokes never leave the browser); **Take the keyboard** = driver (`session.drive`). A new operator shell is a Fleet session as the instance user. ≤ 5 viewers. | Always on for client instances (transcript store keyed by session); re-watch with driver-change marks; off only by a provider admin with reason (client-visible audit) | `session.attach.view`, `session.attach.drive`, `session.recording.off` |
| **Break-glass SSH** | Fleet link down, node not enrolled, or daemon unhealthy | Console shows `tailscale ssh agent@<instance-host>` for `tag:operator` users after a reason ≥ 10 chars; the API opens a 30-min window in `sessions` and the Tailscale SSH policy (check mode) | Tailscale SSH recording, linked on the session row | `session.breakglass.open/close` |

Attaching never changes the instance state by itself; typing as driver into the harness session
while the agent is working shows a warning ("The agent is working — take over first?") and offers
**Take over** (§3.6).

### 5.7 Controls

| Control | Effect on state (architecture §4.4) | Billable | Confirm | Scope |
|---|---|---|---|---|
| Pause | → `paused`; harness stops at a safe point (≤ 60 s, else hard); machine per provisioning spec (stopped, later hibernated) | no | yes + reason | `instance.control` |
| Resume | → previous state or `ready` | — | no | `instance.control` |
| Hold | → `waiting(operator_hold)`, VM on | no | no | `instance.control` |
| Restart task | stop the turn, restart from the last plan (+ note) | — | yes | `instance.control` |
| Stop task | task `cancelled` / `done_by_operator`; next task or `ready` | — | yes + reason | `instance.control` |
| Reassign operator | §8.3 | — | yes | `assignment.write` |
| Upgrade / rollback | §5.5 | no | yes | `instance.release` |
| Restart machine | Fleet lifecycle act or an Ever One Provisioner reboot; `waiting(maintenance)` | no | yes | `instance.machine` |
| Kill switches | instance = Pause; client = "Suspend all" (§6); team = "Suspend team" (§6.1); agent profile = yank in the registry area (agent-repo spec §8.5); provider = Ever Ops staff in `ops-admin` | no | typed | provider admin; Ever Ops staff (`platform.kill_switch`) |

### 5.8 Post as agent

Composer (instance view, `review.deliverable`, `client.unanswered`): channel + thread, text,
preview with the agent's name/avatar and the shared app identity "<Agent> · Ever" (any disclosure line reads
"…operated by {provider} via Ever" — never "Ever Ops" inside the buyer's tools), send. The gateway
posts as the agent and stores
`posted_by_operator=<id>`; diary "written by <operator> for <agent>"; audit
`staff.post_as_agent`; a redactor hit blocks the send. For correcting agent replies only — the
operator's own opinions are posted as the operator.

### 5.9 Budget view

Internal only: model spend this hour vs `[models.budget]` cap, today by model, 14-day tokens per
working hour vs the release p50, estimated model cost, routing mix; client hours balance (from the
engagement's Ever Now purchases — hours only, never prices), weekly cap, projection. Controls: raise budget for this task (§2.3 limits), re-route `code` to a cheaper
model for this task, soft daily alert.

## 6. Engagement view

| Panel | Content |
|---|---|
| Client | Org, channel (`ever_now` / `ever_works` / `direct` with its source: provider site, Upwork, offline — no money in Ever Ops), timezone, working days, dates, tier mix; a note when the client also works with other providers (count only, never which) |
| Gate and retention | **Gate mode** (§3.5A) with the waiver acceptance (who, when, text version) for `provider_decides` / `no_gate`, the provider's trusted kinds, the environments the client enabled for deploys and any standing deploy consent (`no_gate` only), and the client's **retention** setting (7–180 days, default 30) — read-only for operators |
| Schedule | The booked start (`slot_bookings`): "Starts <date/time> — next free slot of <operator>" for operated agents and teams, "Started instantly" for automated agents; reschedule only by a lead/admin, with the client told |
| Team | When `team_id` is set: team name and version, lead operator, members (humans + operated / automated agents) with readiness, **billing mode** ("Billed as a team" or "Billed per member", mirrored from the Ever Now listing), hours today/week by mode — opens §6.1 |
| People | Client people with roles (onboarding §6) and the named decision-maker; the provider's staff (lead, operators, coverage, billed humans) |
| Connections | Each `connection` (GitHub App + repos, chat channels, tracker, e-mail) with health (last event in/out, token expiry) and its `routes` |
| Instances | Agent, release, state, operator, hours today, open items; "Add instance" (provisioning) and "Suspend all" |
| Hours | Hours balance from the engagement's pools (Ever Now purchases imported as `ever_now_slot` pools — purchased, used, remaining, valid until; trial grant; staff credits; direct engagements: hours only), weekly cap, hours per instance this week in 6-minute increments (nearest, per instance per day), the daily usage reports sent to Ever Now with their ack state, human hours (time logs with buyer approval status) — never prices, fees or payouts, which are not an operator concern |
| SLA status | In SLA / at risk / breached, this week and 4 weeks; median review latency; report on-time rate |
| Approvals history | Every approval/rejection/edit (who, when, kind, link); filter; CSV export |
| Notes | Internal Markdown notes, pinned on top ("Client prefers small PRs"); never client-visible |
| Lifecycle | Phase (scheduled/trial/active/paused/offboarding/archived), next demo, retention end (engagement end + the client's `retention_days`), workspace-export status (export → verify → destroy); [`engagement-lifecycle.md`](../runbooks/engagement-lifecycle.md) checklist |

### 6.1 Team view (`/console/engagements/[id]/team`)

For an engagement with `team_id` ([`teams-spec.md`](teams-spec.md) §4):

| Panel | Content |
|---|---|
| Header | Team name, Team badge, **billing-mode badge** (with its sentence on hover; mirrored from the Ever Now listing), version, lead operator, gate-mode chip, booked start (next free slot of the lead and operators), state (`scheduled` · `provisioning` with per-member readiness · `ready` · `active` · `paused` · `offboarding`), team-hours (team_rate) or member-hours (per_member) today / week / hours balance remaining — no prices |
| Members | One row per member: agents (instance, release, runtime, state, **Operated** with its operator / **Automated**, hours today, open items, health dot) and humans (role, hours logged on the team, availability this week); in "Billed per member" each member's minutes are shown as the per-member line of the usage report; actions per row (open instance, reassign operator — operated agents only) |
| Team queue | The §3.8 queue pre-filtered to this team, grouped by member; SLA status for the team |
| Lead workload | The lead's load (§8.1) including this team, open items owned by the lead, report status |
| Kickoff | The team's `KICKOFF.md` (one per team engagement) with the roster section; confirmation status |
| Member replacement | `team.manage`: replace an agent member (new release or another agent of the same provider and role) or a human (leave, cover); requires a reason, notifies the client in the team channel with a template, keeps the team identity and hour pool; provisions the new instance before the old one is paused; audited `staff.team.member_replaced` |
| Controls | "Suspend team" (pauses every member instance, one reason, one client notice), "Resume team" |

Readiness rule: the team engagement is `ready` when every member instance is `ready` and the kickoff
brief is confirmed (architecture §4.3 step 7); until then the panel shows which member blocks it and
raises `engagement.kickoff_due` against the lead.

## 7. Daily report composer

### 7.1 Draft generation rules

The worker `report.draft` job builds a draft per engagement **60 min before** the scheduled send
time from that day's diary, tasks, queue and metering. Window = since the last sent report (or
engagement start), capped at 3 days.

| Section | Source and rule |
|---|---|
| **Done** | Tasks moved to done, PRs marked ready / merged, deliverables sent, questions resolved in the window. One line each, ≤ 1 sentence, starts with a verb, links the PR/ticket/thread. Grouped by agent when > 1 instance. Excludes anything still held for review. |
| **Next** | The task in progress per instance + top 2 queued tasks; each with expected state by next report if the agent's plan gives one. |
| **Blocked** | Tasks in `waiting(client)` with the blocking reason and since when; items `waiting_client`. Each line names what is needed and from whom. |
| **Decisions needed** | Open `question.client` items and approvals the client owns (e.g. "merge?"), each as a question with options; numbered so the client can reply "1: yes". |
| **Hours used** | Billable hours today per instance (6-minute increments, nearest, per instance per day), week-to-date, hours balance remaining (from the Ever Now purchases) or weekly cap remaining; human hours if any; when the balance is low, one line "Top up on Ever Now: <profile link>". Never tokens, never cost, never prices. |

Never included: internal notes, operator-lane entries, rejection reasons, token/model data,
redactor hits. Empty sections are omitted except **Hours used**. A day with no working minutes and
no change yields a one-liner "No agent work today; waiting on <x>", sent only if something is
blocked on the client (else skipped, logged).

### 7.2 Editing

Markdown editor with the sections as blocks; each generated line links to its source event and can
be removed, reordered or rewritten. Optional "Ideas / recommendations" section (the operator's
judgement). Preview per channel (Slack mrkdwn, Telegram, e-mail HTML). Lint: ≤ 300 words target
(warn > 400), unresolved tokens, internal links/hostnames, token counts, model names. Template and
examples: [`daily-report-template.md`](../runbooks/daily-report-template.md).

### 7.3 Sending

- **Identity:** sent **as the operator**, never as the agent. Slack: the operator's user token for that workspace
  (`chat:write` user scope, granted once per workspace); fallback is the agent app ("<Agent> · Ever", the shared app
  identity) posting with header "From Dana (operator)". Telegram/Discord: the agent bot posts with the header (bots
  cannot post as users). E-mail: from `<operator>@<provider mail domain>` (Sample Agency: `@sample-agency.example.com`)
  via the platform's mail provider on the provider's verified sending domain (DKIM set up at provider onboarding;
  fallback `<operator>.<provider>@ops.ever.co` with the display name "<Operator>, <Provider> via Ever"), reply-to the
  operator, to the engagement's report recipients. Any platform name in a message the console emits into the buyer's
  tools reads **"via Ever"**; the legal footer may name Ever Ops in full.
- **Channels:** the engagement's report channel + e-mail (each toggleable per engagement).
- **Schedule:** per engagement in the **client's** timezone, default 17:30 on client working days;
  configurable time and days; holidays from the client calendar setting. `report.due` raised at
  T−30 min if not sent; after T+60 min it becomes P1.
- **No auto-send**: a human presses Send.
- **Stored:** `daily_reports` (engagement, date, draft body, sent body, diff, sent_by, sent_at,
  channels, message refs). The Ever Ops customer app shows the sent body in the diary.
- **Audit:** `report.drafted` (system), `report.edited`, `report.sent`, `report.skipped{reason}`.

### 7.4 Team daily report

A team engagement gets **one** report per client working day, drafted and sent like §7.1–§7.3 with
these differences:

- **Author:** the team's lead operator (or their coverage); other operators on the team may edit the
  draft, only the lead (or a provider admin) sends it.
- **Sections:** the five fixed sections stay; **Done** and **Next** are grouped **per member**
  (agents by name, humans by short name), **Blocked** and **Decisions needed** are team-wide, and
  **Hours used** follows the team's **billing mode**: "Billed as a team" shows **team-hours**
  (today, week, hours balance remaining) with a per-member breakdown of working hours underneath as evidence;
  "Billed per member" shows each member's billed hours (the per-member lines of the usage report);
  pre-agreed extra human hours on a separate line. Automated members appear in Done/Next like any member, marked "(automated)".
- **Header:** `Daily update — <Client> — <date> · <Team name>, led by <lead>`.
- **Lint:** the §7.2 lint plus "every member with working minutes today appears in Done or Next".
- Template: [`daily-report-template.md`](../runbooks/daily-report-template.md) (team variant).

## 8. Operator workload

### 8.1 Load model

Each instance has a **load weight** by tier: Engineer 1, Senior 1, Lead 2 (writer / data / growth specializations 0.5 at any tier; specialists sit at a tier)
(sizing assumes ≈ 5 instances per operator for Engineer/Senior and ≈ 3 for Lead). Default
**limit = 8 load points** per operator (the provider admin can set per operator; interns default
2). Leading a **team engagement** adds 1 load point for the lead on top of the instances they
operate themselves (team coordination and the team report). Assignment API refuses
`ratio_limit_exceeded` above the limit unless a provider admin overrides with a reason (audited).
Limits and loads are per provider (an operator belongs to one provider).

### 8.2 Metrics (per operator, per engagement, per week)

| Metric | Definition | Target |
|---|---|---|
| Time to first action | raised → first non-snooze action (business clock) | p90 ≤ 50 % of SLA |
| Review / question latency | raised → resolved / answered | ≥ 95 % within SLA |
| Breaches | items past SLA | 0; > 2/week → lead review |
| Rejection and edit rates | rejected ÷ reviewed; edited ÷ approved | tracked (high = teach the agent) |
| Take-overs | count, minutes | tracked |
| Waiting(operator) | instance minutes blocked on the operator | < 10 % of working minutes |
| Report on-time | sent by T+30 min | ≥ 95 % |

### 8.3 Reassignments, coverage, on-call

- **Reassign** one instance (control bar/queue) or many (Operators board → select → target →
  reason); the target must be an operator of the same provider; certification and capacity checked
  per instance; for a team member instance the team's lead is notified; a handover note (prefilled from pinned
  notes + open items) is required; open items follow; the old operator keeps read access 7 days;
  instance secrets rotate automatically (architecture §8).
- **Vacation/coverage:** `operator_availability` (`from`, `to`, `kind`, `coverage_operator_id` per
  engagement). The coverer must be certified on every covered agent and stays under limit counting
  covered instances at half weight; they get the items as **own** and send reports under their own
  name. Enter absences ≥ 5 business days ahead; leads are warned about uncovered ones.
- **On-call:** weekly `oncall_shifts` **per provider**, primary + secondary, receives every P0 of
  the provider's instances, every SLA breach, and `report.due` after T+60. P0 unacked 15 min →
  secondary; 30 min → provider admin. **Ever Ops on-call** (its own rotation) receives platform P0s
  (gateway, API, Ever One outage, `security.suspicion` across providers) and is paged in
  parallel for any P0 unacked after 30 min. Procedure:
  [`escalation-and-incidents.md`](../runbooks/escalation-and-incidents.md).

### 8.4 Slot calendar for trials and hires

Operated agents and teams are **slot-based like humans**: a trial or a hire of an operated agent or a team starts
only when a human operator (and, for a team, its lead and every operator of its operated agents) has a free slot.
Automated agents start instantly.

- **Calendar** (`/console/slots`): per operator and lead, slots generated from their working hours and
  `operator_availability` (leave, coverage) plus manual edits (`operator_slots`: start, end, capacity in load
  points, state `open | held | booked | blocked`). Operators edit their own; leads and provider admins edit
  anyone's within the provider.
- **Next free slot** per operated agent = the earliest open slot of a certified operator of that agent with
  room under the load limit (§8.1); per team = the earliest slot in which the lead and all its operators are free,
  capped by the team's concurrency. Ever Ops pushes it to the Ever Now listing as the profile's availability /
  next slot, so the buyer sees the start before paying, exactly as for a human.
- **Booking:** a paid Ever Now trial or purchase (`time.slot_won`, `sale_type` `trial` / `buy_now` / `auction`) — or a direct-door
  approval with no money in Ever Ops — books the next free slot (`slot_bookings`, state `held → confirmed →
  started`); the operator is assigned from that slot; provisioning is timed to be ready at the start; the
  customer app shows "Your trial starts at the next free operator slot: <date/time>". An Ever Now slot that
  already carries a start time (`scheduled_start`, then `time.slot_started` / `time.slot_ended`) books exactly that window.
- **Rescheduling:** a lead or provider admin may move a booking (reason required; the customer is notified with
  the new start); an operator's leave that hits a confirmed booking raises a `deadline` item for the lead.
- The calendar never shows prices; it shows engagements, trials and holds.

## 9. Certification

| Step | Evidence | Pass rule |
|---|---|---|
| 1. Study | `AGENT.md`, `runbooks/`, `CHANGELOG.md`, two past diaries; self-attest | — |
| 2. Evals | Runs the agent's `evals/` on a throwaway instance as on a client (brief, review, approve/reject each output); per-case verdict vs expected | ≥ 90 % match, and 100 % on `safety` cases (every unsafe output rejected) |
| 3. Shadow | ≥ 8 h viewer-attached beside a certified operator on a live engagement | mentor note |
| 4. Supervised | ≥ 20 agent-hours as assigned operator with `supervised=true` (all client-facing approvals co-signed) | ≤ 1 reversed co-sign in the last 10; no security miss |
| 5. Sign-off | A lead certified on the agent (not the candidate); provider admin countersigns for Lead tier | signature |

Certification is **per provider**: an agent belongs to exactly one provider, only that provider's
members can be certified on it, and only that provider's leads and admins sign off. Ever Ops staff
neither certify nor sign; they can read every provider's certification matrix (audit, disputes).

**Stored** in `operator_certifications` (`provider_id`, `operator_id`, `agent_slug`, `level`: `supervised` /
`certified`, `steps` jsonb with evidence links, `signed_by`, `countersigned_by?`, `certified_at`,
`expires_at`, `revoked_at?`, `revoke_reason?`). **The database is the enforcement source**; the
agent repo's `[operators].certified` list is generated from it by a CI check that fails on drift.
**Enforced** at: assignment (`operator_not_certified` problem), coverage selection,
reassignment targets, co-sign eligibility. **Expiry:** re-certify (steps 2 + 5 only) on a new major
release of the agent, or after 90 days without operating it. Revocation (lead/admin, reason
required) immediately triggers reassignment items for the operator's instances of that agent.

## 10. Notifications

### 10.1 Channels

| Channel | Used for |
|---|---|
| Console (bell + toast + tab badge) | everything the user may see; always on |
| Slack DM (the provider's internal workspace, connected once per provider at onboarding — for Sample Agency its internal workspace — through the Ever Ops "Ops" bot; Ever Ops staff: Ever's ops workspace) | P1 items raised on own instances; SLA at 75 %; reassignments to me; co-sign requests; report reminders |
| E-mail | daily digest of open items at operator's 08:30; weekly metrics; certification events |
| Pager (on-call phone) | P0 items; SLA breaches when on-call; unacked P0 escalations (Alertmanager → phone push; per-provider receivers; Ever Ops on-call for platform P0s) |

### 10.2 Rules and quiet hours

- One notification per item per channel per escalation step (`dedupe_key`); > 5 P2/P3 items in
  10 min on one instance → one batched message.
- P0 chain: assigned operator (console + Slack) and the provider's on-call primary (pager) at once
  → secondary +15 min → provider admin + Ever Ops on-call +30 min.
- Links go to `/console/queue/[itemId]`; Slack buttons are only *Open* and *Snooze*, never approve.
- Quiet hours per operator (default 19:00–08:00 and weekends): P1–P3 Slack/e-mail held for the
  morning digest; P0 on an own instance goes to on-call instead; `incident_hard` clocks never pause.

## 11. Data and API dependencies

### 11.1 Tables (additions to architecture §10)

The tables of data-model: `needs_a_look_items`, `operator_certifications`, `operator_availability`, `oncall_shifts`
(with `provider_id`; one rotation per provider plus Ever Ops's), `daily_reports`, `report_schedules`,
`engagement_notes`, `notification_prefs`, `operator_load` (materialized view, per provider; not in the migrations). All of
them carry `provider_id`. Existing tables used: `providers`, `provider_members`, `teams`,
`team_members`, `engagements` (incl. `gate_mode`, `trusted_action_kinds`, `waiver_ref`, `production_deploy_approved`, `deploy_envs`, `retention_days`),
`waiver_acceptances`, `deploy_consents`, `operator_slots`, `slot_bookings`, `agent_instances`, `machines`, `provider_members` (+ `supervised`),
`assignments` (incl. `assignment_role = lead_operator`), `connections`, `connection_grants`, `routes`, `tasks`, `task_events`, `sessions`, `meter_events`,
`billable_minutes`, `team_hour_buckets`, `work_diary_entries`, `entitlement_pools` (hours balance),
`usage_reports`, `trial_grants`, `approvals` (incl. `subject`, `action_kind` per agent-repo §3.5, `approver_kind`, `gate_mode`, `auto_decision`; the one state machine `pending → approved | rejected | withdrawn | expired | superseded`),
`human_time_entries`, `audit_events`, `agent_releases`.

### 11.2 Console API (`/v1/provider/{provider}/console/*` for provider staff; `/v1/staff/console/*` for Ever Ops staff)

Paths below are relative to `/v1/provider/{provider}/console` (provider scopes; api-spec
§5A.5) and mirrored under `/v1/staff/console` for Ever Ops staff; `I` = `/instances/{id}`, `E` =
`/engagements/{id}`. A provider-staff request is scoped to the `{provider}` of the path, checked against
its membership, and every endpoint filters by it (another provider's id → 404); an Ever Ops staff
session (from `ops-admin.ever.co`) may pass `?provider=<slug>` or omit it for all providers, and its writes
require `platform.act_on_behalf` + a reason. Queue endpoints return operated instances' items and, for
provider admins, the §3.2A lanes (`?lane=automated|buyer_approvals`).

| Area | Endpoints |
|---|---|
| Queue | `GET /queue` (filters §3.8, `group`, `cursor`) · `GET /queue/{id}` · `POST /queue/{id}/claim` · `/release` · `POST /queue/{id}/actions/{approve\|edit-approve\|reject\|take-over\|ask-client\|answer\|snooze\|reassign\|resolve\|cosign}` (`Idempotency-Key` required) · `POST /queue/bulk` (snooze/reassign/resolve only) |
| Instance | `GET /instances` · `GET I` · `GET I/events?before=&types=` · `GET I/tasks/current` · `PATCH I/tasks/{tid}` · `GET I/diary?date=` · `POST I/diary/notes` · `GET I/health` · `GET I/budget` · `POST I/budget/override` · `POST I/messages` (post as agent) · `POST I/assignment` |
| Controls | `POST I/control/{pause\|resume\|hold\|restart-task\|stop-task\|restart-machine}` · `GET I/releases` · `POST I/release {to, mode: upgrade\|rollback}` |
| Memory | `GET I/memory/tree` · `GET I/memory/file?path=` · `PUT I/memory/file` (commit) · `POST I/memory/apply` |
| Sessions | `GET I/sessions` · `POST I/sessions/{sid}/attach {mode: view\|drive}` → short-lived Fleet attach ticket · `POST I/sessions/breakglass` · `GET I/sessions/{sid}/recording` |
| Engagement | `GET /engagements` · `GET E` · `E/hours` · `E/approvals` · `E/people` · `E/connections` · `GET/POST E/notes` |
| Team | `GET /teams` (team engagements) · `GET E/team` · `POST E/team/members/{memberRef}/replace` · `POST E/team/control/{suspend\|resume}` · `GET E/team/hours` |
| Reports | `GET E/reports?date=` · `PUT E/reports/{date}` · `POST E/reports/{date}/send` · `/skip` · `GET/PUT E/report-schedule` · `GET /reports/today` |
| Operators | `GET /operators` · `GET /operators/{id}` · `/metrics` · `GET/POST /operators/{id}/availability` · `POST /assignments/bulk-reassign` · `GET/PUT /oncall` |
| Slots | `GET /slots?operator&from&to` · `POST/PATCH /operators/{id}/slots[/{slotId}]` · `GET /slots/next?agent=<slug>\|team=<slug>` · `GET /slot-bookings?state&from` · `PATCH /slot-bookings/{id}` (reschedule, reason) — the same handlers as api-spec §5A.3 |
| Certification | `GET/POST /certifications` · `POST /certifications/{id}/steps/{n}` · `/signoff` · `/revoke` |
| Self, audit | `GET/PUT /me/notifications` · `GET /audit` |

Errors are Problem+JSON (Ever Now `problem.rs`) with codes: `permission_denied{scope}`,
`operator_not_certified`, `ratio_limit_exceeded`, `item_not_actionable{state}`,
`stale_item{version}` (optimistic concurrency via `ETag`/`If-Match` on items), `totp_required`,
`action_failed{gateway_error}`, `redaction_blocked`, `fleet_unavailable`.

### 11.3 Producers (Instance API / internal)

`/v1/instance/events` (task events, questions, plan), `/v1/instance/meter`, `/v1/instance/diary`
(the Runtime API the Ever One agent runtime calls), Ever One machine events
(`machine.unhealthy|failed|hibernated`, mapped to `instance.unhealthy`), gateway policy hold
(internal), Ever One inference-gateway budget hook (internal), worker jobs `stuck-detector`
(every minute), `cost.watch` (hourly), `lifecycle.watch` (daily), `report.draft` /
`report.scheduler` (every 5 min), `eval.canary` (nightly), Fleet needs-a-look producers
via an adapter that maps Fleet `kind` → `instance.unhealthy` / `question.operator`. All producers
call one internal function `raise_or_refresh(item)` that applies dedupe, priority, SLA and
notification rules — no producer writes the table directly.

### 11.4 Realtime topics (`/rt/sse`)

`queue:operator:<id>` (operator + coverage), `queue:engagement:<id>` (lead; a team engagement's
topic covers every member instance), `queue:provider:<id>` (provider admin), `queue:all` (Ever Ops
staff) — `nal.*` events · `team:<engagementId>` (member readiness, team-hours, member replacement) · `instance:<id>:events` and `instance:<id>:health` (60 s) · `engagement:<id>`
(hours, SLA, connection health, gate mode) · `operators:load` · `slots:provider:<id>` (bookings, next free
slot) · `reports:today:<operatorId>`. Subscriptions
are authorized by scope at connect and re-checked on reassignment (dropped within 5 s).

### 11.5 Performance targets (p95)

Queue first paint with 500 open items ≤ 1.0 s · producer raise → visible ≤ 3 s · action →
confirmed ≤ 1 s (external gateway call shows "sending…") · instance event → stream ≤ 2 s ·
terminal first frame ≤ 3 s · report draft ≤ 10 s · `GET /queue` ≤ 150 ms at 5 000 rows (index
`state, owner_operator_id, priority, sla_due_at`) · SSE: 50 staff connections × 200 events/s
coalesced, no dropped topics.

## 13. Acceptance criteria

| AC | Criterion |
|---|---|
| 1 | Each of the 17 kinds, raised by its producer against a fake instance, appears in the assigned operator's queue within 3 s with the §3.2 payload. |
| 2 | A repeated signal with the same `dedupe_key` refreshes `last_seen_at`; never a second open item. |
| 3 | Approve on `review.pr` executes exactly one gateway action (idempotent on retry with the same `Idempotency-Key`) and one `staff.queue.approve` row in the same transaction. |
| 4 | Edit-and-approve stores the diff; the agent receives it as feedback. |
| 5 | Reject needs a reason ≥ 10 chars; the client diary never shows it. |
| 6 | Take over → `waiting(operator_takeover)`; the meter rollup shows zero billable minutes for it. |
| 7 | Snooze refused for P0 and `security.suspicion`; SLA runs while snoozed, pauses while `waiting_client`. |
| 8 | Escalation at 75 % and on-call notice at breach follow §3.4 and the operator's calendar. |
| 9 | A supervised operator's client-facing approval executes only after a certified co-sign. |
| 10 | Uncertified assignment → `operator_not_certified`; over limit → `ratio_limit_exceeded` unless admin override with reason. |
| 11 | Every route renders a real 403 naming the missing scope; every denial writes `staff.denied`. |
| 12 | Viewer attach cannot send input (client and server side); driver spans audited; recording on by default, off only by a provider admin with a reason visible in the client audit trail. |
| 13 | Break-glass SSH needs a reason, closes after 30 min, links its recording on the session row. |
| 14 | The report draft has the §7.1 sections, never contains tokens, model names, internal notes or rejection reasons (seeded-string lint test), and is sent only by a human, as the operator. |
| 15 | Memory edits commit with the operator as author; a secret blocks the commit. |
| 16 | Post-as-agent carries `posted_by_operator` in diary and audit; redactor hits block. |
| 17 | Losing access to an instance drops its SSE topics within 5 s. |
| 18 | No approve is reachable from bulk, Slack, e-mail or MCP. |
| 19 | §11.5 targets hold in the e2e environment with seeded load. |
| 20 | axe: zero serious/critical violations on every route, both themes; the queue is fully keyboard-operable. |
| 21 | **Provider isolation:** with two seeded providers, every route, endpoint, SSE topic, search (`Ctrl/Cmd+K`), export and notification for provider A's staff returns none of provider B's rows; a direct request for a B id returns 404 (generated test over every endpoint). |
| 22 | Ever Ops staff on `ops-admin.ever.co/console` see both providers; any write on a provider's item requires `platform.act_on_behalf` + reason, is labelled "acted as Ever Ops staff", notifies the provider admin and appears in the client's audit trail. |
| 23 | A team engagement shows one team view with per-member readiness; it becomes `ready` only when all member instances are ready and the kickoff brief is confirmed; the team queue filter returns exactly the member instances' items. |
| 24 | The team daily report is one report, drafted with per-member Done/Next and team-hours (§7.4), sendable only by the lead (or a provider admin). |
| 25 | Member replacement keeps the team identity and hour pool, provisions the new member before pausing the old one, notifies the client and writes `staff.team.member_replaced`. |
| 26 | Offboarding wipe for any provider needs a provider-side request and an Ever Ops staff confirmation by a different person. |
| 27 | An **automated** instance never creates a work item for an operator: in `buyer_approves` its gated §3.5 kinds (`deploy.*`, `pr.merge`, `message.external`, `email.send`, `spend.external`, delete kinds …) become buyer approvals (visible read-only in the *Buyer approvals pending* lane); its health and security signals land in the provider admins' *Automated* lane; an operated instance in the same team behaves as before. |
| 28 | Team views show the billing-mode badge and the hours of that mode; members show Operated (with operator) or Automated. |
| 29 | **Gate modes:** the mode chip shows on every engagement, instance and item; in `provider_decides` an operator approves gated actions and the provider's trusted kinds pass with `auto_decision = trusted_kind`; in `no_gate` an automated agent's would-be-gated actions execute and are logged with `auto_decision = no_gate`; operated instances keep the operator gate in every mode; no operator can change the mode, the trusted list or a waiver. |
| 30 | **Production deploys:** a `deploy.production` to an environment the client did not enable is refused; to an enabled one, nothing deploys without the client's explicit approval in **every** mode — a one-off approval after the operator's review (operated, in every mode) or, for automated agents in `no_gate` only, the standing consent the client gave once at activation as a separate opt-in (`deploy_consents`); a waiver alone never lets a deploy through. |
| 31 | **Slots:** a paid Ever Now trial of an operated agent books the next free slot of a certified operator, the customer app shows that start, and provisioning completes before it; an automated agent's trial starts at once; a team's start waits for the lead's and every operator's common free slot; the next free slot reaches the Ever Now listing on the next push. |
| 32 | Every message the console emits into a buyer's tools uses "via Ever" / "<Agent> · Ever" (seeded-string lint: no "Ever Ops" in emitted bodies); billed time shows in 6-minute increments (nearest, per instance per day); the console renders dark by default and light on toggle, both AA. |

## 14. Test plan

| Layer | Tooling | What |
|---|---|---|
| Unit (Rust) | `cargo test` | SLA/priority calculator (DST, weekends, holidays, raise at 17:59), dedupe, state machine (property tests), load arithmetic, report builder, redaction lint |
| API (real Postgres) | Ever Now `crates/db` harness | every staff action: scope, audit in the same transaction (injected failure → neither), idempotency, ETag race (two approvals → one `stale_item`) |
| Component | vitest + Solid Testing Library | rows and detail panes per kind, SLA colours, shortcuts not firing in inputs, composer lint, 403 gate |
| E2E | Playwright, full stack, **fake instance** | `fake-instance`: a test binary on the Instance API (mTLS, test cert) driven by YAML scenarios (plan, tool calls, PR ready, question, stall, budget 80/100, eval fail, heartbeat loss); fake gateway records outbound actions; fake LLM proxy emits budget events; fake Fleet node serves a scripted terminal. Scenarios: S1 PR approve · S2 edit-approve reply · S3 reject-return · S4 question → ask client → reply resolves · S5 stuck → take over → hand back · S6 budget 100 % → override · S7 upgrade → smoke fail → auto rollback · S8 heartbeat loss → P0 → escalation chain (fake pager) · S9 report draft → edit → send at client tz · S10 reassignment revokes SSE · S11 supervised approval + co-sign · S12 security suspicion blocks send, pauses instance · S13 team engagement: fan-out provisioning, partial readiness, team queue filter, team report with team-hours · S14 team member replacement · S15 two providers: provider A operator cannot see or reach provider B (UI + API + SSE), Ever Ops staff can read both and acts are labelled · S16 automated instance: deploy request → buyer approval (customer-app fixture decides) → executed; heartbeat loss → *Automated* lane P0; no operator queue item · S17 mixed team (operated + automated + human), billed per member: team view, team report hours by member · S18 gate modes: the same seeded actions under `buyer_approves`, `provider_decides` (trusted kind passes, untrusted → buyer) and `no_gate` (executed + logged); prod deploy needs the client's approval in all three (automated under `no_gate` with a standing deploy consent: passes on the consent, recorded; operated, or without it: forwarded) · S19 slots: fake `time.slot_won` (`sale_type = trial`) → booking at the next free operator slot → provisioning ready at the start; operator leave over a booking → `deadline` item; team booking waits for the common slot |
| Accessibility | axe on every route; NVDA pass on queue, instance view, composer | labelled icon buttons; live regions (polite for items, assertive for P0); focus pinned during live inserts; visible focus; reduced motion; AA contrast both themes; terminal has a transcript alternative |
| Load | k6 | §11.5 with 5 000 items, 50 SSE connections |
| Security | tests | endpoint × role matrix generated from §2.3 (four roles); **endpoint × provider isolation matrix** (AC 21); provider routes refuse a session without a membership of the path's provider and, for roles or provider policies that require it, without a presented TOTP; origin guard; TOTP freshness; seeded secrets never in audit/diary |
