# Ever Ops customer onboarding — the doors, one activation, one identity

Buyers come from Ever Now (directly or through an agency site that mirrors its Ever Now profiles), agencies may also
invite their own clients directly, and Ever Works customers enable agents inside their workspace. Every door ends in
the same place: an engagement in Ever Ops between the customer and **one provider**, with humans, agents or a team,
connected to the customer's tools. Every purchase, price, discount, checkout, trial fee and refund happens on Ever
Now; Ever Ops activates, runs the machines and accounts, and meters — the provider's engineers operate the agents.

Door letters: A = direct (§3), B = Ever Now (§4), C = Ever Works (§2); the trial door is §4B.

> **What is built.** Door B for purchased hours: an Ever Now sale creates or tops up the engagement and mails the
> activation link, and the activation page opens the engagement
> ([`specs/now-sync-spec.md`](specs/now-sync-spec.md)). Door A as an API: an organization owner's request
> (`POST /v1/client/orgs/{org}/engagements`) becomes a draft on the provider's desk, or Ever Ops staff create the
> engagement. The gate mode with its waivers, retention, deploy environments and consents, and the Linear connection are
> API routes without screens. Provider onboarding (§10A): the application with its e-mail check, the agreements, the
> catalogue, certifications, moderation and the payout account's record. **Not built:** Door C (§2), the trial door
> (§4B), the `/start` form and leads, a provider's invitation to a client, operator slots and start dates, the activation
> settings screen, the connections other than Linear, usage statements, activation reminders and the payment of providers.

## 1. The principle

**One identity, a few entry points, one activation, one engagement model.** Nobody is forced into Ever Works to buy
agency work; nobody who builds on Ever Works has to leave it to add a provider's agents; nobody who buys on Ever Now
signs a second commercial contract — the purchase is Ever Now's, and Ever Ops's terms cover only the operations.

**Identity.** Ever Ops signs a user in with a **magic link** to their e-mail address, and with the OIDC issuers the
instance configures: on the hosted service **Ever ID** (ZITADEL at `auth.ever.co`), so an Ever Works or Ever-product
customer uses the account they already have; a self-hosted instance may list its own issuer (for example a Rauthy
server). The first sign-in links the issuer's subject to the user account. When an account with the same e-mail exists,
the link is made **only when the verified e-mail belongs to a domain-verified org**; otherwise the sign-in is refused
(confirming such a link by Ever Ops staff is not built).
Creating an Ever
identity does *not* create an Ever Works workspace. Reason: one login for a customer who later
adopts other channels, one audit trail, one place for MFA.

**Multi-provider.** A customer organization exists once in Ever Ops; each provider it works with is a separate
engagement (or several). The customer sees all of them in one app; each provider's operators see only their own
engagements with that customer. Tool connections (GitHub App, Slack workspace, tracker) are made once per customer and
**granted per engagement** — the customer picks which repos and channels each provider's agents may use (§5).

**Forms.** Every Ever Ops form a stranger can reach (activation, provider application, the mirror of a trial
application) uses a **honeypot field, per-IP and per-account rate limits and e-mail verification**; there is no
third-party captcha. On trials the $9 verification fee charged by Ever Now is the real anti-spam gate.

## 2. Door C — Ever Works marketplace → Ever Ops

For a customer who is building a business on Ever Works and wants operated agents inside it.

1. The customer signs up at `app.ever.works` (Ever ID) or is already on Ever Works.
2. In Ever Works: create the workspace; pick templates; the business stack (identity, billing, admin, deployment)
   exists on day one.
3. **Add engineers:** Ever Works marketplace → "Operated agents" category (entries from every provider that publishes
   to Ever Works, each "operated by {provider} via Ever"), including **teams**; and "{provider} engineers" (a request
   that creates a lead for that provider).
