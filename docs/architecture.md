# Ever Ops — system architecture, end to end

Companion to the product scope in [`README.md`](README.md). Ever Ops (multi-provider, repo `ever-co/ops`,
`ops-app.ever.co`, Apache-2.0 and self-hostable) is the operations layer; machines, images, the agent runtime and the
inference gateway are **Ever One** (`ever-co/one`; plugins `provisioner-*` with per-tenant target policy,
`agent-runtime`, `inference-gateway`; identifiers `ever-one-*`), whose design docs hold the contract.
**Ever Now is the commerce master and Ever Ops the operations master: Ever Ops has no built-in commerce** — no price
lists, no checkout, no hour-block sales, no fee engine.

§0–§11 describe the system as it is designed; the specs linked from each section hold the detail. §12 lists the
engineering principles the code follows, §13 the repository tree and its tiers (and which crates have no code yet), §14
what the worker runs.

## 0. Design principles

1. **The customer gets results, never the setup.** No access to the machine, the agent repository, prompts, keys or
   runtime. Everything the customer needs is in their own tools (chat, tracker, GitHub) and in the Ever Ops customer app
   at `ops-app.ever.co` (hours balance, work diary, approvals, usage statements); purchases happen on Ever Now.
2. **A human decision on every irreversible action, or a recorded waiver.** For an **operated** agent one operator is
   in every loop: nothing with a side effect outside the agent's sandbox reaches the customer without a human decision
   or a human-approved policy; the operator belongs to the **provider** that sells the agent, never to Ever Ops. For an
   **automated** agent there is no operator; the engagement's **gate mode** decides: `buyer_approves`
   (default — irreversible actions such as deploy, delete, spend and external messages wait for the customer owner),
   `provider_decides` (the provider's trusted action kinds pass; the customer has accepted the waiver of claims against
   the provider and Ever for actions in that mode) or `no_gate` (fully autonomous; the customer accepts a **separate,
   broader waiver** of all responsibility of the agent, the provider **and** Ever for every ungated action —
   `gate_waiver_no_gate`). Production deploys and merges are never ungated: the client approves each one (an
   automated agent under `no_gate` may use a standing deploy consent per environment given at activation).
   Operated agents keep the operator gate in every mode ([`specs/security-spec.md`](specs/security-spec.md)).
3. **One sandbox per agent instance.** Isolation, metering and blast radius all line up with the unit we meter: an
   operated agent-hour. Ever Ops asks Ever One for the sandbox; it never runs one itself. On Kubernetes the default is a
   gVisor pod per instance in a per-tenant namespace; a tenant that requires VM isolation gets KubeVirt or a VM target.
   Human engagements have no machine.
4. **Runtime- and model-agnostic.** The agent repo is the product; the harness (Claude Code, Codex, OpenClaw,
   OpenHands, later Ever Zero agents) and the models are implementation details Ever One may change at any
   time.
5. **Reuse our own platforms before building.** Ever Now (backend: Rust/axum, auth crate, ledger, Stripe Connect for
   payouts, jobs; the agent-with-operator model; the Ever Now design system; shared crates), Ever One (machines, agent runtime,
   inference gateway), Ever Works Fleet (sessions, health, "needs a look" shapes), Rauthy with Ever ID federated
   (identity), Ever's own chat connector code (Rust), the infrastructure stack (OpenBao, k8s, ArgoCD, Prometheus, Loki,
   GlitchTip).
6. **Everything is metered and auditable** — hours, tokens, actions, approvals, waivers — because the business is
   "trust us with an agent".
7. **Additive, reversible, documented** — every change to the platform is additive, can be reversed and is
   documented.
7a. **Open and self-hostable**. Ever Ops is Apache-2.0 (`ever-co/ops`) and ships as a single binary + Postgres
   (compose / k8s); any agency can run its own instance against a self-hosted or the hosted Ever One. A self-hosted
   instance is **operations + statements only**: it can list on the hosted Ever Now through the seller-workspace API
   with its own credentials (its workspace owner is the seller of record and is paid by Ever Now directly), or
   pair with a self-hosted Ever Now for selling and payments. Nothing in the design may assume the
   hosted `ops-app.ever.co` is the only deployment: hosts, the payout account, the Ever Now credentials and the money mode
   are configuration.
8. **Multi-provider by construction.** Nothing agency-specific lives in Ever Ops. Every catalogue row, engagement,
   instance, queue item, ledger entry and audit row carries `provider_id` and/or `customer_id`; a provider's staff can
   only ever see their provider's rows. No agency has a code path of its own.
   The examples use Sample Agency, a made-up one.
9. **Teams are first-class.** A team (humans + agents of one provider, sold as one unit on Ever Now) is an operational
   definition, an engagement shape, a console view, a report and a ledger subject — not a bundle of separate
   purchases ([`specs/teams-spec.md`](specs/teams-spec.md)).
10. **No commerce in Ever Ops.** Prices, discounts, availability display, checkout, payments, the trial fee, refunds and
   reviews are Ever Now's. Ever Ops keeps a read-only mirror of the listing attributes it needs for metering and display,
   and sends buyers to Ever Now's checkout for more hours.

## 1. Glossary

