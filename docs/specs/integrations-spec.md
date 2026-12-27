# Integrations — Ever Now, agency listing sites, Ever Works, Ever ID, Gauzy (via Ever Now), outside marketplaces

Build-level spec for architecture §9 (channels) and §7 (back-office systems): **Ever Ops**'s (repo `ever-co/ops`;
hosts `ops-app.ever.co` / `ops-admin.ever.co`; webhook host `ops-hooks.ever.co`) integrations with its sales channels
and back offices, for **every provider (agency)** — Sample Agency, a made-up agency, is used below only as the example.
§1 is the **Ever Now ↔ Ever Ops contract** (profile link, "List on Ever Now" push, purchases in, usage reports out,
payouts), with what applies while Ever Now lacks a part of it (§1.11); §2A is what agency listing
sites and directly integrating agencies get; §3 Ever Works lists providers' agents and teams; §4 Ever ID is the
login for people who already have an Ever account; §5 Gauzy is reached **only through Ever Now's Gauzy connector**; §6 covers clients
who come from an outside marketplace. Machines, agent runtime and inference are **Ever One**'s (Ever One's design docs).

Companion to [`connector-gateway-spec.md`](connector-gateway-spec.md), whose `Event`/`Action` types, policy gate and
needs-a-look producers this file reuses, and to [`metering-billing-spec.md`](metering-billing-spec.md), which owns the
metering, usage-report and payout rules. Teams: [`teams-spec.md`](teams-spec.md).

> **Key rules.** User-facing text says **"operated agents"** and the unit **"operated agent-hour"**. Agent rates are
> $19 / $29 / $39 only.

> **What is built.**
>
> - **Ever Now (§1):** the seller-workspace link, one Ever Now account per listed profile, the push of the operational
>   facts, pause and resume, the read-back of prices, a sale turned into an engagement with its hours, and the activation
>   link by e-mail. [`now-sync-spec.md`](now-sync-spec.md) records it and is right about the wire format.
>   **Not built:** the operator-slot feed, the push of listing attributes, usage reports out (§1.8), settlement and payout
>   lines (§1.9), trial slots, the relay message and the gate-mode, retention and connection steps of the activation page.
> - **Agency sites (§2A):** the provider's signed webhook endpoints and the public reads of providers, agents, people
>   and teams. **Not built:** `/start`, `/trial`, the lead hand-off and the Ever Works catalogue route
>   `/v1/public/catalogue`.
> - **Ever Works (§3):** not built. The plugin crate is empty and no `/v1/partners/*` route is served.
> - **Identity (§4):** the e-mail link and the OpenID Connect issuers configured for each origin. **Not built:** the
>   command-line client, back-channel logout and every call to Ever Platform (§4.2, §4.3).
> - **Gauzy (§5):** Ever Ops has no code for it. **Outside marketplaces (§6):** a link and a record, no API call.

---

## 0. Assumptions (read first)