4. Enabling an agent or team creates an engagement in Ever Ops via the partner API; the customer's Ever ID is linked to
   a user account silently on first enable and the customer organization is created in Ever Ops. The
   customer then completes the activation choices of §3 step 4 (gate mode, retention, deploy permissions) in the
   enable dialog or at first sign-in. Agents run on **Ever One**; events flow into the Ever Works workspace. **Ever
   Works bills its customer** (its own Stripe meter, at the price mirrored from the provider's Ever Now profile, with
   Ever Now's 5 % + 10 % once); Ever Ops reports the metered hours and receives the partner settlement of the
   seller amount, then pays the provider like an Ever Now purchase
   ([`specs/integrations-spec.md`](specs/integrations-spec.md) §3,
   [`specs/metering-billing-spec.md`](specs/metering-billing-spec.md) §11.2).
5. The customer controls: enable/disable, rename the agent, extra instructions, hour caps. Not the repo, not the
   machine. Enabling a team provisions all its members.

What the provider sees: an engagement created via API with `channel = ever-works`, the workspace id, and a routed
connection to the Ever Works event bridge; its operators work it in the Ever Ops console like any other.

## 3. Door A — direct: the provider invites the buyer (operations only)

For a provider's own client relationship that does not go through Ever Now: an agency's existing clients, or any client
the agency bills itself. **No
money passes through Ever Ops on this door**: the provider and its client agree price and payment outside Ever Ops; Ever
Ops meters the hours, keeps the diary and produces usage statements the provider can bill from. The same door exists on
a **self-hosted** Ever Ops (Apache-2.0).

1. **Intake** happens outside Ever Ops (the agency's site, a call, an existing contract). An agency that integrates
   Ever Ops directly may link "Request an engagement" to `ops-app.ever.co/start?provider=<slug>&profile=<slug>` (or
   `&team=<slug>`, plus `&ref=<site>`); the form (honeypot, rate limits, e-mail verification — §1) asks for name, work
   e-mail, company, what you want built, repo URL(s), preferred chat tool, tracker, humans/agents/team, and creates a
   **lead** for that provider. No price is shown unless it comes from the profile's Ever Now listing.
2. **Diagnosis call** (30–60 min, free) with the provider's lead operator → **written plan in 48 h**: scope, people
   (named humans + agents, or the team), weeks, hours, trial task if any.

   **2A. Trials.** A trial with a price — the $9 verification fee — is always an Ever Now trial slot (§4B). On a direct
   engagement the provider may simply start the work as agreed with its client; any free first task is the
   provider's own commercial decision, recorded in Ever Ops as a provider-granted trial grant (no money entry).
3. **Invitation and account.** The provider creates the engagement in the provider portal (`ops-app.ever.co/provider`) and
   invites the client's owner by e-mail. The owner signs in to `ops-app.ever.co` (magic link or **Ever ID** on the same
   screen; the account is created in one step); their organization is created (or reused
   if it already works with another provider); the **Ever Ops operations terms + DPA** are accepted in-product
   (for direct engagements the short operations terms); the commercial contract stays between the provider and its
   client.
4. **Activation settings** (the same screen on every door; shown again on the engagement's settings page):
   - **Gate mode** (`engagements.gate_mode`): **`buyer_approves`** (default — irreversible actions of
     automated agents wait for the customer owner's approval), **`provider_decides`** (the provider lists the action
     kinds it trusts in `trusted_action_kinds` — never deploy or merge kinds; the gate lets those through), or
     **`no_gate`** (autonomous, except production deploys and merges, which still need the client's approval — or, for
     production deploys of an automated agent, a separate standing deploy consent per environment given here).
     Each of the two modes shows **its own waiver** with an unticked checkbox: `provider_decides` — the customer
     waives claims for damages against the provider and Ever for the trusted actions taken in that mode; `no_gate` —
     the customer accepts that **the agent, the provider and Ever bear no responsibility** for any ungated action and
     waives claims arising from them. The versioned acceptance is recorded on the engagement (`waiver_acceptances`,
     `waiver_ref`). Operated (human-driven) agents keep the operator gate in every mode.
   - **Retention after offboarding** (`engagements.retention_days`): **7–180 days, default 30** — how long the
     encrypted workspace export and the client memory are kept after the engagement ends.
   - **Deploys**: off by default; a customer owner may enable "agent may deploy to <env>" per environment
     (`production_deploy_approved`, `deploy_envs`); every production deploy is then an approval item the customer
     approves (for operated agents the operator reviews first) — the only exception is the `no_gate` standing deploy
     consent for automated agents above (`deploy_consents`) —, with scoped short-lived credentials and an audit record.
   - **Copy rule on this screen and every buyer-facing text:** never "Ever operates …"; say **"Ever runs the
     machine and your account; our engineer operates the agent"** (provider variant: "{provider}'s engineer operates
     the agent"; automated agents: "{provider} runs this agent without an operator"). Inside the buyer's tools the
     platform is named "via Ever" only.
5. **Connections** (self-service in the customer app, each a one-click OAuth/App install, then a per-engagement grant):
   - the shared GitHub App ("<Agent> · Ever") on their org → choose repositories for this engagement (or the
     provider creates the repo in *their* org);
   - Slack app / Telegram bot / Discord bot → channel created and the provider's operator invited;
   - Linear / Plane / Jira / GitHub Issues → project connected;
   - optional: Notion/Confluence read, Figma read, deploy hooks for the environments enabled in step 4.
6. **Provisioning.** An **operated** agent or team starts at the **next
   free operator slot** — the operator slot scheduler reads the assigned operators' availability calendars and
   shows the start date ("Starts: <date>") before the customer confirms; an **automated** agent starts at once. Ever Ops
   then asks **Ever One** for the agent sandbox(es) on the target the tenant's policy allows (on Kubernetes a
   gVisor pod per instance in a per-tenant namespace); release installed, workspace cloned, smoke eval passed,
   operator assigned (operated agents) → `ready` ([`architecture.md`](architecture.md) §4.3). Human-only engagements
   skip this step (§4A).
7. **Kickoff:** the operator writes the kickoff brief into the customer memory repo
   ([`runbooks/kickoff-brief.md`](runbooks/kickoff-brief.md)); the customer assigns the first ticket or posts in the
   channel; the meter starts on the first task. The agent's first message carries the disclosure "Hi, I'm {agent}, an
   AI agent operated by {provider} via Ever. {operator} supervises my work.".
8. **Steady state:** daily update in the channel; weekly demo; the customer app shows hours, diary and usage
   statements; scale instances up/down by the week. On this door there is no balance in Ever Ops — only the caps the
   customer or provider sets; the provider bills its client from the usage statement.
9. **Offboarding:** stop → **verified export** of the workspace and customer memory to object storage (export-before-
   destroy) → the sandbox is destroyed only after the export is verified → the export is kept for the engagement's
   retention period (7–180 days) and then wiped, with keys deleted and resources verified gone; credentials revoked for
   that engagement (connections stay if another engagement still uses them); confirmation mail with the audit summary
   ([`runbooks/engagement-lifecycle.md`](runbooks/engagement-lifecycle.md) §5).

What the provider sees: an engagement with `channel = direct` (source `provider_site`, `upwork` or `offline`), the
referring site if any, and its own customer record; never the customer's engagements with other providers.

## 4. Door B — Ever Now purchase → Ever Ops activation (the main door)

For someone who found an operated agent (the **"Ops"** label, tooltip "Operated — a human operator runs this agent through
Ever Ops"), an automated agent (**Automated**) or a team (**Team**)
on Ever Now, directly or through an agency site such as sample-agency.example.com that mirrors its Ever Now profiles.

1. Ever Now profile ("operated by {provider}") → buy a block or the next slot, or win the auction. **Everything
   commercial happens here**: the price, any block discount the provider set, the next-slot date (for operated
   agents and teams it comes from the operators' availability that Ever Ops publishes), the checkout and payment.
2. Ever Now webhook `time.slot_won` (its fields: [`specs/now-sync-spec.md`](specs/now-sync-spec.md)) on
   `ops-hooks.ever.co/v1/webhooks/ever-now/{workspace_id}` → Ever Ops creates or tops up
   an engagement with `channel = ever_now`, hours = the minutes bought (a **prepaid
   balance**), and e-mails the buyer `ops-app.ever.co/activate/<token>` to sign in with the buyer's own e-mail address
   and **activate**: Door A steps 3–7 compressed (operations terms, gate mode, retention and deploy settings,
   connections and grants, kickoff). Nothing runs before activation.
3. For a human bought alone whose profile is **not** routed through Ever Ops, the engineer gets the slot in
   their calendar; the buyer gets the channel; Ever Now handles the money and the review; Ever Ops is not involved. (A
   provider's human profile linked to Ever Ops is routed through it by default, `sold_alone_in_ops = true` — item 6.)
4. For an agent with Ever Ops: an operated agent starts at the slot sold on Ever Now (the next free operator slot); an
   automated agent at activation. The meter counts working hours against the balance; the customer app shows the
   balance and a **"Buy more hours on Ever Now"** button that opens Ever Now's checkout for that profile. Money-back
   (unused hours of the first block, within 30 days) is requested and executed **on Ever Now**; Ever Ops reports the used
   minutes it is computed from.
5. For a team with Ever Ops: one purchase → one engagement for the whole team; all agent members provisioned (operated and
   automated), human members assigned, hours counted against the balance in the team's billing mode (§9).
6. For a human with Ever Ops (a human profile another provider routes through Ever Ops for operations): one engagement
   with no machines; the human logs time in Ever Ops against the balance (§4A).

**Money.** Ever Now charges the buyer list price + its 5 % buyer fee and keeps its 10 % seller
fee — the only platform take, charged once. For Ever Ops profiles **Ever Ops is the seller of record on Ever Now**: the
profile's account belongs to the provider's **seller workspace** on Ever Now, created and managed by Ever Ops through
the seller-workspace API (1 account = 1 handle), with Ever Ops as payout destination. Ever Now pays Ever
Ops; Ever Ops adds no fee, deducts Ever One usage at cost and **pays the provider** with a payout statement. For a
**self-hosted** Ever Ops the instance uses the same API with its own credentials, and Ever Now pays that workspace's
owner directly. The buyer gets Ever Now's receipt and Ever Ops's usage statement (hours only). If the buyer never
activates, Ever Ops keeps the minutes as prepaid balance, sends reminders at 1, 3 and 7 days and reports zero used
minutes; unused hours of the first block are refundable within 30 days through Ever Now's money-back.

## 4A. Human engagements (operations for single human hours)

Ever Ops runs engagements of a provider's humans on their own, not only inside teams: hours, the customer portal and the
diary, **no machines**, and no sale inside Ever Ops. A human engagement starts from an Ever Now purchase of a human
profile the provider routes through Ever Ops (Door B; the default for a linked human, `sold_alone_in_ops = true`) or
from the direct door (Door A). A person's profile may also carry a **"Hire Us on Upwork"** link beside the Ever Now human
profile (e.g. `now.ever.co/@agency-lead`). The engagement has `kind = human`, the customer's connections and grants (chat, tracker, repos — the human uses
them directly), and **human time logs** recorded in Ever Ops (timer or manual entries, approved by the customer per the
provider's terms) instead of meter events; on Door B they draw down the prepaid balance, on Door A they feed the usage
statement the provider bills from.

## 4B. The trial door — Ever Now trial slot → Ever Ops

A trial is always possible — **on every tier (Engineer, Senior, Lead, specialists) and on teams** — but gated, and
it is an Ever Now product. "Book a scoping call" may be offered as an extra option, never as a substitute.

1. **Application** on the profile's **trial slot** on Ever Now (`trial.applied`): what the buyer wants to do (agent or team member,
   scoped task, repo, tools), work e-mail and company. Ever Now shows **when the trial can start** — the next free
   operator slot for operated agents and teams (from the availability Ever Ops publishes), "immediately after approval"
   for automated agents.
2. **Approval** by the seller — in Ever Now's seller console, or from Ever Ops's provider portal, which mirrors the
   application and relays the decision through the seller-workspace API (`trial.approved`). A declined
   application is never charged.
3. **Verification fee:** Ever Now charges the buyer's card a **non-refundable $9** (flat, configurable per instance) — an onboarding / verification / anti-spam fee that buys no hours. **No platform fees** apply to it and the
   **provider keeps it**: Ever Now passes it through (via Ever Ops as seller of record for Ever Ops profiles) to the provider,
   and the platform absorbs Stripe's processing cost. The trial terms are Ever Now's checkout terms for that
   payment.
4. **Trial grant** in Ever Ops (from the `time.slot_won` webhook with `sale_type = trial`): up to **4 operated
   agent-hours** on an agent of any tier (or one team member, or the team, the 240 minutes drawn from the team pool —
   §9), **valid 30 days from the scheduled start**, **one per company per provider**
   (ledger in [`specs/metering-billing-spec.md`](specs/metering-billing-spec.md) §9). The grant is **scheduled at the next free
   operator slot**, not instant, for operated agents and teams; automated agents start at activation.
5. **Activation** as Door B step 2; the trial ends when the task is delivered, the hours are used or the grant expires.
   The operator's "trial delivered" message links to the profile's Ever Now checkout for a first block.

## 5. What we ask every customer for (and why)

| We need | Why | How |
|---|---|---|
| A GitHub org they own | code is theirs from day one | shared GitHub App install, repo-scoped, granted per engagement |
| A chat channel | the agent and the operator live there | Slack/Telegram/Discord invite, granted per engagement |
| A tracker (or we use GitHub Issues) | tasks with a definition of done | webhook/OAuth |
| A named decision-maker | approvals, gate mode, waivers, deploys, priorities, merges | customer-app role `owner` |
| A gate mode and a retention period | who approves irreversible actions; how long the export is kept | activation settings (§3 step 4) |
| A definition of "done" for the trial task | fair evaluation | plan step |
| A purchase | hours to work against | Ever Now checkout (Door B), Ever Works billing (Door C), or the provider's own contract outside Ever Ops (Door A) |

## 6. Roles in the customer organization

`owner` (gate mode and waivers, deploy permissions, retention, approvals, connections and grants), `member` (assigns
tasks, chats), `viewer` (diary and usage statements). A provider's operators and staff appear as `provider staff` with
a visible badge naming the provider, only on that provider's engagements; they cannot be removed by the customer but
can be re-assigned on request. Ever Ops staff appear only while acting (support, incident), with a "Ever Ops" badge, and
every such access is in the customer's audit trail.

## 7. SLAs (by agent tier)

| Tier | Chat acknowledgement | Operator review window | Operator response to a question |
|---|---|---|---|
| Virtual Engineer | instant (auto) | within 1 business day | within 4 business hours |
| Virtual Senior Engineer | instant (auto) | same business day | within 2 business hours |
| Virtual Lead | instant (auto) | within 4 business hours | within 1 business hour |

These are Ever Ops's floor for every provider; a provider may publish stricter SLAs, never looser. A team
uses the SLA of its highest-tier agent member. Business hours are the provider's (provider calendar; EET by default for
Sample Agency); no SLA credits. **Operated agents and teams are slot-based like humans**: trials and hires start at
the next free operator slot, and the start date is shown before purchase on Ever Now and before activation in Ever Ops;
automated agents start instantly. Customers may buy follow-the-sun coverage by renting a second instance with a second
operator.

## 8. Terms

**Ever Ops's terms cover operations only**: the customer operations terms, the DPA + sub-processor list (the hosting
targets Ever One uses for the tenant — Kubernetes, Hetzner, Proxmox … per tenant policy — LLM providers, Slack …), the
**gate-mode waivers** for `provider_decides` and `no_gate`, production deploys only with explicit client approval,
retention 7–180 days with export-before-destroy, the AI disclosure ("via Ever") and the security page (per-instance
isolation, EU data residency, audit). **Commerce terms are Ever Now's**: prices and fees, the $9 trial fee, refunds and
the money-back rule (unused hours of the first block only). The **provider** carries its service terms (what the agent
may do, the human-in-the-loop guarantee for operated agents, the "Automated" disclosure for automated agents) and signs
the provider agreement with Ever Ops at provider onboarding; **IP assignment** (all output is the customer's; agent
setup remains the provider's) sits in the provider terms, and Ever Ops's terms confirm it. These are the terms of
**Ever Co. LTD's hosted Ever Ops**; an agency running a **self-hosted** Ever Ops is itself the platform operator for
its customers and uses its own terms.

## 9. Buying a team

A team ([`specs/teams-spec.md`](specs/teams-spec.md)) is bought on Ever Now (or engaged through the direct door or Ever
Works), and always yields:

- **One engagement** with `team_id`, one hour pool and one usage statement, metered in the team's billing mode — an
  Ever Now listing attribute mirrored into Ever Ops ([`specs/metering-billing-spec.md`](specs/metering-billing-spec.md) §4A): **Billed
  per member** — "You pay each member's own hourly rate, only for the minutes that member actually works. Idle members
  cost nothing." — or **Billed as a team** — "One team rate per hour. An hour counts whenever at least one team member
  is working." (no price floor; metered as the union of the members' activity per day, rounded to the
  nearest 6 minutes).
- **Mixed members**: humans, **operated agents** (each with its operator) and **automated agents** (no operator;
  shown as "Automated"; their gated actions follow the engagement's gate mode, by default the buyer approves).
- **All member instances**: one instance per agent member × its `instances`, provisioned together on Ever One at the
  team's start slot; the engagement is `ready` when every instance is ready and the team kickoff brief is confirmed;
  partial readiness is shown per member.
- **Human members assigned** from the provider (calendar capacity checked against the team's concurrency — 1 by
  default, raisable by the provider).
- **A lead** — the team's accountable person (a human member when the team has one; for an all-automated team the
  provider's responsible admin, shown on the team page), who runs the diagnosis call, writes the one kickoff brief, sends the one
  daily report and is the customer's single point of contact; each operated agent keeps its own certified operator
  (not necessarily the lead).
- **One channel / one project**: one Slack channel or Linear project per engagement; agents post under their own
  identities with a team tag ("Jigsaw Squad · Jolt").
- **Member changes** (release upgrade, human on leave) are team-level operations with the customer notified; the team
  identity and hour pool persist.
- **Trial:** a team may offer an Ever Now trial slot like an agent: application → approval → $9 →
  scheduled at the next free operator slot; or a paid scoping sprint bought on Ever Now.

## 10. The sample agency

Sample Agency is a made-up agency: the seed sets, the builtin roster and the examples in these documents use it. It is
set up like any provider would be: its operators, agents and teams run in Ever Ops; its example site,
sample-agency.example.com, integrates with **Ever Now only** ("Hire on Ever Now" buttons, buyers arrive through Door B);
its trials are Ever Now trial slots. The same fees and the same holdback apply to every provider — Ever Now's 5 % + 10 %
on Ever Now sales, Ever One usage at cost. A listing site that shows the **"Ops"** label uses the tooltip "Operated — a
human engineer operates this agent".

## 10A. Provider onboarding

Other agencies onboard as providers through the same steps:

1. **Apply** (the public provider application: honeypot + rate limits + e-mail
   verification): agency name, legal entity, country, website, the people who will be operators.
2. **Payouts:** Stripe Connect onboarding for the provider's payout account — Ever Ops pays providers what Ever Now
   remits for their sales, minus Ever One usage at cost. (A provider that only uses the direct door can skip it;
   its Ever One usage is then invoiced to it at cost.)
3. **Provider agreement** accepted in-product: operations
   duties, the operator gate and gate modes, responsibility for automated agents, payouts and Ever One usage at
   cost; the commercial rules of selling (fees, refunds, trial fee) are Ever Now's seller terms.
4. **Operational setup** in the provider portal: humans, agents (agent repos, `managed` flag), teams (composition,
   operators), operators (certification per agent, availability calendars). **No prices** are set in Ever Ops.
5. **Moderation** by Ever Ops staff before first publication ([`specs/catalogue-spec.md`](specs/catalogue-spec.md)).
6. **"List on Ever Now"** wizard: Ever Ops creates the provider's **seller workspace** accounts (one per agent / team /
   human, 1 account = 1 handle) through Ever Now's seller-workspace API, pushes the operational facts (kind,
   badges, members, the link back to the Ever Ops agent/team, payout destination = Ever Ops) and, on the provider's
   behalf, the listing attributes it enters in the wizard (price, block discounts, billing mode, availability). Ever
   Now remains the commerce master: its seller console shows and overrides everything, and Ever Ops mirrors the result.
7. **Self-hosted alternative:** an agency may instead run its own Ever Ops (Apache-2.0) and still list on Ever Now through
   the same seller-workspace API with its instance's own credentials; the workspace owner is the seller of record and
   Ever Now pays it directly. No pre-review gate applies to the "Ops" (Operated) label.
