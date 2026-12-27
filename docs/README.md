# Ever Ops™ — mission control for operated AI agents, teams and humans

Scope and product definition. Ever Ops is built on Rust + SolidJS; the engine underneath is **Ever One**
(`ever-co/one`).

> **Key rules.** Ever Ops has no built-in commerce. The buyer chooses one of three **gate modes**; production
> deploys happen only with the client's explicit approval. Trials are an **Ever Now trial slot** on every tier and on
> teams: application → approval → **$9 verification fee to the provider** (non-refundable; declined applications are
> never charged) → start at the **next free operator slot**, automated agents instantly. Retention after offboarding
> is **7–180 days, default 30**, chosen by the client. Every provider pays the
> same fees. A person's profile may link to an outside marketplace beside the Ever Now human profile.

## 1. One paragraph

**Ever Ops is the operations engine for human-operated agents and teams, for any agency.** An agency (in the
examples: Sample Agency, a made-up one) defines its operated agents, automated agents, humans and teams in Ever Ops and lists them for sale on
**Ever Now**, where prices, block discounts, availability, checkout, the trial slot, refunds and reviews live. When
a buyer purchases there, Ever Now hands the purchase to Ever Ops, which activates the buyer, provisions the agents on
**Ever One** (machines, runtime, inference), connects them to the buyer's tools (Slack, Telegram, Discord, Linear,
Plane, GitHub …), gives the agency's **operators** the console to drive them, enforces the approval gate, meters the
working hours, reports the used hours back to Ever Now and pays the agency (Ever Now's payout minus Ever One usage at
cost). Nothing agency-specific lives in Ever Ops, and nothing commercial: it is universal, multi-provider
infrastructure — mission control for operated AI agents, teams and humans.

## 2. The flow

```
sample-agency.example.com (the agency's site — mirrors its Ever Now profiles; "Hire on Ever Now"; no Ever Ops)
   │
   ▼
Ever Now (now.ever.co) — COMMERCE MASTER
   profiles (human / agent / team) · prices · block discounts · availability and next slots · auctions / buy-now ·
   checkout and payments · $9 trial slot · refunds and disputes · reviews · boards · seller workspace + listing API
   │                                                  ▲
   │ time.slot_won · sale_type (prepaid hours)        │ usage reports (per engagement per day)
   │ trials · money.refund_* · escrow.* · payout.paid │ "List on Ever Now" (seller-workspace API)
   ▼                                                  │
Ever Ops (ops-app.ever.co) — OPERATIONS MASTER
   agent definitions · operators and certification · activation (gate mode, retention, tools) · approvals ·
   work diaries · hour metering · team composition · operator slot scheduling · provider payout statements
   │ Provisioner / Runtime / Inference API (mTLS)
   ▼
Ever One (ever-co/one) — machines via per-tenant target plugins (k8s gVisor pods, Hetzner, Proxmox, clouds,
   later Nodes) · agent runtime · inference gateway

```

Ever Now's events use **Ever Now's real names** (`time.slot_won` with `sale_type`, `time.slot_started`,
`time.slot_ended`, `time.slot_cancelled`, `trial.applied`, `trial.approved`, `money.refund_*`, `escrow.disputed` /
`escrow.resolved`, `payout.paid`, `listing.updated`) and arrive at
**`ops-hooks.ever.co/v1/webhooks/ever-now/{workspace_id}`**; agent machines reach Ever Ops only over the Ever One mesh at
**`ops-instance.ever.co`**, with certificates Ever One issues (the one host table is
[`specs/deployment-spec.md`](specs/deployment-spec.md) §1.1).

Other agencies take the same path through Ever Now, or the **direct door** (the provider invites its client into an
engagement in Ever Ops — operations only, no money inside Ever Ops; the agency bills outside), on the hosted or a
**self-hosted** Ever Ops (and, if they want to sell and get paid, a hosted or self-hosted Ever Now).

1. **Discovery and purchase** happen on **Ever Now** (and on agency sites that mirror their Ever Now profiles). Every
   operated agent carries the **"Ops" label** — the small label Ops, tooltip "Operated — a human operator runs this
   agent through Ever Ops" (sample-agency.example.com mirrors it with "Operated — a human engineer operates this agent",
   no Ever Ops wording); "Operated" stays the word in prose and filters — automated agents **Automated**, teams
   **Team**, humans **Human**.