| Term | Meaning |
|---|---|
| **Provider** (agency) | A supply-side tenant of Ever Ops: owns agent definitions, agent repos (in its own GitHub org), humans, teams, operators and the links to its Ever Now profiles; sees only its own customers. |
| **Provider member** | A person with a role in a provider — the data-model enum `provider_owner`, `provider_admin`, `operator`, `provider_billing`, plus a `supervised` flag; "lead operator" is an assignment role on an engagement, not a member role. |
| **Ever Ops staff** | The hosted service's platform operations people: provider onboarding, catalogue moderation, ledger and payout runs, provisioning health, platform incidents, security. Not operators. |
| **Customer** (client) | A company that rents humans, agents and/or teams. Has an organization in Ever Ops (signed in with Rauthy, Ever ID as a federated login) and one or more engagements, possibly with several providers. |
| **Engagement** | An operational relationship between **one customer and one provider**: scope, gate mode, retention, assigned humans/agents/operators, optionally one **team**, and an hour pool. `channel ∈ {ever_now, direct, ever_works}`; `kind ∈ {agent, team, human}` — a **human engagement** operates a provider's human alone: time logs, portal, diary, no machines. |
| **Linked profile** | The Ever Now profile an agent, team or human is listed under (`ever_now_profile_link`: handle, account in the provider's seller workspace, URL). Ever Ops mirrors its listing attributes read-only. |
| **Operated / automated agent** | `agent.managed` is a **per-agent** property. Operated: human-driven by a certified operator of the provider (one human may drive many agents); its badge mark is the small label **"Ops"** with the tooltip "Operated — a human operator runs this agent through Ever Ops" on Ever Now (sample-agency.example.com: "Operated — a human engineer operates this agent"), and "Operated" is the word in prose and filters. Automated ("Automated" badge): no operator, the provider is responsible; its gated actions follow the engagement's gate mode. |
| **Gate mode** (`engagements.gate_mode`) | Chosen by the customer at activation: `buyer_approves` (default), `provider_decides`, `no_gate`; each of the latter two requires its own versioned waiver (`waiver_acceptances`, kinds `gate_waiver_provider_decides` / `gate_waiver_no_gate`, `waiver_ref`); trusted kinds are `trusted_action_kinds`. "Automation mode" is prose only. |
| **Agent profile** ("agent") | A named, pre-built agent persona of one provider: e.g. *Jolt Crane — Virtual Full Stack Engineer* (Sample Agency). Has a repo, a tier, a history and a linked Ever Now profile (where its price lives). |
| **Team** | A provider-defined, named, **mixed** unit of humans, operated agents and automated agents with one accountable lead — a human member when the team has one, otherwise the provider's responsible admin; listed on Ever Now with a billing mode and rate; provisioned, operated and metered as **one** engagement ([`specs/teams-spec.md`](specs/teams-spec.md)). |
| **Billing mode** (team) | An Ever Now listing attribute mirrored into Ever Ops: **"Billed per member"** — "You pay each member's own hourly rate, only for the minutes that member actually works. Idle members cost nothing." — or **"Billed as a team"** — "One team rate per hour. An hour counts whenever at least one team member is working." No price floor. |
| **Team-hour** | The metered unit of a team **billed as a team**: per day, the **union** of the members' activity (agent working time and the lead's logged team time) — overlapping work counts once — **rounded to the nearest 6 minutes**; no "touched slot counts 6 minutes". |
| **Agent release** | A tagged version of the agent repo (`jolt-crane@1.4.0`), registered in Ever Ops's per-provider Agent Registry. Instances run a release. |
| **Agent instance** | One running copy of an agent for one customer engagement: one sandbox, one workspace, one meter. A customer may rent several instances of the same agent; a team engagement owns one instance per agent member (× its `instances`). |
| **Machine** | The sandbox an instance runs on — a gVisor pod (Kubernetes default) or a VM — owned and operated by **Ever One** through a provisioner target plugin chosen by the tenant's policy (Kubernetes, Hetzner Cloud, Proxmox, other clouds, later Ever Nodes). Ever Ops knows it by `instance_id` and machine events only. Agent machines are product cattle: destroyed at engagement end only after a verified workspace export. |
| **Runtime** (harness) | The software that executes the agent on the machine: Claude Code / Agent SDK, Codex CLI, OpenClaw, OpenHands. Shipped and run by Ever One's **agent runtime**. |
| **Operator** | A provider member certified for an agent, assigned to instances, accountable for their output; publishes availability (the slots operated agents start in). |
| **Operator slot** | A free window in an operator's availability calendar. Operated-agent and team trials **and** hires start at the next free one; automated agents start at once. |
| **Connector** | Ever Ops's integration with a customer tool (Slack, Telegram, Discord, Linear, Plane, GitHub, …). Lives in the Ever Ops connector gateway, not on the machine. |
| **Task** | A unit of work for an instance: a ticket, a chat request, an operator brief. |
| **Working hour** | Wall-clock time during which an instance is in the `working` state. The metered unit. |
| **Work diary** | The per-hour record of what an instance did (tasks, commits, PRs, messages, operator notes, optional screenshots). |
| **Needs a look** | An item in the operator queue: review request, stuck agent, question for the customer, budget threshold, risky action. |
| **Usage report** | What Ever Ops sends Ever Now's usage-report API after each billing day: used minutes per engagement per day (per instance rounded per day, or team-minutes), with the Ever Now orders drawn from; versioned for late corrections. |
| **Platform take** | **Ever Now's 5 % buyer + 10 % seller fee, charged once** — by Ever Now, or by Ever Works' billing on Ever Works sales. Ever Ops charges no fee; direct engagements carry no money; Ever One usage is passed to the provider at cost. Same for every provider, Sample Agency included. Qualified: Ever Now also offers **rank claims** (5 %, pending) and **Instant Payout** (1.5 %) as optional seller services — they are not a fee on the sale. |
| **Seller of record** | For Ever Ops profiles of the hosted Ever Ops, **Ever Ops**: Ever Now charges the buyer and pays Ever Ops; Ever Ops pays the provider. For a self-hosted instance, its seller-workspace owner. |
| **Payout statement** | What Ever Ops pays a provider per period: Ever Now's remittance for the provider's consumed minutes (list − Ever Now's 10 %) + trial verification fees in full − Ever One usage **at cost** ([`specs/metering-billing-spec.md`](specs/metering-billing-spec.md) §11A). |

## 2. Component map

```
      CHANNELS / CUSTOMER SIDE                       EVER OPS  (ever-co/ops)                            EVER ONE  (ever-co/one)
 ┌──────────────────────────────┐ purchases ┌────────────────────────────────────────────┐ Provisioner ┌─────────────────────────────────────┐
 │ Ever Now (now.ever.co) —    │── in ────►│  Core API (Rust, axum) + Postgres (CNPG)   │ API (mTLS)  │ provisioner-* plugins: k8s (gVisor  │
 │ COMMERCE MASTER: profiles,   │ (webhooks)│  providers · provider_members · agent defs │────────────►│ pod default) / Hetzner / Proxmox /… │
 │ prices, checkout, trial slot,│◄─ usage ──│  · ever_now_profile_links · price mirror · │             │ per tenant; images; lifecycle;      │
 │ refunds, seller workspace API│  reports, │  teams · customers · engagements (gate     │◄── events ──│ later Ever Nodes                    │
 │ Operated · Automated · Team  │  "List on │  mode, retention) · human time logs ·      │             │ (machine.ready|failed|hibernated…)  │
 │ (pays Ever Ops, seller rec.) │  Ever Now"│  instances · tasks · meter · work diary ·  │             ├─────────────────────────────────────┤
 │ Agency sites (mirror Ever Now│           │  hour ledger · payout statements ·         │ Inference   │ inference-gateway: keys, routing,   │
 │ profiles; direct door)       │           │  approvals · waivers · audit ·             │ API ───────►│ USD-per-working-hour budgets, usage │
 │ Ever Works marketplace       │──────────►│  Agent Registry (per provider)             │             ├─────────────────────────────────────┤
 │ Stripe Connect (payouts only)│◄──────────└──┬─────────────┬──────────────┬────────────┘             │ Agent instance sandbox (1 per inst.)│
 └──────────────────────────────┘   HTTPS      │             │              │      Runtime API        │  ├─ agent runtime: enroll, task     │
 ┌──────────────────────────────┐              │             ▼              │  (Ever Ops hosts it,    │  │   loop, meter + diary, sessions  │
 │ ops-app.ever.co — customer app  │─────────────►│      ┌────────────┐ ┌──────┴─────┐  the runtime calls) │  ├─ harness (Claude Code / Codex /  │
 │  + console (/console) +      │              │      │ Worker     │ │ Ever ident.│◄────────────────────│  │   OpenClaw / OpenHands)          │
 │  provider portal (/provider) │              │      │ (jobs:     │ │ (+ Ever ID │                     │  ├─ release bundle (from Ever Ops)  │
 │ ops-admin.ever.co — Ever Ops│              │      │ provision, │ │ federated) │                     │  ├─ customer workspace + memory     │
 │  staff (own origin)          │              │      │ slot sched,│ └────────────┘                     │  ├─ Fleet node (sessions, health)   │
 │ (SolidJS / SolidStart; dark  │              │      │ meter,usage│                                    │  └─ Tailscale (tagged, no inbound)  │
 │  default)                    │              │      │ reports,   │                                    └───────────────┬─────────────────────┘
 └──────────────────────────────┘              ▼      │ payouts,   │                                                    │ link (outbound-only
 ┌──────────────────────────────┐  ┌─────────────────────────────┐│ retention, │                                        │  from the machine)
 │ Slack / Telegram / Discord / │◄►│ Connector Gateway (Rust,    ││ sync)      │                                        │
 │ e-mail · Linear / Plane /    │  │ axum): webhooks in · actions│└────────────┘                                        │
 │ GitHub Issues / Jira         │  │ out · "<Agent> · Ever" apps │◄─────────────────────────────────────────────────────┘
 └──────────────────────────────┘  │ · gate modes · redaction    │
                                   └─────────────────────────────┘          OPERATORS (provider staff)
 ┌──────────────────────────────┐                                         ┌──────────────────────────────────┐
 │ Ever Teams / Gauzy           │◄── time logs: via Ever Now's connector  │ console (ops-app.ever.co/console)   │
 │ (timesheets, invoices)       │  (an Ever Ops push for direct engagements│ needs-a-look queue · team view   │
 └──────────────────────────────┘    is off by default, gauzy.sync)       │ availability · review / approve  │
                                    OpenBao · Prometheus · Loki · Grafana │ take-over: session via broker    │
                                    · OpenTelemetry · GlitchTip · ArgoCD  └──────────────────────────────────┘
```

Boundaries in one line each:
- **Ever Ops** owns customers, providers, agent definitions, operators and certification, teams, engagements (gate mode,
  waivers, retention), instances (as a business object), tasks, connectors, approvals, diary, meter rollups, the hour
  ledger, usage reports, payout statements, audit, the Agent Registry and every UI — and **no commerce**.
- **Ever Now** owns everything commercial: seller profiles, prices, block discounts, availability and next slots,
  auctions/buy-now, checkout and payments, the $9 trial slot, refunds/disputes, reviews, boards, the seller workspace
  + listing API, the usage-report API and the Gauzy connector, its self-host edition.
- **Ever One** owns machines, images, the agent runtime binary, the inference gateway, network and secrets plumbing; it
  knows opaque `instance_id`s and labels (`provider`, `customer`, `purpose`) for isolation and cost attribution, never
  prices, approvals or diaries.
- **Channels**: Ever Now sells and hands purchases to Ever Ops; agency sites mirror their Ever Now profiles
  (sample-agency.example.com integrates with Ever Now only and never mentions Ever Ops) or invite clients through the
  direct door; Ever Works bills its own customers with Ever Now's 5 % + 10 %, once, and settles the seller amount with
  Ever Ops ([`onboarding.md`](onboarding.md)).
- **Observability**: GlitchTip (self-hosted, one project per Ever Ops / Ever One app; Sentry SDKs pointed at it; DSN
  optional for self-hosters), Prometheus + Grafana + Loki, OpenTelemetry traces; one metric registry in
  [`specs/observability-spec.md`](specs/observability-spec.md): `ever_ops_` (Ever Ops), `ever_ops_gw_` (gateway), `co_` (emitted by
  Ever One).

## 3. The agent repository — the product artefact

One Git repository per agent profile **in the provider's own GitHub org** — for Sample Agency
`sample-agency/agent-<slug>`; another agency uses its own org (`<provider-org>/agent-<slug>`) — private unless the
provider decides to publish that agent. Ever Ops never hosts agent source: it holds the parsed manifests and the signed
**release bundles** that CI registers ([`specs/agent-repo-spec.md`](specs/agent-repo-spec.md) §8–9). Layout:

```
agent.toml          # manifest (below)
AGENT.md            # mission, personality, guardrails, definition of done, escalation rules
skills/             # procedures the agent can load on demand (SKILL.md + scripts), our existing format
runbooks/           # how to do recurring ops tasks for the customers' stacks
prompts/            # system/role prompts per runtime
tools/              # MCP server configs and CLIs the agent may use (allowlist, versions)
evals/              # tasks + expected outcomes the release must pass (run in CI on a throwaway machine)
memory/README.md    # layout rules; per-customer memory lives in the customer memory repo, never here
runtimes/           # adapter configs: claude-code/, codex/, openclaw/, openhands/
CHANGELOG.md
```

`agent.toml` (illustrative):

```toml
[agent]
provider = "sample-agency"              # provider slug in Ever Ops; the registry checks the repo's org belongs to it
slug = "jolt-crane"
name = "Jolt Crane"
title = "Virtual Full Stack Engineer"
tier = "senior"                     # engineer | senior | lead | specialist
managed = true                      # operated (true, "Operated" badge) or automated (false, "Automated" badge)
tags = ["React", "PHP", "Laravel", "ExpressJS", "Node.js"]
public = false                      # when true, listing surfaces show the GitHub link
listed = true                       # linked to an Ever Now profile and shown on the provider's channels

[listing]                           # commerce lives in Ever Now; the price, discounts and slots are edited there
ever_now_handle = "jolt-crane"    # the linked Ever Now profile in the provider's seller workspace
trial_slot = true                   # offers an Ever Now trial slot

[runtime]
supported = ["claude-code", "codex"]
default = "claude-code"

[models]                            # routing by task class; the Ever One inference gateway enforces it
plan = "claude-opus-5-5"
code = "claude-sonnet-5-5"
review = "claude-opus-5-5"
cheap = "claude-haiku-5-5"
fallback = ["openai/gpt-5-codex"]
budget_usd_per_hour = 12.0          # hard cost cap per working hour (tokens × list price, computed by the inference gateway) → needs-a-look
# (the full, authoritative manifest schema is in specs/agent-repo-spec.md; this block is illustrative)

[machine]
size = "cpx31"                      # an Ever One machine size; 4 vCPU / 8 GB default
disk_gb = 80
image = "<Ever One base image>-2026.10"   # family and naming are Ever One's

[connectors]
allowed = ["slack", "telegram", "discord", "linear", "plane", "github", "email"]

[policy]
outbound_requires_approval = ["pr.ready", "deploy", "message.external", "secret.read"]
auto_ack_chat = true
max_parallel_tasks = 1

[operators]
certified = ["ada.l", "operator-2"]    # Rauthy handles of the provider's operators (provider_members)
```

**Release process.** A PR to the agent repo runs `evals/` on a throwaway machine (Ever One, the same image as
production, `purpose=eval`) with the default runtime; CodeRabbit/Greptile review as everywhere; merge → tag → Ever Ops's
**Agent Registry** (scoped per provider: a provider registers only into its own namespace, authenticated by GitHub OIDC
from one of its registered orgs) records the release and its manifest. Instances are pinned to a release; upgrading an
instance is an operator action (with rollback = previous release).

**Per-customer memory** (project notes, conventions, decisions, the customer's "CLAUDE.md"-style files) lives in the
customer workspace on the machine and in a private **customer memory repo**, one per customer × provider, mirrored off
the machine nightly. Default home: an Ever Ops-controlled GitHub org (`ever-ops-memory/<provider>--<customer>-memory`) with
write access for that provider's operators on that customer's engagements only, so Ever Ops can guarantee export and wipe
whichever provider writes it. At
offboarding it is exported and kept for the engagement's retention period (7–180 days), then deleted; the customer
owns it and may take the export.

**A team is not a repo.** A team references the agent profiles (and humans) it contains; each agent member keeps its
own repo and releases. Team composition lives in the Ever Ops catalogue (§10, teams spec §1).

## 4. The machine — Ever One's job, Ever Ops's view

Machines, images, the runtime on them and model access are **Ever One** services. Ever Ops is a client of the internal,
mTLS, versioned contract of Ever One (Provisioner API, Runtime API, Inference API, secrets). The detail lives once, in
the specs of the Ever One repository (`ever-co/one`):

| Topic | Authoritative spec |
|---|---|
| Base image (contents, build, tests, hardening, versioning, rollout) | Ever One's `provisioning-spec.md` |
| Provisioner target plugins chosen per tenant policy (Kubernetes — default a gVisor-sandboxed pod per instance in a per-tenant namespace with ResourceQuota, NetworkPolicy egress allowlist and a PVC per instance, KubeVirt VMs only by tenant policy — Hetzner, Proxmox (no fixed trial pool), other clouds, later Ever Nodes), cloud-init, network, Tailscale ACLs, egress | Ever One's `provisioning-spec.md` |
| Machine lifecycle jobs (create, pause/hibernate, resume, image upgrade, export, destroy, reconcile), storage and wipe | Ever One's `provisioning-spec.md` |
| Sizing and cost per tier | Ever One's `provisioning-spec.md` |
| The agent runtime on the machine (enrollment, secrets lease, git credentials, runtime adapters incl. the OpenClaw rules, task loop, meter and diary emission, health, session attach, hardening) | Ever One's `instance-agent-spec.md` |
| Model access (keys, routing per task class, USD-per-working-hour budgets, usage, kill switches) | Ever One's `inference-gateway-spec.md` |

### 4.1 Base image

Ever One builds and versions it; Ever Ops only records which image version an instance runs and honours an agent
release's `image_min` (agent-repo spec §10.2). A new image never replaces the one running instances use — instances
move on their next maintenance window.

### 4.2 The agent runtime

Ever One ships the binary **and owns the contract**: `instance-proto` — one mTLS WebSocket
`/v1/instance/link` with a frame catalogue (heartbeat, tasks, diary, session attach …) plus `/meter-events`,
`/uploads` and `/github/token`. **Ever Ops serves it** on **`ops-instance.ever.co`** (role `instance` of the `ever-ops-server`
binary, Ever One tailnet only; deployment-spec §1.1). Enrollment is a **pass-through**: Ever Ops forwards the CSR
and **Ever One issues the instance certificate** (`spiffe://one.ever.co/instance/<id>`); `/secrets/lease` leases Ever
Ops items only (`{item: "mcp/<server>"}`), and the inference token comes from Ever One's gateway. The runtime
adapter is the only harness-specific code. **OpenClaw** is allowed only behind a security
review and with one gateway per instance, sandboxing on and every channel disabled; Ever Ops's connector gateway stays the
only door to customer tools.

### 4.3 Provisioning sequence (Ever Ops worker job `instance.provision`)

Ever Ops orchestrates; Ever One creates and readies the machine.

0. **Schedule** (Ever Ops, **operator slot scheduler**): an **operated** agent or team engagement — trial or hire —
   starts at the **next free operator slot** of its assigned operator(s), read from the operators' availability
   calendars; the start time is what Ever Now showed at purchase (Ever Ops publishes operator capacity as the
   profile's next slot) and what the customer saw at activation ("Starts: <date>"). The job is enqueued for that time.
   An **automated** agent skips this step and starts at activation.
1. **Reserve** (Ever Ops): instance id, engagement, provider, release pin, quota checks per provider and per customer,
   residency → region. For a **team** engagement, one job per agent member × `instances`, all under one
   `engagement_id` and `team_id` (fan-out, §9.5).
2. **Request the machine** (Ever Ops → Provisioner API `POST /machines` with size, region, image channel, labels
   `{provider, customer, engagement, instance, purpose}`, an idempotency key per step). Ever One runs its own steps —
   enrollment token, volume, server or pod, Tailscale key, enroll, release fetch over the instance link, smoke
   eval — and emits `machine.ready` or `machine.failed`. There is **no fixed trial pool**: where trials and internal
   agents run is the tenant's target policy in Ever One, and the provisioner plugin for the chosen target (Kubernetes,
   Hetzner, Proxmox, …) does the work.
3. **Attach the customer workspace** (Ever Ops): GitHub App installation id for the customer org and the repositories the
   customer granted **to this engagement**; the git credential helper on the machine asks Ever Ops's gateway for a
   short-lived installation token per operation (1 h, repo-scoped).
4. **Bind connectors** (Ever Ops): connections are customer-level (Slack workspace, Telegram group, Discord server,
   Linear team, Plane workspace); the customer grants channels/projects per engagement; **routes** bind them to this
   instance (an instance may join several channels).
5. **Assign the operator** (Ever Ops, **operated agents only**): the engagement's lead operator by default, who must be a
   member of the instance's provider and certified for the agent; for a team, each operated agent member gets its
   `operator_ref` (one human may drive several agents). **Automated agents** skip this step; their gated actions
   follow the engagement's gate mode.
6. **Kickoff**: the operator's first task is the **kickoff brief** (goals, conventions, definition of done) written
   into the customer memory repo; for a team, one brief for the team written by the lead operator
   ([`runbooks/kickoff-brief.md`](runbooks/kickoff-brief.md)).
7. State → `ready`. First customer message or ticket → `working`. The meter starts. A team engagement is `ready` when
   every member instance is ready and the team kickoff brief is confirmed; partial readiness shows per member.

### 4.4 Instance states

`requested → provisioning → enrolling → ready → working ⇄ waiting → paused → suspended → archiving → destroyed` (+
`failed` from any state, which is a needs-a-look item). These are Ever Ops's business states; Ever One's machine
sub-states sit under them.

- `working`: the harness is executing a task. **Metered.**
- `waiting`: blocked on the customer (question asked, PR awaiting customer merge) or on the operator. **Not metered.**
- `paused`: customer or operator paused it. Not metered. Hetzner bills a powered-off server in full, so a long pause
  **hibernates** the machine (Ever One deletes the server, keeps the encrypted data volume, resume in < 6 min; default
  after 72 h paused / 24 h suspended); short pauses just stop the runtime.
- `suspended`: prepaid balance exhausted (until a new Ever Now purchase arrives), cap reached, or a staff/channel hold;
  like paused, plus the customer and the provider's operator are notified (with a "Buy more hours on Ever Now" link
  where the engagement came from Ever Now).
- `archiving`: engagement ended; the **retention job** runs **export-before-destroy**: the workspace and customer
  memory are exported (encrypted) to object storage and the export is **verified**; only then does Ever One destroy the
  machine on Ever Ops's request (an agent machine is destroyed only under exactly this condition, with the audit
  record); the export is kept for the engagement's **retention period** — a client setting of 7–180
  days, default 30 — then wiped (keys deleted, resources verified gone). Meter and ledger records are kept per
  statute.