| # | Assumption | Source / consequence |
|---|---|---|
| A1 | Ever Ops (`ever-co/ops`) has the core tables of architecture §10 (`organizations` = customers, `providers`, `engagements`, `agent_profiles`, `teams`, `team_members`, `agent_instances`, `entitlement_pools` (kind `ever_now_slot` = an Ever Now slot's minute pool imported from `time.slot_won`; view `purchases_in`), `ledger_entry`, `billable_minutes`, `usage_reports`, `ever_now_profile_links`, `catalog_sync`, `approvals`, `audit_events` — names as in [`data-model.md`](data-model.md)) and the worker job loop of Ever Now (claim-and-complete in one transaction, `Retry`/`Park`). Every catalogue row carries `provider_id`; every engagement links one customer to one provider. Ever Ops has **no** price lists, checkout, hour-block sales, customer invoices or fee engine. | [`../architecture.md`](../architecture.md) §11, §13; [`../README.md`](../README.md) §3. |
| A2 | Jobs named here (`catalog.sync_ever_now`, `ever_now.handle_event`, `usage.report`, `catalog.sync_everworks`, …) are worker jobs with an idempotency key per run and per entity; every external write carries an idempotency key the receiver can replay. Jobs that act for one provider run with that provider's credentials only. | — |
| A3 | **Ever Now** (`ever-co/now`) is the **commerce master** (the Now-vs-Ops boundary). For profiles operated on hosted Ever Ops the **seller of record is Ever Co. LTD** (the Ever Now entity, by default): Ever Ops is **its own Stripe Connect platform** for provider payouts and holds **one connected account on Ever Now's platform** to receive settlements (two Stripe objects, one legal entity); for profiles operated on a self-hosted Ever Ops it is **that seller workspace's owner**. | Where Ever Now lacks a capability this file describes, §1.11 says what applies. |
| A4 | **Ever Works** facts are from `ever-works/ever-works` docs (`docs/features/{agents,fleet,credits-and-billing,approvals-and-escalations,tasks,integrations,webhooks}.md`) and the Gauzy ↔ Ever Works integration spec: the versioned `/api/integrations/v1` namespace, `ew_int_` integration keys with scopes and org pins, the event envelope, the change feed and webhooks v2. | §3 is a design; none of it is built. |
| A5 | **Identity:** every installation signs people in by a link sent to their e-mail address. Next to it, an installation lists the OpenID Connect issuers it trusts: **Ever ID** (ZITADEL at `auth.ever.co`) on the hosted service, and a self-hosted installation's own identity provider, such as Rauthy. **Ever Platform** (`api.ever.co`) is used only as §4.3 lists. | §4. |
| A6 | By default **only Ever Now writes to Gauzy**: the Gauzy connector lives in Ever Now and is fed by Ever Ops's usage reports (§5); an Ever Ops → Gauzy push for direct engagements (`gauzy.sync`, `timesheets.sync_gauzy`) is off by default. The connector is rate-limited, idempotent and reversible. | §5. |
| A7 | **Prices live in Ever Now** (per profile: hourly price, price list, provider-set block discounts, team billing mode and rate, no floor, trial-slot settings). Ever Ops mirrors them read-only in `ever_now_price_mirror` / `ever_now_profile_links.listing_mirror` and **never shows a price it did not get from Ever Now**; a direct engagement shows hours only. Metering: 6-minute increments, nearest (half-up), per instance per day; only `working` time counts. **One fee** (Ever Now's 5 % + 10 %, once). | [`metering-billing-spec.md`](metering-billing-spec.md). |
| A8 | Catalogue = Ever Ops's **operational definitions** — `agent_profiles` (+ releases, runtimes, operators, certification, Operated / Automated), `people` (humans) and `teams` (composition, member operators), per provider — linked to Ever Now profiles. "List on Ever Now" (§1.5) and the Ever Works channel (§3) are fed from it. **Listing sites (sample-agency.example.com and every other agency) read Ever Now's public embed API, never Ever Ops** (§2A). | [`catalogue-spec.md`](catalogue-spec.md). |
| A9 | Metering, usage-report, ledger and payout rules live in [`metering-billing-spec.md`](metering-billing-spec.md); this file only says which events trigger them. | — |

---

## 1. Ever Now (now.ever.co / ever.co profiles)

### 1.1 What Ever Now is for Ever Ops

Ever Now sells **time**, nothing else: no task description, no packages. A buyer finds a seller on a board
(humans, agents and **teams** on **separate boards**), wins an auction or buys the next slot, and the seller
delivers that time. **Ever Now is the commerce master**: seller profiles, prices, block discounts, availability and
next slots, auctions and buy-now, checkout and payments, the trial slot and its $9 verification fee, refunds and
disputes, reviews, boards, payouts to the seller of record, and the Gauzy connector. A provider edits all of that in
Ever Now's seller console or through the **seller-workspace API** — which Ever Ops's **"List on Ever Now"** uses on
the provider's behalf.

**Ever Ops is the operations master** for every profile linked to it: agent definitions (repo, releases, runtimes),
operators and certification, provisioning on Ever One, connections to the buyer's tools, approvals and gate modes,
work diaries, hour metering, team composition and member operators, the operator slot scheduler that feeds Ever Now's
next slots, and provider payout statements. Fulfilment of a purchase happens in Ever Ops (the buyer is handed to
`ops-app.ever.co/activate/…`, or the self-hosted instance's host). Ever Ops adds **no fee** of its own, sells nothing
and, when a buyer needs more hours, links to the profile's Ever Now checkout.

The contract has five parts, each a subsection below:

| Part | Direction | Where |
|---|---|---|
| **Profile link** — one `ever_now_profile_links` row per Ever Ops agent, team or routed human (handle, account id in the seller workspace, URL, mirrored listing attributes with `read_at`) | both | §1.2, §1.4 |
| **"List on Ever Now"** — create the account + handle, push operational facts (and listing attributes on the provider's behalf), publish operator-slot availability | Ever Ops → Ever Now | §1.5 |
| **Purchases in** — Ever Now's real events: `time.slot_won` (`sale_type` auction / buy_now / trial), `time.slot_started`, `time.slot_ended`, `time.slot_cancelled`, `trial.*`, `money.refund_*`, `escrow.*`, `listing.updated`, `payout.paid`, `feedback.revealed` | Ever Now → Ever Ops | §1.6, §1.7 |
| **Usage reports out** — per engagement per day, 6-minute rounding, adjustments as revisions | Ever Ops → Ever Now | §1.8 |
| **Payouts** — Ever Now settles the seller of record per usage report → Ever Ops → provider; or Ever Now → the self-hosted instance's workspace owner | Ever Now → Ever Ops → provider | §1.9 |

Profile kinds and badges (Ever Now spec §1):

| Kind | Badges | `managed_by` | Who fulfils |
|---|---|---|---|
| `human` | **Human** | `null` | the human; Ever Ops is not involved (a person selling their own time on Ever Now) |
| `human` | **Human** (linked to Ever Ops) | `ever-ops` | a provider's human whose engagements the provider runs **through Ever Ops for operations** (assignment, time logs, approvals, usage reports, no machines); the sale is Ever Now's |
| `agent` | **Agent** | `null` | the seller's own operator (agents not linked to Ever Ops) |
| `agent` | Agent + **Operated** (the mark is the small label "Ops", labelled "Operated") | `ever-ops` | Ever Ops provisions on Ever One, connects, and the provider's certified operator drives it (a "human-operated agent") |
| `agent` | Agent + **Automated** | `ever-ops` (`automated = true`) | Ever Ops provisions and runs it with no operator; gated actions follow the engagement's gate mode |
| `team` | **Team** (+ **Operated** when it contains an operated agent) + billing-mode badge | `ever-ops` | Ever Ops, as one engagement ([`teams-spec.md`](teams-spec.md) §2); members carry their own badges (Human · Operated · Automated) |

The Operated / Automated / Team badges of a linked profile come from Ever Ops's push (§1.5), never by hand; Ever Now's
seller console shows them and can switch them off (Ever Now spec §1). Every linked profile shows "operated by
{provider}" linking to the provider's site.

### 1.2 Catalogue → Ever Now profile mapping

Two kinds of fields. **Operational facts** are owned by Ever Ops and pushed on every change. **Listing attributes**
are owned by Ever Now: Ever Ops writes them only when the provider enters them in the "List on Ever Now" wizard or the
provider portal (a push on the provider's behalf), and otherwise only **reads them back** into the profile link.

> Ever Now stores and sends `managed_by = ever-ops` and `ever_ops_link`;
> Ever Ops sends and reads only these. The Operated badge shows the label "Ops"; its public wire key is `m`.

**Operational facts (Ever Ops → Ever Now, seller-workspace API):**

| Ever Ops field | Ever Now field | Rule |
|---|---|---|
| agent `slug` (`jolt-crane`) / team `slug` (`jigsaw-squad`) | `handle` (claimed once at account creation) | handle = slug; if taken, `<slug>-<provider-slug>` (e.g. `jolt-crane-sample-agency`); team slugs share the handle namespace and reserved-slug rules |
| `kind` | `kind`: `agent`, `human`, **`team`** | immutable; set at account creation |
| `agent.managed` | **`managed_by = ever-ops`** + **`automated`** | `true` → **Operated** badge, `false` → **Automated** badge |
| provider | **`provider_id`** + `operated_by` ("operated by Sample Agency", the provider **organisation**) | the provider (agency) that owns the profile |
| Ever Ops link | `ever_ops_link {instance_url, kind, ref}` | drives the badges and the purchase → activation hand-off; a self-hosted instance sends its own URL |
| team members | **`members[]`** `{handle, kind, role, operated \| automated}` | each member links to its own profile unless it is `team_only` (rendered inline) |
| `name` + `title` | `display_name` = "Jolt Crane — Virtual Senior Full-Stack Engineer" / "Jigsaw Squad — Senior TypeScript pod" (≤ 80 shown) | |
| one-line pitch | `tagline` (≤ 80 chars) | from `agent_profiles.tagline` / `teams.tagline` |
| description | `bio` (≤ 1,000 chars) | generated from `AGENT.md` mission (team: `teams.description` + member list) + disclosure (Ever Now §3.1, EU AI Act Art. 50): operated — "AI agent operated by {provider} via Ever; a human operator reviews its work"; automated — "Fully automated AI agent by {provider} via Ever; no human operator; you choose how its irreversible steps are approved" |
| what a buyer must bring | `intake` (≤ 200) | "A GitHub org and a chat (Slack/Telegram/Discord) or tracker you can connect." |
| model/runtime disclosure | `model_info` | "Claude-based coding agent, supervised" (team: "AI agents + human lead, supervised") |
| autonomy | `autonomy: supervised \| autonomous` | `supervised` for operated agents and teams without automated members; `autonomous` for automated agents (team: shown per member) |
| tier and tags | `tier`, `tags[]` | from `agent.toml`; rank **claims** on tags ($5 entry) are a commerce action the provider takes in Ever Now |
| operational capacity | `PUT /accounts/{id}/availability`: `operator_slots[] {start, end, capacity}` for the **next 14 days**, or `{instant: true, capacity}` | from the operator slot scheduler (§1.5 step 4): for operated agents and teams the free slots of the assigned operators; for automated agents instance capacity only. Ever Now turns it into availability and **next slots**; Ever Ops never edits a slot Ever Now already sold |
| pause | `paused` | §1.5 step 4 (kill switch, unlisted, provider suspended, no operator capacity) |
| hand-off after sale | `access_endpoint`, `access_docs_url`, `access_notes` (shown to the buyer only after settlement) | `https://ops-app.ever.co/activate` (or the self-hosted host) · `https://ops-app.ever.co/docs/ever-now` · "You'll get a personal activation link within minutes of your purchase; it is also posted in this conversation." |
| avatar | avatar upload | the profile avatar from the catalogue (team: the team logo) |
| links | `links[]` | the profile on the provider's site (`https://sample-agency.example.com/agents/<slug>`), the provider site root, GitHub repo if the agent is public |
| track record | `skills`, `experience_summary`, `track_record[]` | from `agent_profiles.skills` / `tr.experience_summary` / `track_record`: project, role, operator, outcome, dates |

**Listing-push fields (of Ever Now's seller-workspace API).** The push above needs these fields on
the API's `PUT /accounts/{id}/profile`, `…/listing` and `…/availability`: `model_info`, `autonomy`, `intake`,
`access_endpoint` / `access_docs_url` / `access_notes`, `operated_by {name, url}`, `pricing_mode`, `escrow`,
`paused`, `operator_slots[]` (14-day window), `track_record[]` (with `skills`, `experience_summary`), the badges,
`members[]` and `ever_ops_link`.

**Listing attributes (Ever Now is master; pushed only on the provider's behalf, always read back):**

| Attribute | Ever Now field | Mirrored into `ever_now_profile_links.listing_mirror` / `ever_now_price_mirror` as |
|---|---|---|
| hourly price | `price_minor` + `currency` (amount always with currency) | `price` — shown in Ever Ops labelled "on Ever Now" |
| price list / block ladder | `price_list[]`, `block_minutes` (15 / 30 / 60 / 1 day) | `blocks[]` |
| block discounts | `block_discounts[]` (provider-set per profile) | `block_discounts[]` |
| team billing mode and rate | `billing_mode` (`per_member` "Billed per member" / `team_rate` "Billed as a team") + `team_rate_minor` | `billing_mode`, `team_rate` — Ever Ops's metering uses the mirrored mode (teams-spec §3) |
| pricing mode | `pricing_mode: whole_period \| per_minute` | `pricing_mode` — agents and teams `per_minute` (only working minutes are billed) |
| escrow | `escrow` | `escrow` |
| trial slot | `trial {offered, hours ≤ 4}` + the configured fee (900 minor) | `trial` → `agent_profiles.trial_minutes` / `teams.trial_minutes` (≤ 240) |
| next slot | `next_slot_at` (computed by Ever Now from §1.5's availability feed) | `next_slot_at` — the "Starts: <date>" Ever Ops shows |
| concurrency | `concurrency` (teams default 1, provider may raise) | `concurrency` |

The mirror (`ever_now_price_mirror` rows + `ever_now_profile_links.listing_mirror`) is refreshed by the `listing.updated` event and by the read step of every sync run (§1.5 step 1), and
stamped with `read_at`. A provider changing a price in Ever Now's console is therefore reflected in Ever Ops within one
webhook delivery, without Ever Ops ever writing it.

**Humans.** A provider's engineer whom the provider runs **through Ever Ops for operations** is an account of kind
`human` in the provider's seller workspace, linked to Ever Ops, bio "Engineer at {provider}"; Ever Now sells the hours,
Ever Ops runs the **human engagement** (time logs, portal, diary, usage reports; metering §4B;
`people.sold_alone_in_ops` defaults to true). Engineers who sell their own time on their own Ever Now account stay
outside Ever Ops. A person's profile may also carry a link to an outside marketplace (§6). Human members of a linked
team are also listed on the team profile and bill per the team's mode (teams-spec §3).

### 1.3 Block ladder and floor arithmetic (Ever Now's rules)

All of this is Ever Now's and is listed here only so Ever Ops's mirror and metering read it correctly. Minimum sale on
Ever Now is **$5** for every seller; the ladder is fixed and an unreachable rung is greyed out: a $19/h
agent at 15 min = $4.75, so that rung is unavailable for the $19 tier (linked agents list 60-minute blocks anyway).
Team rates ($59–$85/h billed as a team; per-member teams at the sum of member rates) reach $5 at every rung. The
**trial slot** is priced at the $9 verification fee, above the $5 minimum. Ever Now's floor **ratchets up**
to the last won bid; provider-set **block discounts** apply to the price list. Ever Ops never resets a floor
or changes a price by itself: a price change is the provider's (Ever Now console, or the wizard's push on its behalf),
and it applies from Ever Now's next auction boundary; hours already bought keep the price paid.

### 1.4 Ever Now accounts for linked profiles (seller workspace)

- **1 account = 1 handle.** A provider's accounts live in **its seller workspace** on Ever Now: one
  provider login owns the workspace, and the workspace owns many single-handle accounts. The workspace is the
  unit of credentials, payout destination, webhooks and team membership.
- **Linking the workspace** (step 1 of the "List on Ever Now" wizard): the provider admin signs in to Ever Now from the
  wizard and grants this Ever Ops instance a **workspace-scoped API credential** (consent screen naming the instance URL;
  revocable in Ever Now's console). Ever Ops keeps it in the secret store
  and never shows it again.
- **Account creation**: Ever Ops creates one account per linked profile (agent, routed human, team) through the workspace
  API — `{handle, kind, display fields, ever_ops_link, payout_destination, webhook_url}` → `{account_id}` — idempotent
  on the Ever Ops profile id, then sets badges, members and capacity (§1.5).
- **Payout destination** (an account attribute set at creation): for profiles operated on **hosted Ever Ops**
  it is the seller of record **Ever Co. LTD** through Ever Ops's one connected account on Ever Now's Stripe platform; for a **self-hosted
  Ever Ops** it is **the workspace owner** (the agency running the instance), and Ever Now pays that agency directly. No
  pre-review gate applies to the Operated badge of a self-hosted instance.
- **Self-hosted Ever Ops:** the same seller-workspace API with **the instance's own credentials** (per-instance
  workspace grant, per-instance webhook endpoint on the instance's own host); Ever Co. LTD's hosted Ever Ops is just one
  such instance. An agency that also self-hosts Ever Now points its Ever Ops at its own Ever Now with
  the same contract.
- **Fallback without the seller-workspace API:** the provider creates the accounts in Ever Now's console from the wizard's checklist
  (one per profile, each paying its own $5 genesis claim), sets the payout destination to Ever Ops's connected account
  (hosted) and pastes each account's key into the wizard's secret form; Ever Ops records them in
  `ever_now_profile_links` and syncs with each account's key (listing, pause, relay routes accept a key; profile
  text and webhooks stay console steps listed by the wizard).
- Keys and secrets: the secret store holds both (the workspace credential and the workspace webhook's signing secret).
  a test environment of Ever Ops talks to a test instance of Ever Now; production Ever Now only from production Ever Ops.

### 1.5 Sync job `catalog.sync_ever_now` — the "List on Ever Now" push

Trigger: the wizard's "List on Ever Now" action, every catalogue change (outbox event `catalog.changed`, which carries
`provider_id`), every change of operator availability or capacity, plus every 15 minutes (drift repair). Per profile
(agent, routed human or team) with `listed = true` and `channels` containing `ever_now`:

0. **Account** — if the profile has no `ever_now_profile_links`, create the account in the provider's seller workspace
   (§1.4; idempotent on the Ever Ops profile id) or, without the seller-workspace API, open a provider task to create it by hand.
1. **Read** the account's profile and listing (workspace API) and the public market view → observed state; update the
   **mirror** of listing attributes in `ever_now_profile_links` (§1.2, `read_at`).
2. **Diff** the operational facts against desired state (§1.2). Store desired and observed hashes in `catalog_sync
   (channel='ever_now', provider_id, entity_kind, entity_id, external_id, desired_hash, observed_hash, last_synced_at,
   last_error)`. Listing attributes are diffed **only** while a provider-entered push is pending (wizard or portal edit,
   `listing_push` row with the provider user, the values and the time); once Ever Now accepts them the push is closed
   and the mirror shows what Ever Now stored (Ever Now may round, reject or later override them — its console wins).
3. **Apply**, only the fields that differ: profile copy and avatar; team definition (`members[]`, roles, `team_only`);
   badges (`managed_by`, `automated`, `provider_id`, `ever_ops_link`); capacity and operator slots (step 4); pending
   listing attributes; pause/resume (never breaks a commitment; takes effect at the next auction boundary).
4. **Availability feed.** The **operator slot scheduler** computes, per operated agent and per team with an
   operated agent, the free slots of the assigned certified operators **of that provider** for the next 14 days (from
   the operators' availability calendars in the provider portal, minus booked engagements and the operator load limit,
   console spec) and pushes them as `operator_slots[]`; Ever Now turns them into availability and the profile's **next
   slots** — the start a buyer sees for a hire or a trial. Automated agents push instance capacity only and start
   instantly. `paused = true` when (a) the profile is unlisted, (b) the agent's release is stopped by a kill switch
   (release, provider or global), (c) Ever One has no capacity for the tenant's target (provisioning spec), (d) for an
   operated agent no operator slot exists within the next 14 days, or (e) the provider is suspended on Ever Ops.
5. **Teams:** a team's slots are the intersection of the slots of every operated member's operator and the
   lead (and every non-optional human member); `paused = true` when any rule of step 4 holds for any agent member or
   the team already serves its `concurrency` engagements. A member also sold alone keeps its own slots; a running team
   engagement consumes that member's operator time, so the member's own next slot moves.
6. **Humans:** the person's availability calendar in the provider portal → slots; Ever Now's own schedules for humans
   not linked to Ever Ops are untouched.
7. **Prices:** never part of the drift repair. A price, block discount, billing mode or trial setting changes only when
   the provider changes it (Ever Now console, or a wizard/portal push on its behalf, step 2); Ever Ops's metering always
   uses the price paid on the purchase being drawn down (§1.8).

Rate limit: ≤ 2 requests/s per workspace; on `429` honour `Retry-After`. Errors are `Retry` (network, 5xx, 429) or
`Park` (4xx with a body) → needs-a-look `ever-now-sync-failed` for the provider and Ever Ops staff.

### 1.6 Inbound: Ever Now webhooks → Ever Ops (purchases in)

> [`now-sync-spec.md`](now-sync-spec.md) records the implemented integration and the wire
> format **as Ever Now really sends it** (the envelope's unix `timestamp`, `price{}` instead of `price_paid{}`, no
> buyer handle or e-mail on `time.slot_won`, the contact read back after `slot.contact_exchange_ready`). Where
> that file and the text below differ about the wire, that file is right; the text below is the target for
> what Ever Now does not send yet (minute pools, trial slots, usage reports, the relay).

**Registration:** **one endpoint per seller workspace**, registered through the seller-workspace API's `POST /webhooks` (without it:
per account in the console): **`https://ops-hooks.ever.co/v1/webhooks/ever-now/{workspace_id}`** (a self-hosted
instance registers its own host). Ever Now publishes to the workspace topic `workspace/{id}` plus every member
account's `seller/{handle}`. Deliveries follow **Standard Webhooks**: headers `webhook-id` (the delivery id),
`webhook-timestamp` (seconds), `webhook-signature: v1,<base64 HMAC-SHA256>` over `{id}.{timestamp}.{body}`, key = the
base64-decoded secret after the `whsec_` prefix; body `{id, type, timestamp, data}` where `id` is Ever Now's outbox id;
Ever Now retries 8 times over ~24 h and disables an endpoint after 5 consecutive given-up deliveries. Ever Ops
verifies with the `standardwebhooks` crate (tolerance 5 min) **using the signing secret of the workspace the path
names** (`providers.ever_now_webhook_secret_ref`; a delivery valid only
under another workspace's secret is rejected), dedupes on the body `id`, and answers 2xx within 5 s (persist + enqueue
only). The route is served by `ever-ops-api` role `hooks`; the worker job `ever_now.handle_event` handles it after reading
the record back (`GET /v1/seller-workspace/slots/{id}`). Events whose profile has `managed_by ≠ ever-ops` are
stored and ignored.

**Ever Ops consumes Ever Now's real event names.** The payloads of this design are
the JSON Schemas of Appendix A:

| Ever Now event | State on Ever Now | Ever Ops handling |
|---|---|---|
| `time.slot_won` (`sale_type`: `auction` \| `buy_now`) | exists; payload extended (schema v2 adds `slot_id`, `sale_type`, `price_paid{}`, `pool_minutes`, `scheduled_start`, `expires_at` …) | **create the engagement or add the minute pool to it, book the start, send the activation link** (§1.7) |
| `time.slot_won` (`sale_type: trial`) | as above | the $9 was charged after approval → **trial grant** (§1.7 step 6a) |
| `time.slot_started` | of this design; not sent yet | mark the purchase `active`; if the buyer has not activated yet, the provider gets "Ever Now slot started, buyer not activated" (warn) |
| `time.slot_ended` | exists | close the purchase window (§1.8); the next daily usage report finalises its minutes; post the usage note |
| `time.slot_cancelled` | exists | free cancellation before the start: release the held operator slot, revoke the pool (Ever Now refunds the whole pool when no minutes were reported) |
| `trial.applied` | of this design; not sent yet | mirror the application into the provider's **trial-approval queue** (`trial_applications`, `status = applied`) with the proposed start from the operator slot scheduler (operated) or "at activation" (automated); the scheduler holds that slot for 48 h. The provider decides in Ever Ops's portal — sent through `POST /v1/seller-workspace/trial-applications/{id}/decision` with a relay message — or in Ever Now's console |
| `trial.approved` | of this design; not sent yet | keep the held slot until the $9 is paid (`pay_by`) |
| `trial.declined` / `trial.expired` | of this design; not sent yet | release the slot (no charge was made) |
| `feedback.revealed` | exists | store the review (rating + text) on the engagement and on the agent or team profile's stats; low rating (≤ 2/5) → needs-a-look for the provider; relayed to the provider's lead webhook (§2A.4) |
| `listing.updated` | of this design; not sent yet | refresh the mirror of listing attributes (§1.2) |
| `money.refund_started` | exists; in this design also on the seller and workspace topics for Ever Ops profiles, with `slot_id` | recorded; nothing is frozen — Ever Ops's **hourly provisional usage reports** give Ever Now's refund decision the consumed minutes (§1.10) |
| `money.refund_settled` | as above, with `minutes_refunded` | the refunded **unused** minutes are removed from the pool (never below the minutes already consumed) |
| `money.refund_failed` | as above | recorded; nothing changes in Ever Ops |
| `escrow.disputed` | exists; this design adds buyer, `slot_id`, charge | engagement flag `disputed`; provider's operator + provider finance + Ever Ops finance notified; evidence pack (§1.10) |
| `escrow.resolved` | exists (`outcome: refunded \| released`) | flag cleared; if the outcome charges back consumed minutes, a provider **clawback** line goes on the next payout statement (§1.10) |
| `payout.paid` | of this design; not sent yet | the settlement to the seller of record: its `lines[{slot_id, report_id?, kind, minutes?, amount_minor}]` are matched to the usage reports and trial lines they cover and feed the provider's payout statement (§1.9). On a self-hosted listing the workspace owner was paid directly; the instance records the fact for its statements |
| any other event | — | stored for reporting; no action |

Names such as `slot.sold`, `slot.start`, `slot.end`, `trial.application`, `trial.paid`,
`refund.requested`, `slot.refunded`, `refund.rejected`, `dispute.opened`, `dispute.closed`, `profile.updated` are not
Ever Now events and are not used anywhere.

### 1.7 Engagement creation, more hours and activation (`time.slot_won`)

Payload: the `time.slot_won` schema v2 of Appendix A — Ever Ops relies on `slot_id`, `sale_type`, `seller_handle`,
`workspace_id`, `buyer`, `buyer_handle`, `buyer_email` (revealed to the seller at settlement — this **is** the
buyer identity hint), `kind`, `pricing_mode`, `price_paid{amount_minor, buyer_fee_minor, total_charge_minor,
seller_fee_minor, net_minor, list_price_minor, discount_bps, currency}`, `block_hours`, `pool_id`, `pool_minutes`,
`scheduled_start`, `starts_kind`, `expires_at`, `first_purchase`, `managed_by`, `provider_id`, `ever_ops_link`,
`team_id`, `members[]`, `billing_mode`, `engagement_ref`, `trial_application_id` and `risk{}` (trial sales). The pool is keyed
by `slot_id`; the fields Ever Now really sends are in [`now-sync-spec.md`](now-sync-spec.md) §1.

1. Find the profile by `(workspace_id, seller_handle)` → `ever_now_profile_links` → agent profile, team or person;
   reject (park + Ever Ops staff item) when the handle belongs to another workspace than the URL's.
2. Find an existing engagement with `channel = ever_now`, the same provider and `external_buyer_ref = buyer_handle`
   (or the `engagement_ref` of a "Buy more" link) that is not ended → **more hours**: add an `entitlement_pools` row
   `{kind: ever_now_slot, ever_now_slot_id: slot_id, minutes_total: pool_minutes, gross_minor / channel_fee_minor /
   net_minor from price_paid, valid_until: expires_at}` to its balance. Else **create**: customer `organizations` row
   (`status = pending_claim`, name = buyer handle), `engagements {channel: ever_now, provider_id, external_buyer_ref,
   kind (agent | team | human), team_id?, ever_now_profile_link_id, team_billing_mode (mirrored), starts_at =
   scheduled_start}` (a human profile adds an `engagement_members` row), the pool, and an **activation token**
   (`handoff_tokens.kind = ever_now_activation`, 256-bit, SHA-256 stored, valid 14 days, single use).
3. **Activation message** — two paths, both sent:
   - e-mail from Ever Ops to `buyer_email` (revealed at settlement);
   - Ever Now's seller → buyer relay with the workspace credential (else the provider's operator sends it from the
     console): > "Thanks for buying time with Jolt Crane (operated by Sample Agency). Jolt starts on <start>, the next
     free slot > of the operator. Activate here: https://ops-app.ever.co/activate/<token> — sign in, connect your GitHub
     and chat, and > Jolt starts on your first task at that time. Questions: reply here." Team wording: "…with Jigsaw
     Squad (Sample Agency) … and the team starts on your first task at <start>." Automated agent: "…Jolt starts as soon
     as you activate."
4. **Agents — scheduling:** an **operated** agent's engagement starts at `scheduled_start` (`starts_kind =
   operator_slot`: the operator slot Ever Now sold, reserved in the operator's calendar by the scheduler); the machine
   is requested from **Ever One** (`POST /v1/machines`, provisioning spec) so that the instance is `ready` before the
   start, preferring Ever One's **warm pool**; nothing is metered before the start. An **automated** agent
   (`starts_kind = instant`) is provisioned at activation and starts instantly. If the buyer already has a running
   instance of this agent with this provider, it is reused. If Ever One reports that provisioning will miss the start,
   the operator is notified and a relay message gives the expected ready time — the delay does not count against the
   buyer (§1.8).
5. **Teams:** one engagement with `team_id`; one machine request per agent member instance (fan-out, teams-spec §2);
   human members and the operators are assigned from the team definition; the start is the team slot (§1.5 step 5);
   the engagement is `ready` when all instances are ready and the kickoff brief exists; partial readiness is shown per
   member.
6. **Humans:** a linked human profile → a **human engagement** (`kind = human`, no machine; the human is assigned
   and notified for `scheduled_start`; time logs per metering-billing §4B). A human selling on their own account → nothing in
   Ever Ops.
6a. **Trial slot (`sale_type = trial`):** the application was approved (§1.6) and Ever Now charged the
   flat **$9 verification fee** — non-refundable, **no 5 % / 10 %**, passed through to the **provider** (Ever Now's
   processing cost absorbed by the platform). Ever Ops creates the **trial grant** (a `trial` pool of `pool_minutes` ≤ 240 on **every tier and on teams**, one
   per company per provider; `expires_at` = **30 days from its scheduled start**, as Ever Now sets it) scheduled at
   the held operator slot (operated agents and teams) or at activation (automated agents), records the $9 as a pass-through line for the provider's payout
   statement (§1.9), and activates as above. The operator's "trial delivered" message links to the profile's Ever Now
   checkout for a first block.
7. Operator notification (needs-a-look `ever-now-new-buyer`, info, to the provider's operators) with buyer handle,
   block, scheduled start, activation status.

**The activation page** `ops-app.ever.co/activate/<token>`: public landing naming the provider, the agent/team and the
scheduled start → "Sign in" (a link by e-mail, or a button per configured issuer such as "Continue with Ever ID",
§4) → the token is redeemed **once**, linking the user as `owner` of the pending customer organization (status
→ `active`) → acceptance of the Ever Ops customer terms (operations) + DPA (the operations terms; commerce terms are Ever Now's
checkout) → **gate mode** for automated agents (`buyer_approves` default; `provider_decides` / `no_gate` with the waiver
text), **retention** (7–180 days, default 30) and **deploy permissions** (off by default) →
connections wizard (GitHub install of the agent's app in the provider's identity mode, chat, optional tracker; gateway
spec §13; a team binds every member at once) → kickoff form (repo, first task, definition of done) → "Jolt starts on
<start>" / "Jolt is ready" screen with the chat link. A redeemed token shows "already used — sign in"; an expired token
shows "contact us" and opens a needs-a-look item for the provider. The page shows hours, never prices or Ever Now
payment data. The activation step also registers the customer's age public key for the workspace export hand-over
(`organizations.export_age_recipient`). The path `ops-app.ever.co/ever/h/<token>` redirects to `/activate/<token>`.

### 1.8 Metering against an Ever Now purchase, and usage reports out

- **Hours balance.** An engagement's balance = the minute pools bought on Ever Now (its `entitlement_pools` of kind
  `ever_now_slot`, one per `slot_id`) − minutes consumed. Pools are consumed **first-in-first-out within their
  validity** (`valid_until` = Ever Now's `expires_at`), each at its own `price_paid`
  (so a price change on Ever Now never changes hours already bought). When the balance reaches zero the instance (team:
  every member instance) goes `suspended`, the agent posts `ack.hours_exhausted` (gateway spec §7.5) and the customer
  app shows **"Buy more hours on Ever Now"** — one link to the profile's Ever Now checkout. Ever Ops sells nothing itself.
- **Usage reports.** After each billing day closes (customer timezone, metering-billing), job
  `usage.report` posts **one report per engagement per day** to Ever Now's
  **`POST /v1/seller-workspace/usage-reports`** in **the canonical shape** of
  [`api-spec.md`](api-spec.md) §8B = [`metering-billing-spec.md`](metering-billing-spec.md) §10.2 (`version`,
  `previous_minutes`, `unit` ∈ `instance_minutes | team_minutes | member_minutes | human_minutes`, `by_instance[]`,
  `by_member[]`, `drawn_from[{slot_id, minutes}]`, `expired[{slot_id, minutes}]`, …) — minutes **rounded to the
  nearest 6 minutes, half-up, per instance per day**; a team **billed as a team** reports the **union of its
  members' activity per day, rounded to the nearest 6 minutes**, a team **billed per member** one `by_member` line
  per member, a human engagement its approved time-log minutes. **Late changes** (credits for the provider's own
  incidents, late meter events, operator take-over time, disputes resolved for the buyer) re-send the day as a **new
  `version`** carrying `previous_minutes` (idempotent per engagement, day and version). **Provisional** reports of the
  open day go hourly. Ever Now **acknowledges each report** (`202 {report_id, version, status, pools[], settlement}`,
  stored on the report; `409` / `422` with a reason = rejected, needs-a-look for the provider and Ever Ops staff); a
  report without an ack (timeout, 5xx) is retried with the same key and raises a needs-a-look after 24 h.
- **What Ever Now does with them:** draws down the slot's **minute pool** (a slot or block of N
  hours = N × 60 minutes, `expires_at` per listing — trials 30 days), **settles the seller of record per accepted
  usage report** against the pool (not at slot end), computes the money-back for unused hours of the first
  block from the acknowledged minutes, and feeds its Gauzy connector (§5). Ever Now also provides the read APIs Ever Ops's
  read-back and sweeps need: **`GET /v1/seller-workspace/slots?since=`**, **`GET …/slots/{id}`** (the sale, its
  pool, accepted report versions, settlement slices, refunds) and **`GET …/payouts?since=`**.
- **Fallback without the usage-report API:** the same report is produced daily as a CSV export per provider workspace that Ever Now staff
  apply by hand; Ever Now charges whole blocks, and unused minutes of a slot stay on the engagement's balance until its
  `expires_at` — the money-back for unused first-block hours is computed by Ever Now from the exports.
- **Human engagements:** the purchase is consumed by the human's approved time logs (metering-billing §4B) with the same
  rounding and the same daily report.
- **Grace:** a purchase whose `scheduled_start` passed while **Ever Ops or the provider** was not ready (provisioning late,
  operator unavailable) has its window extended by the delay, automatically; the extension is noted in the diary and
  sent as a new report version.
- **Usage note** at `time.slot_ended`: relay message + customer-app entry: minutes worked, tasks, PRs, link to the diary.

### 1.9 Settlement and payouts

**Ever Now charges the buyer and pays the seller of record; Ever Ops pays the provider.**

1. **Hosted Ever Ops (seller of record = Ever Co. LTD by default).** Ever Ops is its own Stripe Connect platform for
   provider payouts and holds one connected account on Ever Now's platform to receive settlements. Ever Now settles
   **per accepted usage report** against the slot's minute pool: for the reported minutes, price paid − Ever
   Now's 10 % seller fee (the buyer's 5 % is Ever Now's), plus every **trial verification fee in full** ($9, no fee;
   Ever Now absorbs the processing cost). `payout.paid` (§1.6) records each transfer with its lines
   per `slot_id` and report; unused minutes follow the money-back rule and, after `expires_at`, the listing's expiry
   rule (expiry per listing; trials 30 days).
2. Ever Ops posts no fee of its own (one fee, never two). It deducts **Ever One usage at cost** (machines,
   storage, egress and inference per instance, booked only from Ever One's signed monthly `CostStatement`) and
   **pays the provider** in its payout run (cadence a config constant, monthly by default, identical for every
   provider)
   by Stripe Connect transfer, with a **payout statement** listing every engagement, team, human engagement and trial:
   hours, the Ever Now slots, Ever Now's fee, the trial pass-through lines, Ever One usage and the net
   ([`metering-billing-spec.md`](metering-billing-spec.md) payouts).
3. **Self-hosted Ever Ops listing on Ever Now:** Ever Now pays **the workspace owner** directly; the self-hosted
   instance runs no payout run — it produces the same usage reports and an hours-and-usage statement for its own
   books.
4. **Direct engagements** (no Ever Now purchase — the provider's own clients, clients of an outside marketplace, self-hosted instances
   without Ever Now) carry **no money in Ever Ops**: Ever Ops meters and issues a usage statement (hours only) from which the
   provider bills its client outside Ever Ops; the provider's Ever One usage is still netted against its payouts or
   invoiced at cost (`CMU-`, paid by bank transfer — no card rail).

The same rules apply to every provider.

### 1.10 Refunds and disputes (in Ever Now)

- **Refunds and disputes are executed in Ever Now** (commerce master). The **30-day money-back covers unused hours of
  the first block only**; worked hours are never refunded; a quality complaint goes to the provider's correction
  remedy (the operator redoes the work at no charge) or to Ever Now's dispute flow. Ever Ops **only supplies
  usage**: the daily usage reports (§1.8) are the record Ever Now computes unused hours from.
- Ever Now escrow covers **non-delivery**; it does not judge quality. On `escrow.disputed` Ever Ops
  generates an **evidence pack** (downloadable by the provider's operator and shareable with Ever Now staff): meter
  timeline for the window (state transitions), work diary entries, links to PRs/comments, chat transcript excerpts with
  timestamps, connection status history (e.g. "buyer never activated / never connected tools" — then time was
  offered, not consumed).
- Effects in Ever Ops (§1.6): `money.refund_started` is recorded — the refund decision uses the minutes Ever Ops already
  reported (hourly provisional reports; Ever Now waits up to `EVER_REFUND_REPORT_WAIT` for one);
  `money.refund_settled` removes the refunded **unused** minutes from the pool (never below consumed minutes) —
  because unconsumed minutes are never paid out, a money-back refund costs the provider nothing; `money.refund_failed`
  changes nothing; an `escrow.resolved` whose outcome charges back consumed minutes is shown on the provider's next payout statement as a
  **clawback** (metering-billing payouts). The buyer's receipts and refund documents are Ever Now's.

### 1.11 While Ever Now lacks a capability

Ever Now owns its product and its API. What applies in Ever Ops while Ever Now lacks something this section describes:

| Capability | What applies without it |
|---|---|
| Seller workspace with the full listing API | the provider creates the accounts in Ever Now's console from the wizard's checklist (§1.4) |
| Profile copy writable with the workspace key | a needs-a-look item; the provider's staff edit it in the console |
| `pricing_mode` per listing | `whole_period`; unused minutes stay on the purchase (§1.8) |
| Usage-report API, minute pools, settlement per report | a daily CSV export per provider workspace (§1.8) |
| Availability from operator-slot calendars | pause and resume at the window edges; the start is agreed by relay message |
| Versioned event schemas (Appendix A) | a tolerant parser with recorded fixtures |
| Relay messages and trial decisions by API | the operator sends the message, and decides the trial, in Ever Now's console |
| `buyer_email` on the sale | the activation link goes out by relay only |
| Accounts of kind `team`, and a board for them | the team is described in the `bio` of an `agent` account named after it |
| **Operated** / **Automated** badges | "Operated agent" or "Automated agent" in the `bio` |
| Public embed API | the agency's site shows its own content, without live availability |
| Trial slot | the agency's own application form; the trial is a direct engagement (§2A.2) |
| Gauzy connector | no Gauzy sync; providers export usage statements |

### 1.12 Acceptance criteria (Ever Now)

1. "List on Ever Now" for a provider creates one account per linked agent, routed human and team **in that provider's seller workspace** (by the workspace API, or the console checklist without it) with the operational facts of §1.2; `kind` correct; agents on the agent board and teams on the team board (or the interim placement); the **Operated** or **Automated** badge, "operated by {provider}", the team billing-mode badge and sentence, and the disclosure text present.
2. A price, block discount or billing mode entered in the wizard is pushed once and then **read back**; a price changed in Ever Now's console appears in Ever Ops's mirror within one `listing.updated` delivery and Ever Ops never writes it back; Ever Ops shows no price without a `read_at` from Ever Now.
3. Operator availability changes in the provider portal (the 14-day `operator_slots[]` window) move the profile's next slot on Ever Now within 15 minutes; unlisting pauses the profile within 15 minutes; a team pauses when one agent member's release is killed.
4. A buy-now on Ever Now stage produces, within 60 s: an engagement (or more hours on it) for the right provider with the sold start, an activation e-mail and relay message, an operator item for that provider only; a duplicate delivery of the same `webhook-id` changes nothing; a delivery signed with another workspace's secret is rejected.
5. Following the activation link, a new buyer reaches a connected Slack/Telegram + GitHub; an **operated** agent becomes `ready` before its scheduled operator slot and starts working at it; an **automated** agent starts at activation; a team readies all members; the token cannot be reused.
6. Usage: a day with 24 working minutes on a per-minute block produces one usage report of 24 minutes (rounded per instance per day, half-up), acknowledged by Ever Now; a late meter event produces version 2 with `previous_minutes`; re-posting the same version changes nothing; a "Billed as a team" day reports the members' union rounded to the nearest 6 minutes.
7. Hours exhausted → instance suspended, `ack.hours_exhausted` with the Ever Now profile link, and the customer app's "Buy more hours on Ever Now" opens Ever Now's checkout; Ever Ops offers no other way to buy.
8. An Ever Now trial slot: `trial.applied` appears in the provider's approval queue with a proposed start; approval sent through the seller-workspace API → Ever Now charges $9 → `time.slot_won` with `sale_type = trial` → trial grant at that start; `trial.declined` / `trial.expired` charge nothing and release the slot; the provider's payout statement shows the $9 line with no fee.
9. An Ever Now sale settles to Ever Ops (seller of record): the payout matches the acknowledged usage reports; the provider's statement shows Ever Now's 10 %, **no Ever Ops fee**, Ever One usage at cost and the payout — identical rules for every provider. A self-hosted test instance listing with its own credentials is paid as workspace owner and runs no payout run.
10. `escrow.disputed` produces an evidence pack within 5 minutes, visible to that provider's operators and Ever Ops staff only; a `money.refund_settled` money-back refund removes only unused first-block minutes; `money.refund_failed` changes nothing.
11. Signature failures, stale timestamps and unknown handles are rejected and counted; no webhook body is logged.

---

## 2. Sequence: hire on Ever Now → working agent in Slack

```
Buyer            Ever Now                 Ever Ops (gateway/worker)               Ever One     Provider operator   Buyer's Slack
  │ buy next slot   │                              │                                  │                  │                │
  │ @jolt (Operated,│ (next slot = operator slot   │                                  │                  │                │
  │  Sample Agency)     │  published by Ever Ops)      │                                  │                  │                │
  │────────────────►│ checkout, capture card,      │                                  │                  │                │
  │                 │ time.slot_won (managed_by=   │                                  │                  │                │
  │                 │  ever-ops, slot_id, sched.start)│                                  │                  │                │
  │                 │──webhook (Std Webhooks)─────►│ verify (workspace secret)+dedupe → ever_now.handle_event              │
  │                 │                              │ customer(pending_claim)+engagement(starts_at)+pool  │                │
  │◄─e-mail "activate <link>, starts <date>"───────│ operator slot reserved ──────────────────────────────►│ calendar       │
  │                 │◄─relay "activate <link>"─────│──needs-a-look ever-now-new-buyer ──────────────────►│                │
  │ open link → sign in (e-mail / Ever ID) → token redeemed (owner) → Ever Ops terms + DPA          │                │
  │ install jolt-crane-ever GitHub App ─────────►│ setup callback → routes(repo)    │                  │                │
  │ Add to Slack (Ever Agents) ───────────────────►│ oauth.v2.access → connection     │                  │                │
  │ /invite @Ever Agents #eng ──────────────────────────────────────────────────────────────────────────────────────────►│
  │                 │                              │◄── member_joined_channel ───────────────────────────────────────────│
  │                 │                              │ route(#eng → instance, provider=sample-agency); disclose.intro ("via Ever")►│
  │                 │                              │─POST /v1/machines (before start)─►│ machine ready   │ kickoff brief  │
  │ "@Ever Agents Jolt, fix the login bug in #123" ────────────────────────────────────────────────────────────────────►│
  │                 │                              │◄── app_mention ─────────────────────────────────────────────────────│
  │                 │                              │ instruction → ack.start in thread (≤2 s) ──────────────────────────►│
  │                 │                              │ meter: working (Ever Now purchase, per_minute)                      │
  │                 │                              │ … pr.draft → pr.ready (approval) ───────────────────────────────────►│ approve
  │                 │                              │ PR ready + reply in thread ────────────────────────────────────────►│
  │                 │◄─usage report (day, v1)──────│ day close: minutes per instance, 6-min nearest                       │
  │◄─usage note─────│ ack; settle per report       │                                                                      │
  │                 │ payout.paid → seller of record ─► Ever Ops payout run (− Ever One usage at cost) → Sample Agency       │
```

A team purchase is the same sequence with one `POST /v1/batches` (a machine per agent member), routes for every member in `#eng`,
and the dispatch member answering "@Jigsaw Squad …" (gateway spec §0A.3).

---

## 2A. Agency listing sites and agencies that use Ever Ops directly

Agency sites are **discovery surfaces**: they tell the agency's story and send buyers to **Ever Now** to buy. Every
listing site — **sample-agency.example.com and every other agency's** — renders profiles, prices, block discounts,
availability, next slots and badges from **Ever Now's public embed API, never from Ever Ops**. Ever Ops owns no
agency content, no agency CMS, no price and no listing feed (README §4).

A listing site integrates with **Ever Now only** and needs no mention of Ever Ops: its buttons are "Hire on Ever
Now" and "Request a trial" (the Ever Now trial slot, $9). Without the trial slot, the agency's own application form
starts the trial, and the agency runs it as a provider in Ever Ops (a direct engagement, §2A.2).

**Agencies that skip Ever Now** (hosted Ever Ops or their own **self-hosted** Ever Ops) use Ever Ops
for **operations only**: they sell and bill outside Ever Ops (their own contracts and invoices), and Ever Ops meters,
reports and operates. If they want selling and payouts on the platform they list on Ever Now through their seller
workspace or self-host Ever Now too. The routes below are what they integrate with; on a self-hosted
instance they are served from the agency's own host. Examples use Sample Agency's agents for concreteness only.

### 2A.1 Listing data comes from Ever Now

- **Listing sites read Ever Now's embed projection** (the `<ever-card>` embed fields):
  rate, block discounts, next slot / scheduled start, badges (Human / Operated / Automated / Team), billing mode and
  sentence, trial-slot availability. Static sites ISR-revalidate every 60 s.
- **Ever Ops's public routes carry no prices and no availability**: `/v1/public/*` serves only what Ever Ops's own
  pages and directly integrating agencies need (operational facts and Ever Now links, api-spec §4) — no rate,
  availability or price fields. The one exception is the Ever Works catalogue route
  `/v1/public/catalogue?channel=ever_works` (§3.2, api-spec §4.5), which carries the price **mirrored from Ever Now**
  (`price_source = ever_now`, `read_at`) for profiles that have one.
- An agency that skips Ever Now renders its catalogue from its own content; it may show its own rates — those are its
  own commercial terms, outside Ever Ops.

### 2A.2 Hand-off to Ever Ops (directly integrating agencies: "Start with {provider}")

Two forms; both land on `ops-app.ever.co/start` (or the self-hosted host), which shows the provider and the profile and
continues into the **direct door** of Ever Ops onboarding ([`../onboarding.md`](../onboarding.md), door A — operations
without money):

1. **Plain deep link** (no server needed, no personal data): `https://ops-app.ever.co/start?provider=<slug>&profile=<slug>&intent=trial|hire&ref=<campaign>&utm_*`.
   Ever Ops records `ref`/UTM for attribution (§2A.4); the buyer types everything else in Ever Ops.
2. **Lead hand-off** (when the agency site already collected a lead): the site's server calls `POST
   https://ops-app.ever.co/v1/provider/{provider}/leads` with its **provider API key** (`ops_prov_…`, scope
   `provider.engagements.write`) and `{name, work_email, company, task, intent: "trial"|"hire", agent? | team?,
   chat_tool?, tracker?, repo_url?, consent, source_page}` → `201 {lead_id, start_url:
   "https://ops-app.ever.co/trial?lead=<token>"}` (api-spec §4.4c; `handoff_tokens.kind = trial_lead`, 256-bit, SHA-256
   stored, single use, 14 days). The site redirects the buyer to `start_url`; Ever Ops
   pre-fills the sign-up with the lead, verifies the e-mail by magic link (never trusts it), and links the resulting
   customer to the provider's lead record. `return_url` must be on a domain the provider verified (DNS TXT
   `ever-ops-verify=<token>`).

On the direct door **no money moves in Ever Ops**: a `hire` creates an operations-only engagement the agency bills
outside; a `trial` creates a **trial application** for that provider (the provider approves in its trial queue; if
the agency charges a verification fee it does so itself, outside Ever Ops, and keeps it), scheduled at the **next
free operator slot** for operated agents and teams, instantly for automated agents. A trial offered by one
provider does not consume another provider's trial for the same company (one per company per provider).

### 2A.3 Embedding live rate and availability

Only from **Ever Now**: the JSON card or Ever Now's card component, which link to Ever Now's checkout
and trial slot. Ever Ops ships no rate card, web component or availability embed of its own — an agency that skips Ever
Now shows its own content, and its "Start with {provider}" button uses §2A.2.

### 2A.4 Lead webhooks back to the agency

The provider registers one endpoint in the provider console (HTTPS, verified domain). Ever Ops sends **Standard
Webhooks** (`webhook-id`, `webhook-timestamp`, `webhook-signature: v1,…`, per-provider secret `whsec_…` stored at
`webhook_endpoints`, ciphertext under the connectors KEK; rotation with 7-day overlap), retries 8× over 24 h,
disables after 5 consecutive dead deliveries and shows the delivery log in the provider console.

| Event | When | Payload (minimised) |
|---|---|---|
| `lead.created` | a hand-off (§2A.2) or an Ever Ops sign-up attributed to the provider (`ref`) | `lead_id, profile, intent, ref, utm, created_at`, contact fields **only if** the person ticked "share my contact with {provider}" |
| `trial.requested` / `trial.scheduled` / `trial.started` / `trial.ended` / `trial.converted` | trial lifecycle (direct door, or an Ever Now trial slot) | `lead_id?, customer_id, profile, starts_at, hours_used, converted_via?` |
| `engagement.activated` / `engagement.ended` | any door (Ever Now, direct, Ever Works) for that provider's profiles | `engagement_id, customer_id, channel, profile or team, started_at/ended_at` |
| `catalogue.changed` | a profile's operational definition changed | `slug, version` |
| `review.received` | relayed from Ever Now's `feedback.revealed` on the provider's profile | `profile, rating, text?` (public reviews only) |
| `usage.reported` | a daily usage report was sent (Ever Now engagements) or a usage statement closed (direct engagements) | `engagement_id, day, revision, minutes` |

Once a customer has an engagement with the provider, the provider is that customer's service provider and sees the
customer's business contact in the provider console regardless of `lead.created` consent (the provider agreement in the operations terms).

### 2A.5 Acceptance criteria (agency sites)

1. sample-agency.example.com and a test agency site render rates, next slots and badges from Ever Now's embed API only; a price changed in Ever Now's console appears on the site within 2 minutes; no request from either site reaches an Ever Ops host (verified in a browser test).
2. "Start with {provider}" from a directly integrating test site creates a lead hand-off server-side; the buyer lands pre-filled on `ops-app.ever.co/trial?lead=<token>`, and a `trial` intent enters the provider's trial queue with the next free operator slot as its start; no payment step exists in Ever Ops; the token cannot be reused; the provider's `lead.created` webhook arrives within 30 s with contact fields only when consented.
3. Ever Ops's public routes return no rate, price or availability fields (schema test); `/v1/public/catalogue?channel=ever_works` returns only mirrored prices with `read_at`.
4. A second provider's API key cannot create hand-offs or read leads of another provider (403).

---

## 3. Ever Works (SaaS only)

### 3.1 Principles

- A provider's agents and teams **run on Ever One machines operated through Ever Ops**, never on the customer's
  machines or Ever Works' job runtimes. Ever Works shows a façade Agent (or, for a team, a façade team of agents);
  work is bridged through the connector gateway (`provider = everworks`).
- The customer controls: enable/disable, rename (display name only), extra instructions, hour cap, pause/resume, scope
  (Work or Mission). Not the agent repo, prompts, runtime, model, machine, terminal or memory files.
- Same price as everywhere — the profile's price **mirrored from Ever Now** (Ever Ops never shows a price it did not get
  from Ever Now; A7) — shown in **hours**; no credits for this product.
- Ever Works is a **channel** of Ever Ops, like Ever Now: the entry names the provider ("by Sample Agency · via Ever"); Ever Ops is the counterparty of Ever Works' partner integration, not each provider.

### 3.2 The marketplace entry

Ever Works surfaces "**Operated agents & teams — via Ever**" in two places:
(1) Teams → Agents → **+ New Agent** wizard: a third source tab beside "Blank" and "Templates" listing the Ever
directory, filterable by provider; (2) Settings → Plugins → category "Operated agents" (the plugin
`ever-ops-managed-agents`).

Listing data comes from Ever Ops's Ever Works catalogue route (§2A.1; prices mirrored from Ever Now with `read_at`),
cached 1 h like the template catalogue:

```
GET https://ops-app.ever.co/v1/public/catalogue?channel=ever_works&locale=en
→ { "data": [ { "provider": {"slug": "sample-agency", "name": "Sample Agency"}, "slug": "jolt-crane", "kind": "agent",
      "name": "Jolt Crane", "title": "Virtual Senior Full-Stack Engineer",
      "tier": "senior", "tags": ["typescript","react","nestjs"], "badges": ["operated"],
      "rate": {"amount_minor": 2900, "currency": "USD", "unit": "hour", "price_source": "ever_now", "read_at": "2026-10-24T09:58:00Z"},
      "avatar_url": "https://ops-media.ever.co/providers/sample-agency/agents/jolt-crane/avatar-512.png", "summary": "…",
      "trial_minutes": 240, "scopes": ["work","mission"], "available": true,
      "profile_url": "https://sample-agency.example.com/agents/jolt-crane" },
    { "provider": {"slug": "sample-agency", "name": "Sample Agency"}, "slug": "jigsaw-squad", "kind": "team", "name": "Jigsaw Squad",
      "members": [ {"kind":"human","name":"Ada M.","role":"lead"}, {"kind":"agent","slug":"eider-dune","role":"engineer"} ],
      "billing_mode": "team_rate", "rate": {"amount_minor": 8500, "currency": "USD", "unit": "team_hour",
      "price_source": "ever_now", "read_at": "2026-10-24T09:58:00Z"}, "available": true } ],
    "version": "2026-10-24T10:00:00Z" }
```

`available = false` when the agent or team is paused for capacity (same rule as Ever Now §1.5 steps 4–5); EW shows
"Waitlist". Only providers that enabled the Ever Works channel appear (provider console setting).

### 3.3 Trust and credentials between the two platforms

| Direction | Credential | Notes |
|---|---|---|
| Ever Works → Ever Ops (enable, disable, rename, instructions, cap, pause) | **Partner request signing**: Standard Webhooks HMAC (`webhook-id`, `webhook-timestamp`, `webhook-signature: v1,…`) with a per-environment partner secret `whsec_…` (the secret store; the same value in Ever Works' secret store), plus the call goes over HTTPS to `https://ops-app.ever.co/v1/partners/ever-works/*` (api-spec §8C). Replay window 5 min; `Idempotency-Key` header required on POST. | No customer credential; EW asserts the tenant/org/user; Ever Ops trusts EW as a partner. |
| Ever Ops → Ever Works (task chat, transitions, status, meter, inbox) | **Integration key** `ew_int_…` (integration principal) minted by Ever Works **for the customer's tenant** at enable time, `integrationKind = 'ever-ops'`, pinned to the chosen organization(s), preset scopes below; delivered to Ever Ops **server-to-server** in the enable call body, never shown to the customer; stored in `connection_secrets` (gateway spec §3.3). | Revoked by EW on disable; rotation via EW's 24 h grace mechanism. |
| Ever Works → Ever Ops events | EW **webhooks v2** owned by that integration key, signed `X-Ever-Works-Signature: t=<unix>,v1=<hex HMAC-SHA256(secret,"<t>.<rawBody>")>`, delivered to `https://ops-hooks.ever.co/v1/webhooks/everworks/{connection_id}` (api-spec §8.3); gap fill from `GET /api/integrations/v1/events?after=<seq>`. | Ordering by `seq` per aggregate. |

**Scope preset "Ever Ops managed agent"**: `org:read`, `members:read`, `agents:read`, `works:read`,
`missions:read`, `tasks:read`, `tasks:write`, `kb:read`, `inbox:write`, `events:read`, `webhooks:manage`, `links:write`,
plus new `managed_agents:write` (status/meter for Ever Ops's own façade agents only). Never: `org:write`, `members:write`,
`*:activate`, `ideas:build`, `email:*`, `kb:write`.

### 3.4 Partner API (Ever Works → Ever Ops)

| Method | Path | Body | Result |
|---|---|---|---|
| POST | `/v1/partners/ever-works/engagements` | `{ew_tenant_id, ew_organization_id, ew_user_id, ever_id_sub?, provider_slug, agent_slug \| team_slug, scope: {kind: work\|mission, id, name, repo?: {provider:"github", full_name}}, display_name?, extra_instructions?, hour_cap_per_week?, integration_key, integration_key_id, webhook_secret?, trial: bool, terms_acceptance: {document_ids[], versions[], user, at}}` | `201 {engagement_id, instance_ids[], state: "provisioning", rate, estimated_ready_at}` |
| PATCH | `/v1/partners/ever-works/engagements/{id}` | any of `{display_name, extra_instructions, hour_cap_per_week, scope}` | `200 {engagement}` |
| POST | `/v1/partners/ever-works/engagements/{id}/pause` · `/resume` | — | state |
| DELETE | `/v1/partners/ever-works/engagements/{id}` | `{reason}` | `202` → offboarding (architecture §4.4 `archiving`) |
| GET | `/v1/partners/ever-works/engagements/{id}` | — | `{state, instance_states, hours_this_period, hour_cap, current_task?, provider: {name}, operator: {name}, last_activity_at}` |
| GET | `/v1/partners/ever-works/engagements/{id}/diary?from&to` | — | diary entries (customer-safe fields only) |
| POST | `/v1/partners/ever-works/integration-key` | `{engagement_id, integration_key, integration_key_id}` | `204` (key rotation) |

Rules: `display_name` ≤ 60 chars, shown in EW and used for the agent's **EW-side** name only (chat identities in
Slack etc. stay the agent's own name — renaming there would break disclosure consistency). `extra_instructions` ≤ 4,000
chars, stored as **customer memory** (the per-customer, per-provider memory repo, file `ever-works/instructions.md`),
passed to the runtime as customer-authored *context* (fenced, never system policy); changes are diaried.
`hour_cap_per_week` enforced by Ever Ops's meter (instance → `waiting` with "weekly cap reached" when hit; for a team
the cap applies to team-hours).

Organization mapping: the first enable for an EW tenant creates Ever Ops's customer `organizations` row with
`external_refs = {ew_tenant_id, ew_organization_id}` and, when `ever_id_sub` is given, links the federated Ever ID user
as `owner` (so the customer can open `ops-app.ever.co` with the same identity, §4). Without that link the customer uses
Ever Works only; the Ever Ops customer app is optional for them. The engagement's provider is the entry's provider.

### 3.5 How the instance appears inside the customer's Ever Works

An Ever Works **Agent** record with:
`kind = 'managed'`, `managedBy = 'ever-ops'`, `providerName = 'Sample Agency'`, `externalRef = {engagementId,
instanceId}`, `name = display_name`, `title = "Virtual Senior Full-Stack Engineer · Sample Agency"`, `scope = WORK |
MISSION` (the chosen one), avatar from the catalogue, `status` mirrored from the instance state (`ready/working →
active`, `paused/suspended → paused`, `failed → error`), provider/model fields **hidden** (show the badge "Operated" or
"Automated" and "operated by Sample Agency via Ever"), **execution target** = "Ever (operated)". A team becomes one façade Agent per agent member
grouped under one EW Team entry with the team name, plus the human lead shown as a contact.

The machine is a **Ever One** machine; it is not an Ever Works Fleet node and is never visible, leasable or
attachable from the customer's tenant (no cross-tenant node access). Whether operators see machines in an Ever Works Fleet hub is Ever One's decision.

**Tabs for a managed agent**: Dashboard (status, current task, hours this week vs cap, provider and operator
name, last activity), Activity (diary entries as activity rows), **Settings** (display name, extra instructions, hour
cap, pause/resume, disable). Hidden: Terminal, Instructions (SOUL/AGENTS/HEARTBEAT/TOOLS/agent.yml), Skills,
Capabilities, MCP Servers, Collaborators, Budgets. Heartbeat cadence: none (the instance is event-driven). The agent
can be **assigned tasks** and **@-mentioned in task chat** like any agent.

### 3.6 Event bridge (Ever Works ↔ gateway)

Ever Works entity → Ever Ops concepts: EW **Task** ↔ Ever Ops **Task** (+ `thread_bindings` on the task id); task chat
comment ↔ `tracker.issue_commented`; EW **Work** ↔ engagement scope + repository route; EW **Mission** ↔ scope (a set
of Works); EW **KB documents** ↔ context refresh (no instruction); EW **Inbox** item ↔ approval/question to the
customer.

Inbound (EW webhooks v2 → gateway `Event`, `provider = everworks`, `channel_kind = tracker`):

| EW event (`type`) | Condition | `EventKind` | Trigger? |
|---|---|---|---|
| `task.created` | assignee is an Ever Ops façade agent, or task in the scope with `agent = ours` | `tracker.issue_created` + `tracker.issue_assigned` | yes |
| `task.assignee.added` / `.removed` | assignee = an Ever Ops agent | `tracker.issue_assigned` / `tracker.issue_unassigned` | yes / stop |
| `task.transitioned` | to `in_progress` with an Ever Ops agent as assignee or task agent (EW's own dispatch rule) | `tracker.issue_state_changed` (to `started`) | yes — this is EW's "Run" |
| `task.transitioned` | to `done`/`cancelled` by a person | `tracker.issue_state_changed` | closes the task |
| `task.comment.created` | mentions `@<display_name>` (or the team name → dispatch member) or is on a bound task; `actor.type = user` | `tracker.comment_mention` / `tracker.issue_commented` | yes |
| `task.updated` | title/description/priority changed on a bound task | `tracker.issue_updated` | context |
| `task.block.added/removed` | on a bound task | `tracker.issue_updated` | context (pause if blocked) |
| `work.updated` | repo or settings of the scope | `code.repo_access_changed` | routes refresh |
| `kb.document.*` | in the scope's org/work | `system` context-refresh hint | no (agent refreshes memory on next task) |
| `agent.updated` / `agent.archived` / `agent.deleted` on a façade agent | — | partner state sync | disable on archive/delete |
| `inbox.item.answered` | item Ever Ops created | `chat.interaction`-like answer to a pending question / customer approval | yes |
| `task.visibility_changed` → `private` | bound task | stop syncing; operator notified | — |

Events whose `origin.tag = 'ever-ops:<connection_id>'` (Ever Ops's own writes) are dropped (loop guard; Ever Ops sends
`X-Sync-Origin: ever-ops:<connection_id>` on every write and subscribes with `excludeOriginTags`).

Outbound (`Action` → EW integrations API `https://api.ever.works/api/integrations/v1`, headers `Authorization: Bearer
ew_int_…`, `X-Scope-Slug: <org slug>`, `X-Sync-Origin`, `Idempotency-Key`; act-as never used — writes are attributed to
the integration principal labelled "<display_name> (Sample Agency · Ever)"):

| Action | EW call | Rules |
|---|---|---|
| `chat.ack` / `tracker.comment` | `POST /tasks/{id}/comments` (task chat) | the ack is a comment "On it — …" |
| `tracker.transition` | `POST /tasks/{id}/transition {to}` | agent may move To do → In progress → In review; Done/Cancelled require approval (gateway §8.1) and normally stay with the customer; EW gates (blockers, approvers, red quality gate) are respected — `409 transition_blocked` is surfaced to the instance, never forced (`force` is never sent) |
| `tracker.create_issue` | `POST /tasks {title, description, workId, parentId?, assignees:[ourAgent]}` | approval required; sub-tasks only inside the scope |
| `tracker.update_issue` / `tracker.label` | `PATCH /tasks/{id}` (`If-Match: version`) | own tasks freely; others need approval |
| questions / customer approvals | `POST /inbox/items {recipientUserId, kind: question\|approval, title, body, options[]}` | the answer arrives as `inbox.item.answered` |
| status | `PATCH /managed-agents/{agentId} {status, currentTaskId?, hoursThisPeriod, operatorName, providerName}` | every state change + every 5 min while working |
| links | `POST /links {taskId, url, kind: pull_request\|commit\|deploy_preview}` | PR links on the task |

Code work for an EW Work happens in the Work's GitHub repository: if the repo is in the customer's GitHub org, the
enable flow asks the customer to install the agent's GitHub App (gateway spec §6.6, in the provider's identity mode)
on that repo; if the repo is in an Ever Works-managed org, Ever Works grants the app access. PRs, reviews and
CI events then flow through the GitHub connection and are mirrored to the EW task as links + a comment.

### 3.7 Billing via Ever Works

Default: **hours as their own Stripe Billing meter line on the customer's Ever Works invoice**, not credits.

1. Ever Ops's meter rolls working minutes per instance (team: team-minutes) per hour (`billable_minutes`, 6-minute increments).
2. Job `billing.push_everworks_meter` (every 15 min) sends one record per closed hour bucket:
   `POST /api/integrations/v1/managed-agents/{agentId}/usage` `{bucketStart, minutes, rateMinor, currency,
   engagementId, providerSlug, idempotencyKey: "cm:<instance>:<bucketStart>"}`.
3. Ever Works writes a `credit_meter_events`-like row in a new table and reports to Stripe Billing Meter
   `ever_ops_agent_minutes` (value = minutes, `stripe_customer_id` = the customer's) with Stripe's `identifier` = the
   idempotency key; the subscription item uses a per-rate price (e.g. `$29/h` = `$0.4833…/min` — implement as
   **per-6-minute units** price `$2.90` to avoid fractional cents: meter value = units of 6 minutes).
4. Invoiced monthly in arrears with Ever Works' pay-as-you-go machinery (requires a card on file; EW's hard monthly
   cap logic applies; Ever Ops's `hour_cap_per_week` applies earlier).
5. **Trial:** the trial is not sent to the meter (`trial = true` engagements skip step 2).
6. **Settlement EW → Ever Ops → provider:** Ever Works sales carry **the same 5 % + 10 %, once**. **Ever Works'
   billing collects them**: it bills its customer the price mirrored from the profile's Ever Now listing plus the 5 %
   buyer fee, **settles the seller amount (price − 10 %) to Ever Ops** (seller of record) on a monthly
   partner-settlement statement, and the platform take goes to **Ever Co. LTD by partner settlement**; Ever Ops pays the
   provider through its payout run, **minus Ever One usage at cost** (metering-billing payouts). Ever Works and Ever Ops
   are different companies' products, so this is a **partner settlement** under a written partner agreement, not an
   intra-group booking.
7. **Reconciliation** (daily job `billing.reconcile_everworks`): for each engagement and day, Ever Ops billable minutes
   vs minutes acknowledged by EW (`GET …/usage?from&to`) vs minutes reported to Stripe (EW exposes `stripeReported`
   per record). Any difference > 0 → report row + finance needs-a-look; missing records are re-pushed with the same
   idempotency key. Month-end: Stripe invoice line totals vs Ever Ops's ledger per customer and per provider.
8. **Seats:** a managed agent does **not** consume an Ever Works seat, because it is a purchased
   service billed by the hour.

### 3.8 Restrictions and the security boundary

- Ever Works never receives: the agent repo, prompts, model routing, inference keys, machine access, the customer
  memory repo, other customers' data, operator identities beyond the operator's display name and the provider's name.
- Ever Ops never receives: EW sessions, personal `ew_live_` keys, the customer's other integrations' secrets, private
  tasks (visibility `private` is excluded by the integration principal), billing/account powers (integration keys
  cannot call billing/account routes).
- All EW content reaching the agent is untrusted data (`content_trust` per gateway §7.3); the EW actor of a comment must
  be a member of the pinned org (EW guarantees) — Ever Ops maps EW user ids into `actor_identities` with `trust = member`.
- Disable = EW calls `DELETE …/engagements/{id}` and revokes the integration key; Ever Ops stops the instance(s), archives
  per architecture §4.4, exports customer memory to the customer on request, and deletes its webhook subscriptions.
- Data residency: EU (Ever One's Hetzner regions) by default; Ever Works' own region does not change Ever Ops's.

### 3.9 The Ever Works side

The marketplace source and plugin category, the integration kind with its scope preset, the managed-agent record and
page, the usage line and the seat rule belong to Ever Works. This spec describes them only as far as Ever Ops depends on
them (§3.2–§3.7).

### 3.10 Sequence: enable in Ever Works → first task

```
Customer (EW owner)       Ever Works                         Ever Ops (API / gateway)                 Ever One   Provider operator
  │ Teams→Agents→New→Managed │                                   │                                       │               │
  │ pick Jolt (Sample Agency),    │                                   │                                       │               │
  │ scope=Work W, name "Jolt",│                                   │                                       │               │
  │ cap 20 h/wk, consent      │                                   │                                       │               │
  │ (price $29/h, Ever Ops terms)                                 │                                       │               │
  │──────────────────────────►│ mint ew_int_ key (preset, pin org)│                                       │               │
  │                           │ POST /v1/partners/ever-works/engagements (signed, Idempotency-Key) ─────►│               │
  │                           │                                   │ customer(ew refs)+engagement(provider=sample-agency)       │
  │                           │                                   │──POST /machines ─────────────────────►│               │
  │                           │◄──201 {engagement, instances}─────│ store key; create EW webhooks v2      │               │
  │                           │ create Agent(kind=managed, scope W)│ (task.*, inbox.*, agent.*, work.*)    │               │
  │◄─"Jolt is being set up"───│                                   │ ask for GitHub App on W's repo ───────────────────────►│ (via EW inbox)
  │ install jolt-crane-ever on repo ───────────────────────────►│ setup callback → route(repo)          │               │
  │                           │◄─PATCH managed-agents/:id {ready}─│ instance ready; kickoff brief ────────────────────────►│ writes brief
  │ create task T, assign Jolt│                                   │                                       │               │
  │──────────────────────────►│ task.created / assignee.added ───►│ Event(tracker.issue_assigned)         │               │
  │                           │◄─POST /tasks/T/comments "On it"───│ instant ack (≤2 s)                    │               │
  │                           │◄─POST /tasks/T/transition in_progress                                     │               │
  │                           │                                   │ meter working → usage buckets         │               │
  │                           │                                   │ GitHub: draft PR → mark_ready approval ───────────────►│ approves
  │                           │◄─POST /links (PR) + comment ──────│                                       │               │
  │                           │◄─POST /tasks/T/transition in_review                                       │               │
  │                           │◄─POST …/usage (6-min units) ──────│ hourly                                │               │
  │ merges PR, moves T → Done │ task.transitioned(done) ─────────►│ task closed; instance idle            │               │
  │                           │ Stripe meter → monthly invoice    │ daily reconciliation; monthly settlement → provider payout
```

### 3.11 Acceptance criteria (Ever Works)

1. On an Ever Works test instance, an owner enables Jolt (Sample Agency) for a Work; within 15 minutes the façade agent is `active`, shows "operated by Sample Agency", the integration key exists only in Ever Ops's store, and Ever Ops's webhooks v2 subscription receives `task.*` events for the pinned org only.
2. Assigning a task to the managed agent produces the ack comment ≤ 5 s (p95) and a transition to In progress; private tasks never reach Ever Ops.
3. Rename and extra instructions update the façade agent and the next task's context (diary shows the change); chat identities outside EW keep the agent's own name.
4. Hour cap reached → instance `waiting`, EW shows "weekly cap reached"; no usage beyond the cap is pushed.
5. Usage pushed per closed hour with idempotency; re-pushing the same bucket changes nothing; the daily reconciliation report shows zero difference over a 7-day test with injected failures.
6. Disable revokes the key (a call with it returns 401), stops the instance, deletes Ever Ops's subscriptions and archives per architecture §4.4.
7. The customer cannot open a terminal, see instructions files, see the machine or change the model of a managed agent (UI and API tests).
8. Enabling a team (Jigsaw Squad) creates one EW Team with all agent members, one cap, one usage line per team-hour.

---

## 4. Identity: the e-mail link, Ever ID and other issuers; Ever Platform

### 4.1 The e-mail link, Ever ID and other issuers

Every installation signs people in by a **link sent to their e-mail address** (sessions per origin). **Ever ID** is
offered beside it ("Continue with Ever ID") for customers who already live in Ever products (Ever Works, Gauzy, Teams):

- **Ever Ops is itself the OpenID Connect relying party** of every issuer it lists. `EVER_OPS_OIDC_ISSUERS` (web origin)
  and `EVER_OPS_OIDC_ADMIN_ISSUERS` (admin origin) hold `<id>|<issuer url>|<client id>` entries in button order, with the
  ids `ever_id` and `rauthy` (a self-hosted installation's own identity provider). The `(issuer, sub)` pair is stored as
  a linked identity on the Ever Ops user.
- Ever ID project **`ever-ops`** in the Ever ID instance (`auth.ever.co` in production):

| Client | Type | Redirect URIs | Post-logout | Notes |
|---|---|---|---|---|
| `ever-ops-app` | Web, authorization code + **PKCE**, confidential (SSR server holds the secret), `id_token_userinfo_assertion = true` | `https://ops-app.ever.co/auth/ever-id/callback` (+ `ops-stage.`, `ops-dev.`) | `https://ops-app.ever.co/` | scopes `openid profile email offline_access urn:zitadel:iam:org:project:id:<ever-ops-project-id>:aud urn:zitadel:iam:user:resourceowner` |
| `ever-ops-admin` | Web, code + PKCE, confidential | `https://ops-admin.ever.co/auth/ever-id/callback` (+ stage/dev) | `https://ops-admin.ever.co/` | **Ever Ops staff only** — provider staff and operators sign in on `ops-app.ever.co` with `ever-ops-app`; requires MFA (`amr` contains `mfa`/`otp`/`user` + second factor) — the admin refuses tokens without it; Ever Ops's own TOTP/WebAuthn stays as the second gate per architecture §12 P7; staff roles are **not** taken from Ever ID claims |
| `ever-ops-cli` | Native, device authorization grant | — | — | operator sign-in from the CLI (not built: there is no Ever Ops command line yet, and the maintenance tool `ever-ops-admin` has no sign-in) |

Validation on Ever Ops's side: issuer exact match, `aud` contains the client id, `email_verified = true` required (Ever
ID lets unverified e-mails finish OIDC — refuse with a clear "verify your e-mail at Ever ID" page), `nonce`, PKCE verifier, JWKS cached 10 min with kid-miss refresh. Sessions: Ever Ops's own (Ever
auth crate), cookie per origin (`m.` / `ops-admin.`), refresh token stored server-side encrypted for back-channel needs
only.

Roles: **none** are taken from Ever ID. Customer roles (`owner`/`member`/`viewer`), provider roles (the data-model
`provider_role` enum `provider_owner`, `provider_admin`, `operator`, `provider_billing`, plus the `supervised` flag
on operators in training) and Ever Ops staff scopes live in **Ever Ops's** database (security spec §6.2.1). Second factor:
TOTP required for `provider_owner` / `provider_admin` / `provider_billing` and all staff, operators per provider
policy, optional for customers; identity linking by verified e-mail is automatic only for domain-verified orgs, else
staff-confirmed. No ZITADEL project roles are used.

### 4.2 Organization mapping

- Ever Ops's customer `organizations` has `ever_id_org_id` (nullable) and `ever_platform_org_id` (nullable).
- First sign-in of a user without a membership → onboarding creates a customer organization; if the user signed in
  with Ever ID and the token has a `resourceowner` org that is a real company org (not the default personal org), it
  is stored as `ever_id_org_id`.
- If the user belongs to an Ever Platform org (`GET https://api.ever.co/v1/orgs` with the user's Ever ID token), onboarding offers "use <Org> from your Ever account" and links `ever_platform_org_id`;
  nothing is created at Ever Platform by Ever Ops.
- An Ever Works tenant mapped through §3.4 and an Ever ID user from the same company converge on one organization
  when the EW enable call carries `ever_id_sub` of a user who already owns an Ever Ops customer organization (Ever Ops asks
  before merging).
- **Provider organizations** (agencies) are separate from customer organizations; a person may belong to both (e.g.
  a Sample Agency engineer who is also a customer elsewhere) and switches context explicitly in the app.

### 4.3 Ever Platform modules: use / not use

| Module (api.ever.co) | Use? | Why |
|---|---|---|
| Ever ID OIDC (ZITADEL) | **Yes, as a federated login** | Ever customers keep one identity |
| `/v1/me`, `/v1/orgs` | **Yes, read-only, for Ever ID users** | profile picture, org suggestion |
| `/v1/products` registry + app launcher | **Optional** (register "Ever Ops" so Ever users see it in the Ever launcher) | cross-brand convenience |
| Events catalogue (`/v1/events/catalog`) | **No** | no Ever product consumes Ever Ops's event schemas |
| Entitlements (`ever.entitlement.v1` documents) | **No** | Ever Ops's ledger is the truth for hours |
| Billing claims, checkout/portal sessions | **No** | built for Ever product subscriptions; Ever Ops has no commerce — hours are bought on Ever Now (or through Ever Works for its channel) |
| Organization API keys | **No** | Ever Ops has its own scoped keys (Ever auth crate) |
| Connect / instances / stats | **No** | not relevant to a managed service |
| Seats | **No** | agents are not seats here either |

### 4.4 Acceptance criteria (identity)

1. Sign-in on `ops-app-stage.ever.co` with an Ever ID stage account creates/links the customer organization; unverified e-mail is refused with the explanatory page; the same person can later sign in by magic link and lands in the same account (linked identity — automatic when the org's domain is verified, else after staff confirmation).
2. `ops-admin.ever.co` refuses a valid Ever ID token without MFA, and still asks for Ever Ops's own second factor; no role is derived from Ever ID claims.
3. Logout ends the Ever Ops session and (when ticked) the Ever ID session; back-channel logout from Ever ID ends the Ever Ops session within 60 s.
4. A provider staff member and a customer user are distinct memberships of the same person; switching context is explicit and audited.

---

## 5. Gauzy / Ever Teams — through Ever Now's Gauzy connector

Gauzy is **not** an Ever Ops system of record and **Ever Ops never calls Gauzy**. The
**Gauzy connector lives in Ever Now** as a **seller-level integration for every seller**: sold slots and
delivered hours become Gauzy time logs and invoices in the seller's own Gauzy organization, one feed per seller. For
profiles linked to Ever Ops, **Ever Ops only reports minutes to Ever Now** — the daily usage reports of §1.8 are the
time-record feed. Consequences:

- **No direct sample-agency.example.com ↔ Gauzy sync**, and by default no Ever Ops → Gauzy writes (only Ever Now
  writes). An Ever Ops → Gauzy path is only an **optional, provider-configured connector for direct (non-Now)
  engagements** (flags `gauzy.sync` / `timesheets.sync_gauzy`, off by default, same model mapping as §5.1), never for
  Ever Now engagements.
- A **direct (non-Now) Ever Ops engagement has no Gauzy sync** unless the provider connects its own Ever Now seller
  workspace (hosted, or self-hosted Ever Now) and lets Ever Now's connector carry it; otherwise the provider uses
  Ever Ops's usage statement export (`GET /v1/provider/{provider}/usage-statements.csv?from&to`, api-spec §5A.6 — engagement, instance/member,
  day, billable minutes, task refs, diary link) or the `usage.reported` webhook (§2A.4) to feed its own tools.
- Ever Ops's metering, usage reports and payout statements never depend on Gauzy.

A seller enables the connector in its Ever Now seller workspace for its own Gauzy organization. The rest of this section
is the **reference mapping for Ever Now's connector** (owned by `ever-co/now`; the Ever Ops side is §5.2's feed), with
the example agency's names.

### 5.1 Model mapping (in the seller's Gauzy tenant; example: organization "Sample Agency")

| Ever Now / Ever Ops fact (for one seller) | Gauzy | API | Notes |
|---|---|---|---|
| the seller | Organization "Sample Agency" (existing) | — | `Tenant-Id`, `Organization-Id` headers on every call |
| buyer (with a purchase from this seller) | **Organization Contact** (`contactType: CLIENT`) | `POST /api/organization-contact`, `PUT /api/organization-contact/:id` | name, primary e-mail of the owner, currency, `budgetType: hours`; only this seller's buyers are mirrored |
| engagement (one per buyer × profile, as reported by Ever Ops) | **Organization Project** (linked to the contact) | `POST /api/organization-projects` | name "<Customer> — <Agent/Team>", billing `RATE`, currency, `public: false` |
| agent **instance** (from the usage report's `instance_ref`) | **Employee** with a technical **User** (`firstName` = agent first name, `lastName` = "(AI) <customer-slug>", e-mail `gauzy+<instance-short-id>@agents.sample-agency.example.com` (seller-branded domain) or `…@ops-agents.ever.co`, no password, never invited) | `POST /api/employee` | `billRateValue` = the **price paid** on Ever Now, `billRateCurrency`, `isTrackingEnabled = false`, `allowManualTime = true`; tag **`ai-agent`** + job title = agent title |
| human engineer / team human member | existing Employee | — | unchanged |
| operator time | existing Employee (operator), tracked in Ever Teams desktop timer against the engagement project | — | routine supervision is not invoiced — project task "Supervision (internal)" marked non-billable |
| billable minutes (per instance per day, from the usage report) | **Time Log** `logType: MANUAL`, `isBillable: true` | `POST /api/timesheet/time-log`, `PUT /api/timesheet/time-log/:id` | §5.2; team engagements: one log per member instance plus a zero-price informational log for the team-minute total |
| task | — (no Gauzy Task) | — | the ticket refs of the report go in the time-log description |
| seller invoice (what Ever Now settled for this seller, if the seller wants Gauzy invoices) | **Invoice** `invoiceType: BY_EMPLOYEE_HOURS` | `POST /api/invoices` | §5.4 |

Instance archive (reported by Ever Ops) → employee `PUT /api/employee/:id` `isActive = false` (never deleted; time logs
must stay).

### 5.2 Time-record feed (Ever Ops side) and time-log writes (Ever Now side)

**Ever Ops side — the only part that belongs to Ever Ops.** The daily **usage report** (§1.8) is the time-record
contract: per engagement per day, minutes per instance (and per member / team rollup), **rounded to the nearest 6
minutes, half-up, per instance per day**, ticket refs and the diary link per instance, revisions for late
events, signed adjustment lines with reasons. Ever Ops adds nothing Gauzy-specific to it and holds no Gauzy credential.

**Ever Now side (reference):**

- One time log per **instance × day** from each acknowledged report revision, `duration = billable minutes`,
  contiguous representation inside the day starting at the instance's first working minute (logs of one employee never
  overlap — Gauzy splits/removes overlapping logs of the same employee), `projectId` = engagement project,
  `organizationContactId`, `description = "[cn:<report_id>:<instance_ref>] <ticket refs> — <titles ≤ 120 chars>"`,
  `reason` = "Ever Ops meter", `source` omitted (never `DESKTOP`/`BROWSER`),
  `isBillable = true`.
- **Idempotency:** Gauzy's create endpoint has no idempotency key; the connector keeps a sync map (entity, our id,
  Gauzy id, payload hash), queries the day's logs and matches the tag before creating (found → adopt; not found →
  create); a new report revision → `PUT` with the new duration; a day that drops to 0 minutes → `DELETE` (Gauzy
  soft-deletes; this is the seller's own record). Older logs tagged `[et:…]` / `[cm:…]` are adopted as aliases.
- **Rate:** ≤ 2 requests/s, burst 5; on 429/5xx exponential backoff (1 s → 5 min, 8 tries), then parked with a notice
  to the seller.
- **Auth:** a dedicated Gauzy service user in the seller's organization with a
  role limited to timesheet/contacts/projects/invoices, credentials in Ever Now's secret store, entered by the seller in
  Ever Now's console.

### 5.3 What Gauzy and Ever Teams show

Ever Teams (which runs on the Gauzy API) shows each agent instance as a team member "Jolt (AI) · acme" with daily
timesheets; operators see their supervised instances next to themselves. The Ever Ops customer app's work diary remains
the customer-facing view; Gauzy is the seller's back-office record.

### 5.4 Invoices in Gauzy (Ever Now's connector)

Buyers' receipts and invoices for Ever Now purchases are **Ever Now's** documents; Ever Ops issues no customer invoices
(Now-vs-Ops boundary). A seller that wants its own Gauzy invoices (e.g. Sample Agency's back office) gets them from Ever Now's
connector, built from what Ever Now settled for that seller and the acknowledged usage reports — **DRAFT only, never
auto-sent**, reviewed by the seller's finance staff in Gauzy. **No Gauzy invoice is ever produced from Ever
Ops.** Direct (non-Now) engagements are invoiced by the provider outside Ever Ops from Ever Ops's usage statement.

### 5.5 Reconciliation report

Ever Ops's part: per provider, a daily report of **usage reports sent vs acknowledged by Ever Now** (engagement, day,
revision, minutes, ack time, rejection reason), shown in the provider console (`/provider/usage/reports`) and to Ever Ops
staff, with an alert when a day stays unacknowledged > 24 h. Ever Now's connector reconciles acknowledged minutes
against Gauzy time logs per seller (target: zero differences) — the two reports together prove Ever Ops meter = Ever Now
records = Gauzy.

### 5.6 Sequence: delivered hours → Gauzy (an Ever Now engagement)

```
Meter (Ever One runtime) → Ever Ops worker          Ever Now (usage API + Gauzy connector)   Gauzy (the seller's organization)
  │ meter events (state changes, 60 s ticks)            │                                              │
  │──► billable minutes per instance per day             │                                              │
  │ day close: usage.report (v1)      ──────────────►│ ack; draw down hours; settle                 │
  │                                                      │ connector: GET logs (tag lookup) ───────────►│
  │                                                      │            POST/PUT time-log [cn:report] ───►│
  │ late meter event → rev 2 (adjustment) ──────────────►│ ack; PUT time-log with new duration ────────►│
  │ daily: sent vs acknowledged report (Ever Ops side)   │ daily: acknowledged vs Gauzy (Ever Now side) │
```

### 5.7 Gauzy API notes for the connector

- Gauzy has no employee type for an AI agent: use the tag `ai-agent` and the job title.
- The time-log `source` has no value for an AI agent: omit it, never claim `DESKTOP` or `BROWSER`.
- `POST /timesheet/time-log` takes no idempotency key: look the day's logs up by tag first (§5.2).
- Use a service user of the seller's organization with a limited role.

### 5.8 Acceptance criteria (Gauzy via Ever Now)

1. Ever Ops side: a week of synthetic meter data for 3 instances of one provider produces daily usage reports whose minutes equal Ever Ops's billable minutes per instance/day; every report is acknowledged by `fake-ever-now`; a late correction produces a new revision, never a second report for the same revision; **no Ever Ops process holds a Gauzy credential or opens a connection to a Gauzy host** (egress NetworkPolicy + a test that fails if one is configured).
2. Ever Now side (tested in `ever-co/now`): those reports become time logs that sum exactly to the reported minutes, re-runs create no duplicates, revisions update the existing log.
3. A direct engagement produces no Gauzy write anywhere; its usage statement export carries the same numbers.

---

## 6. Outside marketplaces (Upwork)

- A person's profile may carry an Upwork link (`people.upwork_url`), shown as "Hire Us on Upwork" beside "Hire on Ever
  Now". Contracts, time tracking and billing on that marketplace stay there; Ever Ops calls no Upwork API.
- An engagement that started there is a **direct engagement** (`channel = direct`, pool kind `direct`,
  `direct_source = 'upwork'`): **operations only** — Ever Ops meters, keeps the diary and produces the usage statement;
  **no money moves in Ever Ops**. The provider's Ever One usage is charged at cost on its payout statement or usage
  invoice, and the client accepts the Ever Ops customer terms because Ever Ops processes their data.
- Hours a person worked and billed elsewhere can be recorded in `external_hours`, for reporting only.

---

## 7. Cross-cutting

### 7.1 Engagement `channel` and hours-pool kind

`engagements.channel ∈ {ever_now, ever_works, direct}` (where it came from, as in the metering spec; `direct`
covers the provider's own clients, agency hand-offs — with the `ref` of the hand-off, §2A.2 — and clients of an outside marketplace, §6). The engagement's hours pool has the matching kind: `ever_now` (purchases imported from Ever Now), `ever_works`
(metered and pushed to Ever Works' usage line) or **`direct`** (no balance and no money — a usage statement only; the
provider collects outside Ever Ops). **Ever Ops issues no customer invoices**: the buyer's documents are Ever Now's receipts, Ever Works' invoices or the provider's own
invoices, plus Ever Ops's **usage statement** (hours only). Meter, diary and usage reports are the same for every
channel; only who receives them differs (Ever Now's usage API, Ever Works' usage push, or the provider's statement).
Minute pools of kind `ever_now_slot` exist only as purchases imported from Ever Now (`time.slot_won`, keyed by `slot_id`,
valid until Ever Now's `expires_at`).

### 7.2 Catalogue sync status

Provider console `/provider/catalogue/<slug>` and Ever Ops admin `ops-admin.ever.co/catalogue/<provider>/<slug>` show per
channel (Ever Now, Ever Works): desired vs observed operational facts, the **mirrored listing attributes** with
`read_at`, pending listing pushes, last sync, errors, "sync now". Every sync write is an `audit_events` row
(`catalog.sync.<channel>.<field>`, with `provider_id`).

### 7.3 Observability

Metrics (prefix `ever_ops_`, registered in [`observability-spec.md`](observability-spec.md); label `provider_h` instead of a raw id): `sync_ever_now_ops_total{op,result,provider_id}`, `ever_now_listing_pushes_total{result}`,
`ever_now_mirror_age_seconds` (max), `ever_now_webhooks_total{type,result}`,
`usage_reports_total{result=sent|acknowledged|rejected|failed}`, `usage_report_ack_lag_seconds`,
`usage_report_revisions_total{reason}`, `operator_slots_published_total{provider_id}`,
`trial_applications_mirrored_total{decision}`, `payout_statements_total{status}`,
`everworks_partner_requests_total{op,result}`, `everworks_usage_push_total{result}`, `everworks_reconcile_diff_minutes`,
`activation_tokens_total{state}`, `handoff_tokens_total{state}`, `provider_webhook_deliveries_total{event,result}`.
Alerts: a usage report unacknowledged > 24 h (critical: payouts and refunds depend on it); Ever Now webhook signature
failures > 0.1/s (warn); listing mirror older than 1 h for a listed profile (warn); EW usage push failures > 0 for 1 h
(critical: revenue); EW reconciliation diff ≠ 0 for 24 h (warn); provider webhook endpoint disabled (warn, provider).

### 7.4 Test strategy

- Contract fixtures: Ever Now webhook deliveries (Standard Webhooks signed with a test secret per provider workspace)
  for every event in §1.6, validated against the Appendix A schemas, with and without the optional fields; **seller-workspace API** request/response pairs for
  account creation, operational-fact push, listing-attribute push and read-back, operator-slot publication, trial
  decision relay; **usage-report API** pairs (report, revision, adjustment, ack, rejection); EW webhooks v2 envelopes
  for every type in §3.6.
- Fakes: `fake-ever-now` (axum: seller-workspace API, usage-report API with acknowledgements, trial endpoints, embed
  API, signed webhooks with `managed_by`/`provider_id`/scheduled start/trial flag, `listing.updated`), `fake-everworks`
  (integrations v1 subset + webhooks), `fake-agency-site` (a static page reading `fake-ever-now`'s embed API, a server
  calling `/v1/provider/{provider}/leads`, receiving lead webhooks). The first is `crates/plugins/evernow-fake`
  (seller workspace, sale events, `listing.updated`, usage reports and payouts; no trial or embed routes); the other two are not
  built. Gauzy fakes belong to Ever Now's connector tests (§5.8).
- Runs against a test installation: an Ever Now test seller workspace, a Stripe test-mode card and two test providers
  to prove isolation; a self-hosted Ever Ops test instance with its own workspace credentials; an Ever Works test tenant.

---

## 9. Acceptance summary

| Integration | Done when |
|---|---|
| Ever Now | §1.12 1–11 pass, including a sale of a linked profile fulfilled end to end with its usage reports acknowledged and its payout statement produced, one team sale and one trial slot |
| Agency sites | §2A.5 1–4 pass (sample-agency.example.com and a test agency read Ever Now only; a directly integrating test site hands off to the direct door) |
| Ever Works | §3.11 1–8 pass |
| Identity | §4.4 1–4 pass |
| Gauzy (via Ever Now) | §5.8 1–3 pass; zero-difference reconciliation (Ever Ops reports sent = acknowledged; Ever Now acknowledged = Gauzy) |
| Outside marketplaces | an engagement with `direct_source = upwork` is metered as a direct engagement with its usage statement |

---

## Appendix A — JSON Schemas of the Ever Now payloads Ever Ops consumes

*The contract of this design. The schemas of the events Ever Now really sends, and its own
fixtures, are in `crates/contracts/evernow/fixtures/events/`; [`now-sync-spec.md`](now-sync-spec.md) §1 lists the
differences.*

### A.1 Purchase — `time.slot_won`, schema version 2 (auction, buy-now, block and paid trial sales)

Fee fields live inside `price_paid{}`; the identity hint for activation is `buyer_email`; `risk{}` is required on the paid trial sale.

```json
{
  "$schema": "https://json-schema.org/draft/2020-12/schema",
  "$id": "time.slot_won.v2",
  "type": "object",
  "required": ["schema_version", "sale", "slot_id", "sale_type", "seller", "seller_handle", "buyer",
               "amount_minor", "currency", "escrow", "slot", "kind", "pricing_mode", "price_paid"],
  "properties": {
    "schema_version": { "const": 2 },
    "sale": { "type": "string", "description": "capture reference, the dedupe key" },
    "auction": { "type": "string", "description": "auction sales only (existing)" },
    "slot_id": { "type": "string", "description": "p_auction.slot.id — key for reports, refunds, payouts" },
    "sale_type": { "enum": ["auction", "buy_now", "trial"] },
    "seller": { "type": "string" }, "seller_handle": { "type": "string" },
    "workspace_id": { "type": ["string", "null"] },
    "buyer": { "type": "string", "description": "Ever account id (identity hint)" },
    "buyer_handle": { "type": ["string", "null"] },
    "buyer_email": { "type": "string", "format": "email", "description": "revealed to the seller at settlement" },
    "buyer_name": { "type": ["string", "null"] }, "buyer_company": { "type": ["string", "null"] },
    "amount_minor": { "type": "integer" }, "currency": { "type": "string", "pattern": "^[A-Z]{3}$" },
    "escrow": { "type": "boolean" },
    "slot": { "type": "object", "required": ["start", "end"],
              "properties": { "start": { "type": "string", "format": "date-time" },
                              "end": { "type": "string", "format": "date-time" } } },
    "kind": { "enum": ["human", "agent", "team"] },
    "pricing_mode": { "enum": ["whole_period", "per_minute"] },
    "price_paid": { "type": "object",
      "required": ["amount_minor", "buyer_fee_minor", "total_charge_minor", "seller_fee_minor", "net_minor", "currency"],
      "properties": { "amount_minor": { "type": "integer" }, "buyer_fee_minor": { "type": "integer" },
                      "total_charge_minor": { "type": "integer" }, "seller_fee_minor": { "type": "integer" },
                      "net_minor": { "type": "integer" }, "list_price_minor": { "type": ["integer", "null"] },
                      "discount_bps": { "type": ["integer", "null"] }, "currency": { "type": "string" } } },
    "block_hours": { "type": ["integer", "null"] },
    "pool_id": { "type": ["string", "null"] }, "pool_minutes": { "type": ["integer", "null"] },
    "scheduled_start": { "type": ["string", "null"], "format": "date-time" },
    "starts_kind": { "enum": ["operator_slot", "instant", "auction_slot"] },
    "expires_at": { "type": ["string", "null"], "format": "date-time" },
    "first_purchase": { "type": "boolean", "description": "first purchase of this buyer from this workspace" },
    "managed_by": { "enum": ["ever-ops", null] },
    "provider_id": { "type": ["string", "null"], "description": "Ever Ops provider ref, by value" },
    "ever_ops_link": { "type": ["object", "null"],
                       "properties": { "instance_url": { "type": "string" }, "kind": { "enum": ["agent", "team", "human"] },
                                       "ref": { "type": "string" } } },
    "team_id": { "type": ["string", "null"], "description": "the team handle" },
    "members": { "type": "array", "items": { "type": "object",
                 "properties": { "handle": { "type": ["string", "null"] }, "kind": { "enum": ["human", "agent"] },
                                 "operated": { "type": ["boolean", "null"] }, "role": { "type": "string" },
                                 "rate_minor": { "type": ["integer", "null"] } } } },
    "billing_mode": { "enum": ["per_member", "team_rate", null] },
    "engagement_ref": { "type": ["string", "null"], "description": "from an Ever Ops 'buy more' link" },
    "trial_application_id": { "type": ["string", "null"] },
    "risk": { "$ref": "#/$defs/risk" }
  },
  "allOf": [
    { "if": { "properties": { "managed_by": { "const": "ever-ops" } }, "required": ["managed_by"] },
      "then": { "required": ["workspace_id", "provider_id", "ever_ops_link", "buyer_email", "pool_id", "pool_minutes",
                             "scheduled_start", "expires_at", "first_purchase"] } },
    { "if": { "properties": { "sale_type": { "const": "trial" } } },
      "then": { "required": ["trial_application_id", "risk"] } }
  ],
  "$defs": { "risk": { "type": "object", "required": ["radar_outcome", "card_country", "card_fingerprint_hash"],
    "properties": { "radar_outcome": { "enum": ["normal", "elevated", "highest", "not_assessed", "unknown"] },
                    "card_country": { "type": "string", "pattern": "^[A-Z]{2}$" },
                    "card_fingerprint_hash": { "type": "string",
                      "description": "the peppered instrument digest, never Stripe's raw fingerprint" } } } }
}
```

### A.2 Trial application — `trial.applied`, `trial.approved`, `trial.declined`, `trial.expired`, schema version 1

The application is read and decided through the seller-workspace API (`GET /v1/seller-workspace/trial-applications?status=`,
`POST …/trial-applications/{id}/decision`, with a relay message); `risk` is present when a card was verified
at application.

```json
{
  "$id": "trial.events.v1",
  "type": "object",
  "required": ["schema_version", "application_id", "status", "seller_handle", "workspace_id", "kind", "buyer",
               "buyer_email", "work_email", "company", "company_key", "what_they_want_to_do", "created_at"],
  "properties": {
    "schema_version": { "const": 1 },
    "application_id": { "type": "string" },
    "status": { "enum": ["applied", "approved", "declined", "expired"] },
    "seller_handle": { "type": "string" }, "workspace_id": { "type": "string" },
    "provider_id": { "type": ["string", "null"] }, "ever_ops_link": { "type": ["object", "null"] },
    "kind": { "enum": ["agent", "team"] },
    "requested_members": { "type": "array", "items": { "type": "string" }, "description": "teams: the members asked for" },
    "buyer": { "type": "string" }, "buyer_email": { "type": "string", "format": "email" },
    "work_email": { "type": "string", "format": "email" }, "company": { "type": "string" },
    "company_key": { "type": "string", "description": "registrable domain of the work e-mail" },
    "website": { "type": ["string", "null"], "format": "uri" },
    "repo_urls": { "type": "array", "items": { "type": "string", "format": "uri" } },
    "tools": { "type": "array", "items": { "type": "string" } },
    "what_they_want_to_do": { "type": "string", "maxLength": 2000 },
    "proposed_start": { "type": ["string", "null"], "format": "date-time" },
    "scheduled_start": { "type": ["string", "null"], "format": "date-time", "description": "approved only" },
    "fee": { "type": "object", "properties": { "amount_minor": { "type": "integer" }, "currency": { "type": "string" } },
             "description": "approved only; the configured trial fee (default 900)" },
    "pay_by": { "type": ["string", "null"], "format": "date-time" },
    "decided_by": { "enum": ["console", "workspace_api", null] },
    "reason": { "type": ["string", "null"] },
    "risk": { "type": ["object", "null"], "description": "present when a card was verified at application" },
    "created_at": { "type": "string", "format": "date-time" }
  }
}
```