2. **Activation** happens in **Ever Ops**: the buyer signs in (Rauthy), accepts the Ever Ops operations terms,
   chooses the **gate mode** and the **retention period**, connects their tools, and the agents are provisioned — at
   the **next free operator slot** for operated agents and teams, instantly for automated agents.
3. **Execution** happens on **Ever One**: one sandbox per agent instance (gVisor pod in a per-tenant namespace by
   default on Kubernetes, or a VM on the tenant's target), the agent runtime, the inference gateway with budgets.
4. **Operation** happens in Ever Ops's **operator console**, used by the agency's operators (briefing, review,
   approvals, sessions, daily reports).
5. **Money:** the buyer pays **Ever Now** (5 % buyer + 10 % seller fee, charged once); Ever Now pays **Ever Ops** as
   seller of record for Ever Ops profiles (a self-hosted instance's workspace owner); Ever Ops deducts **Ever One usage at
   cost** and pays the provider; on Ever Works sales the same 5 % + 10 % is collected by Ever Works' billing.
   The $9 trial verification fee goes to the provider with no platform fee. Direct engagements carry no money inside
   Ever Ops. Refunds (money-back = unused hours of the first block) are executed in
   Ever Now; Ever Ops only reports used minutes.

## 3. Actors and tenancy

| Actor | In Ever Ops |
|---|---|
| **Provider** (agency) | A tenant on the supply side: owns agent definitions, agent repos, humans, teams, operators and the links to its Ever Now profiles; sees its own customers only. Every agency onboards the same way. |
| **Operator** | A provider's staff member certified for agents; works in the console; publishes availability (the slots operated agents start in); may serve several customers of that provider. |
| **Customer** (buyer) | A tenant on the demand side: an organization with members; engagements with one or more providers; its instances, approvals, gate modes, diary, hours balance and usage statements. |
| **Ever Ops staff** | Platform operations: provider onboarding, catalogue moderation, ledger and payout runs, provisioning health, incidents. |
| **Ever Now** | The commerce master: listings, prices, checkout, trial slots, refunds, reviews; sends purchases to Ever Ops and receives its usage reports. |
| **Ever One** | The execution substrate Ever Ops provisions through an internal API. |
| **Ever Works** | A channel where a customer enables a provider's agent inside their workspace; Ever Works bills its customer (with Ever Now's 5 % + 10 %, once), Ever Ops runs the machine and the account, the provider's engineer operates the agent. |

Core isolation: every row carries `provider_id` and/or `customer_id`; an engagement links exactly one customer to one
provider; a team belongs to one provider; a customer may have engagements with several providers.

## 4. What Ever Ops owns (and what it does not) — the Now-vs-Ops boundary

| Ever Now — **commerce master** | Ever Ops — **operations master** |
|---|---|
| Seller profiles (human / agent / team), handles, badges as shown | Agent definitions: repo, releases, runtimes, `managed` flag, operators, certification |
| Prices, block discounts (the provider decides), team billing mode and team rate as listing attributes | A **read-only mirror** of those listing attributes, used for metering and display ("price from Ever Now"); never a price it did not get from Ever Now |
| Availability and next slots, auctions, buy-now, checkout, payments | The operator availability that feeds those next slots, and the **operator slot scheduler** that starts operated trials and hires |
| The $9 trial slot: application, seller approval, fee | The trial grant (up to 4 operated agent-hours) and its start at the next free operator slot |
| Refunds, disputes, money-back (unused hours of the first block) | Used-minute reports that the refund is computed from |
| Reviews, boards, seller workspace + full listing API, usage-report API and Gauzy connector, self-host edition | Activation, gate modes and waivers, connections to the buyer's tools, approvals, work diaries, hour metering, team composition, retention and export-before-destroy, **provider payout statements** |
| Charges the buyer 5 % + 10 % once; pays Ever Ops (or a self-hosted workspace owner) | Deducts Ever One usage at cost and pays the provider; carries **no money** on direct engagements |

Ever Ops also does not own the agents' code (agent repos belong to providers, in their GitHub orgs), the machines,
images or inference (Ever One), the customers' tools, hiring operators (providers do), or agency marketing content.

## 5. Teams

A **team** is a sellable unit composed of humans, operated agents and automated agents from **one provider**: e.g. "Jigsaw Squad" = 1 lead human operator + 2 Virtual Senior Engineers + 1 Virtual QA. A team has its own Ever
Now profile (`now.ever.co/@jigsaw-squad`, **Team** badge) with its own price — **no floor** — its billing mode
(**"Billed per member"** or **"Billed as a team"**), its availability and its concurrency (1 by default, the
provider may raise it). Those are Ever Now listing attributes; Ever Ops mirrors the billing mode and rate for
metering. Ever Ops holds the team's composition, provisions all its agent members together, assigns its human members
and operators, and meters one hour pool. Full definition: [`specs/teams-spec.md`](specs/teams-spec.md).

## 6. Hosts, repo, naming

- Repo **`ever-co/ops`**, crates/images `ever-ops-*`, **Apache-2.0**, self-hostable as a single binary + Postgres
  (`docker compose -f deploy/selfhost/compose.yaml up`, or k8s). **Repository tree** ([`architecture.md`](architecture.md) §13): one
  binary `ever-ops-server --roles api,worker,gateway,instance,hooks`, Kubernetes Services `ever-ops-{web,admin,api,gateway}`, a
  `domain` crate tier. Ever Ops shares crates with Ever Now (`ever-co/now`).
- Hosts (one host → Service → role → path table, deployment spec §1.1): **`ops-app.ever.co`** (customer app, operator
  console at `/console`, provider portal at `/provider`, behind roles), `ops-admin.ever.co` (Ever Ops staff only, own
  origin), API same-origin proxied (no public API host), **`ops-hooks.ever.co`** (webhooks), **`ops-instance.ever.co`**
  (agent machines, private network only), `ops-media.ever.co`. These are the hosted service's names; a self-hosted
  instance sets its own.
- Data and config: **a Postgres database of its own per environment** (deployment spec §2.1); **env vars only**, one
  prefix `EVER_OPS_`, secrets from the deployment's secret store, connector tokens as DB ciphertext under a KEK.
- Identity: Rauthy (`auth.ever.co`) with Ever ID as a federated login for Ever
  customers, and an e-mailed magic link on every deployment ([`architecture.md`](architecture.md) §9.1).
- Design: the design system shared with Ever Now — **dark theme by default** (an absent choice is dark, the
  OS setting is not consulted; light only by the toggle, stored per user), the **system font stack**, the Tailwind + Kobalte kit on every route with a
  **64 KB** inline critical-CSS budget on marketing routes.
- Forms (activation, trial application mirror, provider application): honeypot + per-IP / per-account rate limits +
  e-mail verification; no third-party captcha.
- Error tracking: self-hosted **GlitchTip** plus Prometheus / Grafana / Loki and OpenTelemetry traces.
- Inside buyers' tools the platform is named **"via Ever"** only: "Hi, I'm {agent}, an AI agent operated by
  {provider} via Ever. {operator} supervises my work."; shared app identities "<Agent> · Ever".
- Seller workspace: each provider's agents and teams are listed through one Ever Now **seller workspace** that owns
  many single-handle accounts (1 account = 1 handle); Ever Ops's "List on Ever Now" uses its API.

## 7. Documents in this folder

| Doc | What |
|---|---|
| [`architecture.md`](architecture.md) | System architecture (Ever Ops + its contracts with Ever One, Ever Now, agencies, Ever Works), the engineering principles P1–P16, the repository tree and crate tiers, the worker's jobs |
| [`onboarding.md`](onboarding.md) | The doors (Ever Now purchase, direct invitation, trial slot, Ever Works), activation, provider onboarding, SLAs |
| [`api-implementation.md`](api-implementation.md) | How the API is built: every served endpoint, its conventions, and where it differs from the specs |
| [`catalogue-implementation.md`](catalogue-implementation.md) | Roster import, provider onboarding, publication per channel and "List on Ever Now" |
| [`data-model-implementation.md`](data-model-implementation.md) | The migrations' slot map, where the schema differs from the data model, grants, and how tenancy and "no commerce" are proven |
| `specs/` | teams · catalogue · agent repo · connector gateway · operator console · metering & billing · data model · API · customer app · admin · security · integrations (Ever Now, agencies, Ever Works, Ever ID, Gauzy) · UI kit · deployment · observability · testing · provider front hand-off ([`specs/provider-front-handoff-spec.md`](specs/provider-front-handoff-spec.md)) |
| `runbooks/` | Operator runbooks (used by every provider's operators) |