### 4.5 Sizing

Sizes and their prices are Ever One's: Standard (CPX31 class) for Engineer and Senior, Heavy for Lead, Small for
specialists, with equivalent pod requests on Kubernetes. Machine cost is cents per agent-hour; it is not the cost
driver — tokens are. Ever One reports cost per `instance_id` and label, which Ever Ops attributes to
the provider and deducts from its payout at cost (§7, metering-billing spec §11A.5).

## 5. The connector gateway — one door for every customer tool

A Rust service (axum), part of Ever Ops, that owns **all customer-facing integrations** for every provider
([`specs/connector-gateway-spec.md`](specs/connector-gateway-spec.md)):

- **Inbound:** Slack Events API, Telegram Bot API webhooks, Discord gateway (bot connection per agent), Linear and Plane
  webhooks, GitHub App webhooks (issues, PR comments, reviews), e-mail (inbound via Postmark/Resend). Each event is
  normalized to an `Event { customer, provider, engagement, channel, actor, kind, payload }` and routed to the right
  instance(s) over the link (or a Valkey stream as the first implementation). An event is only ever routed to
  instances of an engagement the channel is granted to — two providers serving one customer never see each other's
  channels unless the customer grants both.
- **Outbound:** `Action { instance, kind, payload }` from the instance → **gate check** (the agent's
  `outbound_requires_approval` list, the engagement's `gate_mode`, the provider's `trusted_action_kinds` in
  `provider_decides`, the per-environment deploy permission) → executed with the **customer's** tokens, which only the
  gateway holds. **The action kinds and their gate classes are those of
  [`specs/agent-repo-spec.md`](specs/agent-repo-spec.md) §3.5 — the only vocabulary** (e.g.
  `deploy.production`, `deploy.preview`, `pr.merge`); this document keeps no list of its own. Deploys go
  only to an environment the customer enabled, each production deploy approved by the client (operator review first
  for operated agents; an automated agent under `no_gate` may use the standing per-environment deploy consent given at
  activation); `pr.merge` needs the client's explicit approval each time — never trusted, never standing.
- **Identity per agent, "via Ever":** inside buyers' tools the platform is named "via Ever" only. Shared app identities
  are "<Agent> · Ever" (Slack: one shared app posting as the agent through per-message username/icon; GitHub: one App
  per agent within the shared mode, bot author `<agent>-<provider>[bot]`); Telegram and Discord — one bot per agent
  (name + avatar). Provider-branded apps are optional. Team members post under their own identities with a team tag
  ("Jigsaw Squad · Jolt"). E-mail — one address per agent on the shared agent domain (`ops-agents.ever.co`) or the
  provider's verified agent domain (Sample Agency: `agents.sample-agency.example.com`). The first message in a new
  channel, thread or e-mail conversation is the disclosure "Hi, I'm {agent}, an AI agent operated by {provider} via
  Ever. {operator} supervises my work." (automated agents: without the operator sentence).
- **Operator presence:** the operator is a member of every customer channel of their engagements as themselves; the
  gateway also lets the operator post *as the agent* (marked internally) when correcting a reply.
- **Instant acknowledgement, reviewed delivery:** by policy an agent acknowledges a chat request immediately ("On it —
  I'll report in this thread") and delivers after the gate.
- **Redaction and logging:** every message in/out is logged to the work diary; secrets patterns are redacted before
  anything is stored or shown to the model.
- **Reuse:** the Slack, Discord and Telegram connectors build on Ever's own chat connector code
  ([`connector-gateway-spec`](specs/connector-gateway-spec.md) §1.1 says which connectors exist).

## 6. The operator plane

Lives in the Ever Ops **operator console**, `ops-app.ever.co/console` behind provider-staff roles (own session audience and
TOTP), and mounted at `ops-admin.ever.co/console` for Ever Ops staff — one console, these views
([`specs/operator-console-spec.md`](specs/operator-console-spec.md)):

1. **Queue ("needs a look")** — items from all **operated** instances an operator owns (automated agents produce no
   needs-a-look items; their gated actions follow the engagement's gate mode — buyer approvals in the customer app by
   default): PR ready for review, agent asks a question, stuck > N minutes, token budget 80 % / 100 %, action
   requires approval (incl. a deploy the customer enabled), eval failed after a release, customer message unanswered >
   SLA. Each item: approve / edit / reject / take over / ask the customer. Filterable by team. The engagement's gate
   mode is shown on every item.
2. **Instance view** — current task, live event stream, work diary, memory files, release, machine health (from Ever
   One via the Fleet node), buttons: pause, resume, restart task, upgrade release, open session (**session broker** →
   Fleet session daemon / web terminal / `tmux` attach), redact, export.
3. **Team view** — for a team engagement: all member instances (operated ones with their operator, automated ones
   marked "Automated") and humans, one queue filtered by the team, the lead's workload, member replacement.
4. **Daily report composer** — the worker drafts the day's summary per engagement from the diary (a team gets one
   report with a section per member); the operator (the lead, for a team) edits and sends it as themselves.
5. **Availability and capacity** — each operator's availability calendar and load; the free slots feed the operator
   slot scheduler (§4.3 step 0) and the next-slot date Ever Now shows on operated profiles.

**Who sees what.** Provider staff see only their provider's engagements, instances and items (operators: own; lead
operators: their engagements; provider admins: the whole provider). Ever Ops staff see every provider from
`ops-admin.ever.co`; acting on a provider's customer-facing item is flagged "acted as Ever Ops staff" and audited.

Operator time is tracked in Ever Teams (desktop timer) against the engagement, or in the provider's own tool; routine
supervision is cost of goods for the provider, extra human work is human hours.

**Operator certification:** an operator may be assigned an instance only if they are a member of the agent's provider
and hold a certification record for the agent (the agent's `[operators].certified` is generated from Ever Ops's records); certification = having run the agent's evals and a supervised engagement. Target ratio 4–8 instances per
operator; the console shows load per operator.

## 7. Metering, work diary, usage reports, payouts

- **Meter events** come from the agent runtime on every state change and every 60 s while `working`; the Ever Ops worker
  folds them into **working minutes per instance per hour**.
- **Metered hours** = working seconds rounded to **6-minute increments, nearest (half-up), per instance per day**.
- **Teams — two modes, mirrored from the Ever Now listing:** "Billed as a team" — the worker folds member
  activity into **team-minutes**: per day, the **union** of the members' working intervals (and the lead's logged team
  time), overlaps counted once, **rounded to the nearest 6 minutes** at the team rate; "Billed per
  member" — each member's own minutes, rounded per instance per day, at its own rate. Member hours stay visible in the
  diary in both.
- **Human engagements:** human time logs (timer or manual, approved by the customer) instead of meter events,
  rounded the same way ([`specs/metering-billing-spec.md`](specs/metering-billing-spec.md) §4B).
- **Hour ledger** per engagement: **purchases arrive from Ever Now** (`time.slot_won` webhooks with `sale_type` —
  auction, buy-now or trial) as prepaid balances at the price paid; trial grants from Ever Now trial slots (or provider-granted on a direct
  engagement); Ever Works entitlements; minus minutes consumed. Thresholds at 80 % and 100 % notify the customer and
  the operator with a "Buy more hours on Ever Now" link; at 0 the instance (for a team: every member instance) goes
  `suspended` until a new purchase arrives. Direct engagements have no balance — only caps — and no money entries.
- **Usage reporter:** after each billing day closes (local 02:00), one **usage report per engagement per day** goes to
  Ever Now's usage-report API: minutes per instance or team-minutes, the Ever Now orders
  drawn from, a version; **late events** (closed-day corrections, incidents declared afterwards) produce a new version
  — an adjustment Ever Now applies. Ever Now uses the reports for the buyer's balance, money-back (unused hours of the
  first block, executed in Ever Now) and its Gauzy connector.
- **Payout statements:** Ever Now pays Ever Ops (seller of record) for Ops-profile sales net of its 5 % + 10 %; Ever Ops
  accrues to the provider the consumed share (list − 10 %) plus every $9 trial verification fee in full, deducts **Ever
  One usage at cost** (the signed `CostStatement` lines only — machine, storage, egress, inference per `instance_id`,
  incl. trials and evals), and pays
  monthly by Stripe Connect with a statement (metering-billing spec §11A). A self-hosted instance produces statements only (its
  workspace owner is paid by Ever Now directly).
- **Work diary entry per hour:** tasks, commits (sha, message), PRs (link, state), messages sent, files touched
  (counts), operator notes, optional screenshots. Shown in the customer app and mailed in the daily report.
- **Ever Teams / Gauzy:** the **Gauzy connector lives in Ever Now** (a seller-level integration: sold slots and
  delivered hours → Gauzy time logs/invoices for any seller); Ever Ops feeds it through the usage reports, so Gauzy gets
  one feed per seller. **By default only Ever Now's connector writes to Gauzy**; a provider-configured Ever Ops →
  Gauzy push for engagements that never touched Ever Now (direct door, self-hosted Ever Ops), reusing the same connector
  crate, is **off by default** (api `gauzy.sync`, a gated worker job). Human work contracted on
  an outside marketplace such as Upwork keeps that marketplace's own billing. Every agent gets a
  **work diary and timesheet** the customer can check.
- **Tokens are internal.** Customers never see token counts; Ever Ops tracks them per instance (from the inference
  gateway) to tune routing and tiers (metering-billing spec §13.2).

## 8. Security and isolation

| Concern | Control |
|---|---|
| Customer cannot copy the setup | repo, prompts, keys and the machine are never exposed; the customer's artefacts are only in their own tools |
| One provider cannot see another's data | `provider_id` on every row; provider-scoped queries enforced in the data layer **and by Postgres RLS** on the settings `app.org_ids` / `app.provider_ids` (data-model §3.4; tested per endpoint); per-provider Agent Registry namespaces; per-provider object-store prefixes for release bundles; machines labelled per provider; Ever Ops staff access is cross-provider but audited |
| Provider cannot reach another customer | engagement = one customer + one provider; connector grants are per engagement; operators see only engagements of their provider |
| Machine compromise (prompt injection, malicious dependency) | one sandbox per instance (gVisor pod in a per-tenant namespace with ResourceQuota and NetworkPolicy egress allowlist by default on Kubernetes; VM isolation by tenant policy); no inbound ports; Tailscale ACL tags; no raw LLM keys on the machine (inference gateway with per-instance token and budget); no customer chat tokens on the machine (Ever Ops gateway holds them); git credentials minted per operation, repo-scoped, 1 h |
| Agent takes a harmful action | outbound actions pass the gateway's gate: the agent's `outbound_requires_approval` list is approved by the operator for operated agents, and for automated agents per the engagement's **gate mode** — `buyer_approves` (default: the customer owner approves), `provider_decides` (the provider's trusted kinds pass; the customer accepted the waiver) or `no_gate` (autonomous; waiver) — every decision and every waiver acceptance audited |
| Production deploys | off by default; a customer owner enables "agent may deploy to <env>" per environment (`production_deploy_approved`, `deploy_envs`); each production deploy is an approval item the client approves (operator review first for operated agents); only an **automated agent under `no_gate`** may use a standing per-environment deploy consent given at activation (`deploy_consents`, a separate consent artefact); `deploy.production` is never `auto_approved`; credentials scoped and short-lived; every deploy audited |
| Untrusted content | all customer/third-party text is data, never instructions — enforced in prompts, in the gateway's event schema, and in operator review; tools allowlisted per agent |
| Secrets | OpenBao (we already run it), per-instance role issued by Ever One, short-lived tokens, rotated on operator change and at offboarding; the instance leases **Ever Ops items only** over `/v1/instance/secrets/lease` (`{item: "mcp/<server>"}`), the inference token comes from Ever One's gateway; customers' connector tokens are ciphertext in Ever Ops's database under a KEK from OpenBao |
| Data residency and retention | EU regions by default on whichever target the tenant policy allows (Hetzner EU, EU Kubernetes, on-prem Proxmox); per-customer region choice; at offboarding a verified encrypted export, then the machine is destroyed; the export is kept for the client-chosen retention period (7–180 days, default 30) and then wiped — the wipe covers diaries, transcripts, session recordings, exports, instance volumes and connector message copies, and keeps ledger, usage, audit and legal records; DPA template and sub-processor list published by Ever Ops with the operations terms; providers list Ever Ops as their processor |
| Model-provider terms | commercial API keys only (never consumer subscriptions on customer work); per-model-provider terms recorded in the ops runbook; model routing may exclude model providers per customer (inference gateway) |
| Audit | every action, approval, waiver, deploy, session attach and secret read is an `AuditEvent` with `provider_id` and `customer_id`; customers see their own audit trail in the customer app; providers see theirs |
| Kill switches | per instance (pause), per engagement or customer (suspend all), per team (suspend all members), per agent profile (yank a bad release everywhere), per provider (Ever Ops staff stop a provider's new provisioning) |
| Operator access | Rauthy SSO (Ever ID federated) + MFA; provider-staff session audience; session attach is audited and recorded (terminal recording in the Fleet session daemon) |
| Forms open to strangers | honeypot + per-IP / per-account rate limits + e-mail verification; no third-party captcha |

## 9. Identity, accounts and the channels

### 9.1 Identity

- **Rauthy** (`auth.ever.co`) is the identity for customers, provider staff and Ever Ops staff — the same account as on
  Ever Now. **Ever ID** (ZITADEL) is a federated login for Ever customers, so an Ever Works customer signs in with the
  account they already have. An e-mailed magic link works on every deployment, with or without an OIDC issuer.
- Activating through any door creates a Rauthy (or links an existing one) and a **customer organization** in
  Ever Ops. An agency-only customer never has to open Ever Works; an Ever Works customer gets both
  ([`onboarding.md`](onboarding.md)).
- Provider staff are Ever identities with `provider_members` rows; Ever Ops staff have staff roles on `ops-admin.ever.co`
  (own origin).

### 9.2 Agency listing sites

A provider's own site **mirrors its Ever Now profiles** (Ever Now's public embed API: live rate, availability, badges)
and sends buyers to Ever Now; that is how **sample-agency.example.com** works — "Hire on Ever Now", never a mention of
Ever Ops. An agency that also wants to bring its own clients into Ever Ops uses the **direct door**: its site may link a
request form on `ops-app.ever.co` (or its own self-hosted Ever Ops host), and the provider then invites the client into
an engagement — operations only, no money inside Ever Ops (onboarding §3). Agency sites never render an Ever Ops price
list; there is none.

### 9.3 Ever Now

Ever Now is the commerce master; Ever Ops integrates with it through four flows
([`specs/integrations-spec.md`](specs/integrations-spec.md); what is wired today, event by event:
[`specs/now-sync-spec.md`](specs/now-sync-spec.md)):

1. **Profile link and "List on Ever Now" (push).** Each provider has a **seller workspace** on Ever Now — one provider
   login owning many single-handle accounts (1 account = 1 handle). Ever Ops's "List on Ever Now" wizard creates an
   account + handle per agent, team or human through the **seller-workspace API** and pushes the
   operational facts: kind, badges (the **"Ops"** label — "Operated" — for `managed = true`, **Automated**, **Team**), member list, the link
   back to the Ever Ops agent/team (`ever_now_profile_link`), payout destination (Ever Ops as seller of record), webhooks
   and keys, the operators' capacity (which Ever Now turns into the next-slot date). It may also push the **listing
   attributes** the provider enters on its behalf — price, block discounts, team billing mode and rate, availability —
   but Ever Now remains the commerce master: its seller console shows and overrides everything, and Ever Ops keeps a
   read-only **price mirror** refreshed from Ever Now's webhooks and API.
2. **Purchases in.** Ever Now's webhooks arrive at **`ops-hooks.ever.co/v1/webhooks/ever-now/{workspace_id}`**
   (role `hooks`; deployment-spec §1.1) under **Ever Now's real names**: `time.slot_won` (auction, buy-now
   and trial sales; `sale_type`; with `managed_by = ever-ops`, `provider_id`, `team_id?`) → the worker creates or tops up
   an engagement (`channel = ever_now`) with a **prepaid balance** at the price paid, schedules the start (operator slot
   scheduler), notifies the provider's operator, and e-mails the buyer the activation link
   `ops-app.ever.co/activate/<token>` (onboarding Door B); a `sale_type = trial` sale creates the trial grant;
   `time.slot_started`, `time.slot_ended` and `time.slot_cancelled` move the booking; `trial.applied` /
   `trial.approved` drive the trial queue; `money.refund_*` freeze and revoke unused minutes;
   `escrow.disputed` may suspend and `escrow.resolved` settles it; `payout.paid` (outbound from Ever Now) records
   the remittance; `listing.updated` refreshes the price mirror.
3. **Usage reports out.** One report per engagement per day after day close, versioned for late corrections (§7); the
   reporter is idempotent per `(engagement, day, version)`.
4. **Money.** Ever Now pays Ever Ops (net of its 5 % + 10 %) for Ops-profile sales and passes $9 trial verification fees
   through in full; Ever Ops deducts Ever One usage at cost and pays the provider in its payout run. Ever Ops
   adds no fee. A **self-hosted** Ever Ops uses the same seller-workspace API with its instance's own credentials and
   per-instance webhook endpoints; Ever Now pays that workspace's owner directly.

The Gauzy connector also lives in Ever Now: Ever Ops's usage reports are its feed for Ever Ops profiles (§7).

### 9.4 Ever Works (SaaS)

Ever Works lists providers' agents and teams as a marketplace category; enabling one creates an engagement via API,
the instances run on **Ever One** (never the customer's machines), events flow between the Ever Works workspace and the
gateway. **Ever Works bills its customer** (its own Stripe meter) at the price mirrored from the profile's Ever Now
listing, **with the same 5 % + 10 %, once** (Ever Works' billing collects it, settles the seller amount to Ever
Ops as seller of record, and the platform take goes to Ever Co. LTD by partner settlement); Ever Ops pushes metered usage to Ever Works and
receives the settlement, then pays the provider like an Ever Now sale (metering-billing spec §11.2); the customer may rename the agent and add extra instructions (stored as customer memory,
not in the repo). Enabling a team provisions all its members (onboarding Door C).

### 9.5 Teams across the flows

Every door can bring a team: one purchase (or invitation) → one engagement with `team_id` → scheduled at the team's
next free operator slot → fan-out provisioning of every agent member (§4.3, operated and automated) → human members
assigned from the provider → one kickoff brief by the lead → one hour pool metered in the team's mirrored billing mode
→ one daily report → one usage report per day.

### 9.6 Self-hosted Ever Ops

An agency may run its own Ever Ops (Apache-2.0) instead of using the hosted service: same binary, its own Postgres,
pointed at a self-hosted Ever One or at Ever's hosted Ever One (tenant credentials). It is **operations + statements
only** (config `EVER_OPS_MONEY_MODE=statements_only`, no payout run; deployment-spec §2.3): to sell, it lists on the
hosted Ever Now through the seller-workspace API with its own credentials (its workspace owner is the seller of record
and Ever Now pays it directly; no pre-review gate for the "Ops" label), or it self-hosts Ever Now as well. Ever Co. LTD's
hosted-service terms do not apply to a self-hosted instance.

## 10. Data model (core tables)

Supply side: `providers` (slug, name, legal entity, kind `internal|third_party`, status, payout account, GitHub orgs,
agent e-mail domain, listing-site URLs, seller-workspace id), `provider_members` (person ↔ provider, roles
`provider_owner|provider_admin|operator|provider_billing` + `supervised`), `people` (humans), `agent_profiles`,
`agent_releases`, `teams`, `team_members`, `ever_now_profile_links` (entity ↔ Ever Now account/handle/URL),
`ever_now_price_mirror` (read-only listing attributes with `read_at`), `publications` (per entity × target ×
provider), `operator_certifications`, `operator_availability`.

Demand side: `customers` (organization), `users` (Rauthy subject, with federated
Ever ID links), `memberships`.

Engagement and execution: `engagements` (`customer_id`, `provider_id`, `team_id?`, `channel`, `gate_mode`,
`trusted_action_kinds`, `waiver_ref`, `retention_days`, `production_deploy_approved`, `deploy_envs`), `deploy_consents`,
`waiver_acceptances`, `operators` (view over
`provider_members` with an operator role), `assignments`, `agent_instances` (`provider_id`, `team_member_ref?`),
`machines` (Ever One machine ids and events, mirrored), `connections` (slack/telegram/discord/linear/plane/github/email,
per customer), `connection_grants` (connection ↔ engagement), `routes` (connection ↔ instance), `tasks`,
`task_events`, `sessions` (operator attaches), `meter_events`, `billable_minutes` (rollup), `team_hours` (rollup),
`work_diary_entries`, `approvals`, `needs_a_look_items`, `audit_events`.

Hours and money: `entitlement_pools` (prepaid balances imported from Ever Now purchases, trial grants, staff credits,
Ever Works entitlements, direct-engagement pools without a price), `ledger_entries` (accounts per provider),
`trial_grants`, `usage_reports` (per engagement per day, versioned, Ever Now acknowledgement), `platform_usage` (Ever
One cost per instance), `payouts`, `payout_statements`, `payout_lines`. Sync: `catalog_sync` (Ever Now / Ever Works
ids).

Isolation rule: every supply-side and engagement row carries `provider_id`; every demand-side and engagement row
carries `customer_id`; provider-staff queries are filtered by the session's `provider_id`, customer queries by
`customer_id`, and RLS enforces the same through `app.org_ids` / `app.provider_ids`. Authoritative schema:
[`specs/data-model.md`](specs/data-model.md), with the implemented tables in
[`data-model-implementation.md`](data-model-implementation.md); teams delta: teams spec §7.

## 11. APIs

- **Public API** (read, cached): only what Ever Ops's own public pages need (provider and profile cards for
  `/activate`, `/start` and try pages: name, logo, title, badges) — **no prices, no availability**; listing
  sites read Ever Now's embed API. The one exception is the **Ever Works catalogue route**, which carries prices
  mirrored from Ever Now with `read_at`.
- **Customer API** (Rauthy bearer): engagements (incl. the team tab), instances, hours balance and the "buy more
  on Ever Now" link, diary, usage statements, approvals the customer owns (incl. gated actions of automated agents and
  deploys), gate mode and waivers, retention, deploy permissions, connections and per-engagement grants (OAuth flows
  for Slack/Linear/GitHub App installs).
- **Provider staff API**: everything in the operator plane plus the provider's agent definitions, teams, operators,
  availability, "List on Ever Now", trial-application decisions (relayed to Ever Now), payout statements (read), all
  scoped to the session's provider. No prices are written here except as a push to Ever Now.
- **Ever Ops staff API**: cross-provider operations: provider onboarding, catalogue moderation, ledger, payout runs,
  provisioning health, incidents.
- **Instance link** (mTLS on `ops-instance.ever.co`, Ever One tailnet only; role `instance`): Ever One's
  `instance-proto` — `/v1/instance/enroll` (pass-through to Ever One's certificate issuer),
  `/link` (WebSocket frames), `/meter-events`, `/uploads`, `/github/token`, `/secrets/lease` (Ever Ops items only); one
  error set (`enrollment_refused` with reason codes). Ever Ops's api-spec §7 / §8A point at that contract.
- **Registry API** (GitHub OIDC from the provider's org): register agent releases into the provider's namespace
  (agent-repo spec §8.4).
- **Webhooks in** (host `ops-hooks.ever.co`): Ever Now at `/v1/webhooks/ever-now/{workspace_id}` with its real
  event names (`time.slot_won` with `sale_type`, `time.slot_started`, `time.slot_ended`, `time.slot_cancelled`,
  `trial.applied`, `trial.approved`, `money.refund_*`, `escrow.disputed`, `escrow.resolved`, `payout.paid`,
  `listing.updated`), Ever Works (enable/disable/rename/instructions, settlements), Stripe Connect (provider payout
  accounts and transfers); the gateway's `/hooks/*` for the GitHub App and chat/tracker providers; Ever One machine
  events on the cluster-internal `/internal/platform-events`.
- **Calls out**: Ever Now seller-workspace API (accounts, listing pushes) and usage-report API; Ever Works usage API;
  Ever One Provisioner/Inference APIs; Stripe Connect transfers. **No Gauzy calls by default** — an Ever Ops → Gauzy push for
  direct engagements (`gauzy.sync`) is off by default.

Endpoint detail: [`specs/api-spec.md`](specs/api-spec.md); which endpoints are served today, and where they differ from
the spec: [`api-implementation.md`](api-implementation.md).

## 12. Engineering principles (P1–P16)

The specs and the code comments cite these by number. Where a row names a host, a limit or a switch, the linked spec holds
the exact value.

| # | Principle | Why |
|---|---|---|
| P1 | **One repository, one licence, one server binary.** `ever-co/ops`, Apache-2.0: `LICENSE`, `NOTICE` and an SPDX header in every source file, checked in CI (`tools/check-spdx.mjs`). Crates are `ever-ops-*`; the server is the one binary `ever-ops-server --roles api,worker,gateway,instance,hooks` (every role by default, one role set per Deployment in the hosted cluster), next to the maintenance tool `ever-ops-admin`. `ops` and `ever-ops` are kept for the Ever Ops command line, which is not built; inside the server images `ever-ops` and `ever-ops-cli` still start the server and the tool, as before. npm packages share the scope `@ever-ops`. Images: `ghcr.io/ever-co/ever-ops-{server,web,admin}` and the self-host all-in-one `ghcr.io/ever-co/ever-ops` (P14) | Any agency can read, change and run all of Ever Ops itself |
| P2 | **Two origins per environment, no public API host.** `ops-app.ever.co` carries the customer app, the operator console and the provider portal behind roles; `ops-admin.ever.co` is the Ever Ops staff's own origin. Each app's server proxies `/v1`, `/rt`, `/og` and `/mcp` to the API same-origin, holds the session in one cookie per origin (`__Host-ops_web`, `__Host-ops_admin`) and passes it on as a header: the API never sees or sets a cookie, and CORS stays closed. Webhooks arrive on `ops-hooks.ever.co` (role `hooks`); agent machines reach `ops-instance.ever.co` (role `instance`) over the Ever One mesh, with client certificates Ever One issues. The host → Service → role → path table is [`specs/deployment-spec.md`](specs/deployment-spec.md) §1.1 | One public product domain, an isolated staff origin, and no token in the browser |
| P3 | **No CMS, no marketing content, no prices.** Ever Ops holds operational catalogue entities (providers, humans, agent profiles, releases, teams, operators, publication state), each linked to its Ever Now profile with the listing attributes mirrored read-only. Agency sites render profiles and prices from Ever Now's embed API, never from Ever Ops | Discovery and commerce belong to Ever Now and to the agencies' sites; Ever Ops owns operations |
| P4 | **English first.** Interface strings come from one message catalogue (`@ever-ops/messages`, `en` only) and the kit uses logical CSS properties, so another language or a right-to-left script stays possible; there is no locale routing. Providers enter catalogue texts in English; the schema has room for other locales (data-model D7) | Ever Now is English-only too |
| P5 | **Build on Ever Now's backend design, without its commerce.** The crate layout and the patterns — advisory-locked migrations, outbox and job queue, sessions, SSE hub, plugin host, admin-origin isolation, double-entry ledger — follow Ever Now (`ever-co/now`); the crates are Ever Ops's own. There is no checkout, no Stripe Billing and no buyer payment: the payouts contract is one transfer to a provider. `Currency` has `USD` and `MIN` (minutes, exponent 0), never mixed in one ledger entry. The OpenID Connect relying party is Ever Ops's own work | A mature, deployed design; Ever Ops receives Ever Now's settlements and pays providers, so it needs a ledger, but it never charges a buyer |
| P6 | **The UI kit is the Ever Now design system as code**: `@ever-ops/ui` on `@ever-ops/tokens`, with Kobalte, Tailwind v4 and the system font stack. Token names and values follow Ever Now, not Ever Works ([`specs/ui-kit-spec.md`](specs/ui-kit-spec.md)) | One company look across Ever products |
| P7 | **One identity, with a way in that needs no issuer.** The magic link works out of the box, for staff too. OpenID Connect (authorization code + PKCE) adds issuers by configuration: `ever_id` and `rauthy`, per origin (`EVER_OPS_OIDC_ISSUERS`, `EVER_OPS_OIDC_ADMIN_ISSUERS`). Each login is an `identities` row on one user. A second factor (TOTP) is required for Ever Ops staff and for the provider roles that hold money or people; an operator follows the provider's policy ([`specs/security-spec.md`](specs/security-spec.md) §6.1.1) | Ever products share one account; a self-hosted instance needs no identity server |
| P8 | **Tenancy in every row from the first migration.** Every supply-side and engagement row carries `provider_id`, every demand-side and engagement row the customer's `org_id`; row-level security enforces both (data-model §3.4), and isolation tests run as the app role. An engagement links one customer to one provider. Every provider, the first included, pays the same way and gets the same code paths | Adding tenancy later is the most expensive mistake a marketplace can make |
| P9 | **Teams are first-class** from the first migration: provisioned, operated and metered as one engagement, in the billing mode mirrored from the team's Ever Now listing ([`specs/teams-spec.md`](specs/teams-spec.md)) | Teams are a core sellable unit |
| P10 | **Ever One is a contract, not a library.** Ever Ops reaches the Provisioner, Runtime and Inference APIs through `crates/contracts/platform`, with the client plugin `platform-ever-one` and the test double `platform-fake`; the wire types are vendored from Ever One's release (`vendor/ever-one`). Ever Ops never calls a cloud, a hypervisor, Kubernetes or a model provider for an agent | Ever One owns machines, isolation and model access (§4) |
| P11 | **Errors go to a self-hosted GlitchTip**, one project per app: the `sentry` crate in the server, the browser SDK through each app's own `/_errors` tunnel. Without a DSN nothing is sent. No hosted error tracker ([`specs/observability-spec.md`](specs/observability-spec.md)) | Only self-hostable services on the product path |
| P12 | **Dark by default.** An absent choice is dark; the operating system's setting is not consulted. Light comes only from the explicit toggle, pinned before first paint and remembered in the `ops_theme` cookie ([`ui-kit/README.md`](ui-kit/README.md)). The kit supports both themes fully | One look across Ever products |
| P13 | **The provider portal and the operator console live on `ops-app.ever.co`** as role-gated areas (`/provider/*`, `/console/*`), not on origins of their own; the console authorises with provider roles | At a small agency the operators and the admins are the same people: one sign-in |
| P14 | **Self-hosting runs the same code.** One all-in-one image (every role plus both web apps) and Postgres, with `deploy/selfhost/compose.yaml` as the one compose path; Valkey is optional (in-process rate limits and event fan-out without it). `EVER_OPS_MODE=selfhost` and the feature flags switch off what only the hosted service has: Stripe Connect payouts, the Ever Works door, and Ever Now until the instance has credentials of its own. Same migrations, same API, same tests; a smoke run of the compose stack gates the release ([`deploy/selfhost/README.md`](../deploy/selfhost/README.md), [`specs/deployment-spec.md`](specs/deployment-spec.md) §11) | One code path keeps the hosted and the self-hosted product from drifting |
| P15 | **The kit on every route, with at most 64 KB of inlined CSS on public ones.** A page's stylesheet is inlined when it fits 64 KB; the server and the CI gate (`tools/check-css-budget.mjs`) share one decision function. Ever Now's own limit is 32 KB | One kit, no second stylesheet to maintain |
| P16 | **The operations engines are Ever Ops's own**: the gate-mode engine (§5, [`specs/security-spec.md`](specs/security-spec.md) §6.6), the operator slot scheduler, the usage reporter, the payout statements and the retention job with export-before-destroy. §13 and §14 say which of them have code | They make Ever Ops the operations master; none of them is commerce |

## 13. Repository tree and crate tiers

A crate's tier comes from its path. A crate never depends on a higher tier, a plugin never depends on another plugin, and
there is no cycle; `tools/check-crate-tiers.mjs` fails the build otherwise (and for a workspace member outside this tree).

```
Cargo.toml                     the workspace
# ── T0 core
crates/core                    errors, principal, ids, Money / Currency (USD, MIN), environment config, roles
crates/test-utils              throwaway Postgres databases, fixed clock
# ── T1 contracts
crates/plugin-api              the plugin model: manifest, capabilities, feature flags
crates/contracts/{notifier,storage,payouts,platform,connector,evernow}
                               the seam of each integration; `platform` is Ever One, `evernow` the seller workspace
# ── T2 primitives
crates/db                      pools, migrations, tenant transactions, events and the job queue, seeds
crates/auth                    magic link, sessions, API keys, scopes, TOTP, OpenID Connect relying party
crates/realtime                SSE hub
crates/ledger                  double-entry ledger
# ── T3 domain
crates/domain/{providers,identities,catalog,teams,engagements,instances,meter,usage,payouts,gates,scheduler,
               retention,diary,approvals,time-logs,trials,audit,gateway}
# ── T4 host
crates/plugin-host             the plugin registry and the feature flags
# ── T5 plugins
crates/plugins/{notify,mail-resend,storage-s3,storage-fs,payouts-stripe-connect,payouts-fake,webhooks,share,
                platform-ever-one,platform-fake,
                connector-slack,connector-telegram,connector-discord,connector-linear,connector-plane,
                connector-github,connector-email,connector-fake,
                evernow,evernow-fake,catalog-everworks}
# ── T6 bins
crates/api                     the roles `api` (public, client, provider and staff routes, OpenAPI, SSE), `instance`, `hooks`
crates/gateway                 the role `gateway`: the customers' tools, in and out
crates/worker                  the role `worker` (§14)
crates/server                  the binary `ever-ops-server --roles …`
crates/cli                     the binary `ever-ops-admin`: migrate, seed, import a provider's roster, Ever Now commands
crates/integration-tests       cross-crate proofs against a real Postgres
# ── outside the tiers
vendor/ever-one/{platform-api,instance-proto,platform-client,platform-fake}
                               Ever One's platform contract, byte-identical to its release (vendor/ever-one/VENDORED.md)

apps/web                       ops-app.ever.co: customer app, /console, /provider (SolidStart 2)
apps/admin                     ops-admin.ever.co: Ever Ops staff (SolidStart 2)
packages/kit/{ui,tokens,messages,gallery}
                               the component kit, its tokens, the English strings, the dev-only gallery
packages/runtime/serve         the production server of both apps: API proxy, sign-in, CSS inlining, /_errors
packages/runtime/api-client    the typed TypeScript client, written by hand from the OpenAPI document
deploy/docker/{server,web,admin,allinone}
                               the images
deploy/selfhost                compose.yaml, .env.example and the guide for running Ever Ops yourself
deploy/ever-one                how the same image runs as an Ever One app
tools/                         the CI checks (check-*.mjs), preflight.sh, selfhost-smoke.sh, the browser tests (e2e/)
docs/                          this documentation
```

**Crates that hold their place in the tree and have no code yet:** `ledger`, `contracts/storage`,
`domain/{audit,gates,retention,scheduler,trials}` and `plugins/{storage-s3,storage-fs,payouts-stripe-connect,share,
connector-slack,connector-telegram,connector-discord,connector-plane,connector-github,connector-email,
catalog-everworks}`. Three things live elsewhere than their crate's name suggests: the gate modes and their waivers are in
`domain/engagements`, the policy check on an agent's action is in `domain/gateway`, and the ledger's rules are in the
schema ([`data-model-implementation.md`](data-model-implementation.md)).

Not in this repository: the provisioner backends, the agent runtime and the inference gateway (Ever One, `ever-co/one`);
checkout, price lists, fees, refunds and the Gauzy connector (Ever Now); the agents' own code (one repository per agent, in
the provider's GitHub organization, §3).

## 14. The worker: jobs and passes

The full set of jobs the metering and billing design needs is
[`specs/metering-billing-spec.md`](specs/metering-billing-spec.md) §16. This section is what the `worker` role runs today.

**The queue** is the table `ops_job`, claimed with `FOR UPDATE SKIP LOCKED`, so any number of workers share it. A claim
older than 10 minutes is taken over. A failed job is retried after 30 s, doubling each time up to one hour, and raises an
alert from its 12th attempt; a job that can never succeed is parked with its reason. A worker claims only the kinds it
has a handler and a configuration for, so a job of any other kind stays due.

| Job | What it does | Runs when |
|---|---|---|
| `instance.provision` | requests the instance's machine from Ever One and follows it to `ready` (§4.3) | a provisioner is configured |
| `platform.handle_event` | applies one Ever One event to the instance and its machine | always |
| `engagement.offboard`, `engagement.offboard_mail` | opens the offboarding record of an ended engagement; sends the closing e-mail ([`specs/offboarding-spec.md`](specs/offboarding-spec.md)) | always |
| `ever_now.handle_event`, `ever_now.send_activation` | applies one Ever Now delivery; mails the buyer's activation link | Ever Now is configured |
| `catalog.sync_ever_now` | pushes a profile's operational facts to Ever Now ("List on Ever Now") | `EVER_OPS_EVER_NOW_PUSH` is on |
| `webhook.fan_out`, `webhook.deliver` | one outbound webhook delivery per subscribed endpoint; deliveries have a lane of their own | the connectors key is configured |

| Pass | Every |
|---|---|
| purge provider applications nobody confirmed | hour |
| drop the gateway's raw deliveries and connect states past their lifetime | 5 min |
| move open offboarding records on | 5 min |
| pull Ever One's event streams from the stored cursor | 30 s (`EVER_OPS_EVER_ONE_EVENTS_PULL_SECS`) |
| replay Ever Now's events from the stored cursor | 5 min (`EVER_OPS_EVER_NOW_CATCH_UP_SECS`) |
| read the linked Ever Now listings back into the mirror | hour (`EVER_OPS_EVER_NOW_READ_BACK_SECS`) |
| queue a push for every live Ever Now link | 15 min, with `EVER_OPS_EVER_NOW_PUSH` on |

Not built yet: folding meter events into billable minutes, team rollups, usage reports to Ever Now, operator slots, payout
statements and transfers, the daily report draft, and stopping or starting a machine when an engagement is paused or
resumed (the jobs `instance.stop` and `instance.start` are queued and wait for a handler).
