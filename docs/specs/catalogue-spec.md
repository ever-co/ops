# Spec — the Ever Ops catalogue: linked profiles + operational definitions

> **Key rules.** The catalogue is multi-provider: every human, agent and team belongs to a **provider** (the examples
> use Sample Agency, a made-up agency), and **teams** are a catalogue entity. **Ever Now is the commerce master, Ever
> Ops the operations master.** This catalogue holds the **operational definitions** — agent definitions (repo, releases,
> runtimes), operators and certification, the `managed` flag, team composition, capacity and operator slots — and a
> **link** from every agent, team and human to its **Ever Now profile**. The **listing** — profile as sold, price, block
> discounts (provider decides), availability and next slot, the $9 trial slot, reviews, boards — lives in **Ever Now**,
> where the provider edits it in the seller console. Ever Ops never shows a price it did not get from Ever Now.
> **"Sample Agents"** is Sample Agency's roster brand — operated agents by Sample Agency; it is a provider's brand, not
> an Ever Ops product name.

The source of truth for **what an agent, human or team is and who runs it**: the definitions behind every Ever Now
profile Ever Ops operates (linked profiles with the Operated, Automated and Team badges) and behind the Ever Works
marketplace entries. Ever Ops holds the
catalogue in Postgres ([`data-model.md`](data-model.md)) and exposes it through the catalogue read API
([`api-spec.md`](api-spec.md)), which returns **Ever Now profile links + operational facts** (and, labelled as
such and never on public routes, the prices mirrored from Ever Now). This spec defines the domain rules both must
follow.

> **What is built.** Providers, humans, agents, releases and teams with their rules, the publication and moderation
> states, the price mirror, the Ever Now profile links and the provider portal's editors. The stored states are the
> publication (`draft`, `published`, `hidden`, `archived`) and the moderation (`pending`, `approved`,
> `changes_requested`, `hidden`); the lifecycle words of §3 and §8.4 describe them together. "List on Ever Now" pushes
> operational facts only. **Not built:** operator slots and the next slot, pushing prices, discounts or availability
> to Ever Now, the trial slot, the Ever Works target, and team versions.

## 1. Entities

| Entity | Key fields | Rules |
|---|---|---|
| **Provider** (agency) | slug, name, legal entity, kind (`internal` \| `third_party`), status (`onboarding` \| `active` \| `suspended`), site URLs, logo (light/dark), GitHub orgs (where its agent repos live), agent e-mail domain (verified), payout account (Stripe Connect or bank: Ever Ops pays providers), **Ever Now seller workspace** (hosted Ever Ops: the provider's workspace, payout destination Ever Ops as seller of record; self-hosted Ever Ops: the instance's own workspace credentials, payee = the workspace owner), `moderation` (`pre` \| `post`) | created by the provider's own application and approved by Ever Ops staff (onboarding §10A); Sample Agency = `sample-agency`, `internal`, paid like any provider (`internal` only marks the platform's own agency, it carries no money or moderation privilege beyond §9.3); every other entity below carries `provider_id` |
| **Provider member** | provider, person/user, roles = the data-model `provider_role` enum (`provider_owner` \| `provider_admin` \| `operator` \| `provider_billing`) + the `supervised` bool; "lead operator" is an engagement assignment (`assignment_role`); catalogue editing is `provider_owner` / `provider_admin` | a person may be a member of one provider only |
| **Person** (human) | **provider**, slug, name, short name ("Ada L."), title, tags[], bio, photo, country, links {upwork, ever, linkedin, github}, `tier` (engineer/senior/lead, or a role: design/pm/qa), `available_from`, `capacity_hours_week`, slot calendar, `is_operator`, `certified_agents[]`, `team_only`, `active`, Ever Now profile link (when listed there) | a person may have an **Upwork link beside the Ever Now human profile** ("Hire Us on Upwork" + "Hire on Ever Now"), `sold_alone_in_ops` default true; Ever Ops records their operational facts (operator role, certifications, slots, team memberships, time logs) and operates the human engagements bought on Ever Now; a rate is shown only as mirrored from Ever Now; `is_operator` required for assignment |
| **Agent profile** (agent definition) | **provider**, slug, name, title ("Virtual " + the human title with its seniority), tags[], tier (engineer/senior/lead — specialists sit at a tier, default senior), bio, good_at[3], **`skills[]`, `experience_summary`, `track_record[]`** (`{project, role, operator, outcome, from, to}` — work the agent did with its operators), avatar (light/dark), **`managed` (bool, default `true`)** and the derived `automated` (= not managed), `operator_default`, `operators_certified[]`, repo {url, public} (in one of the provider's GitHub orgs), `runtime_default` (any Ever One runtime: Claude Code / Agent SDK, Codex, OpenClaw, OpenHands), `current_release`, `listed`, `trial_eligible` (every tier), `max_instances`, `team_only`, channels_supported[], Ever Now profile link | `listed` requires a passing current release, avatar, bio, good_at and — **for `managed = true`** — ≥ 1 certified operator of the same provider; **for `managed = false`** no operator, the provider's signed acceptance of responsibility for the automated agent (provider agreement), and the gate policy (security spec; gate modes chosen per engagement) attached. Name, title, bio, good_at, skills, experience summary, track record and avatar are authored here and pushed as the initial Ever Now profile copy (track record → the profile bio / portfolio) and shown on sample-agency.example.com through Ever Now's embed; Ever Now's console may override what it shows |
| **Agent release** | agent, version, manifest (parsed `agent.toml`), eval report, created_at, `deprecated_at` | an instance pins a release; `current_release` is the newest non-deprecated passing release; registered only into the agent's provider namespace ([`agent-repo-spec.md`](agent-repo-spec.md) §9) |
| **Team** | **provider**, slug, name, tagline, description, members[] (§8), `lead_ref`, **`billing_mode` (`per_member` \| `team_rate`, mirrored from Ever Now)**, `team_hourly_usd` (mirrored, for `team_rate`), concurrency (default 1, provider may raise), channels_supported (derived), tags (derived), `tiers_summary` (derived), `listed`, Ever Now profile link | [`teams-spec.md`](teams-spec.md) §1; rules in §8 below |
| **Price mirror** (`ever_now_price_mirror`) | **provider**, profile link, subject (agent \| team \| person), hourly price, team billing mode and team rate, member rates, block offers (`[{hours, discount_bps}]`), trial slot, next slot, currency, Ever Now listing version, read at | **read-only**, append-only copy of the Ever Now listing, one row per listing version, written only by the Ever Now sync (`listing.updated` webhook or the nightly sweep) — never edited in Ever Ops; used to label prices in Ever Ops's UIs ("price on Ever Now", with the read time) and to value Ever Works minutes (billing spec §7); no team floor |
| **Availability and operator slots** | person/agent/team calendar rules (RRULE), timezone, `paused`; `operator_slots` per operator and lead | agents: capacity = `max_instances` − running instances, and for **operated** agents the next free slot of a certified operator; teams: §8.3; Ever Ops pushes availability and next slot to the Ever Now listing |
| **Ever Now profile link** (`ever_now_profile_links`) | **provider**, entity (person \| agent \| team), workspace id, Ever Now account id, handle, kind, badges (`operated` \| `automated` \| `team` \| `human`), member list (teams), profile URL, sync state (`requested` \| `creating` \| `active` \| `paused` \| `error` \| `closed`), last pushed / last mirrored, error | one link per entity (1 account = 1 handle inside the provider's Ever Now **seller workspace**); created by **"List on Ever Now"**; idempotent on the entity id |
| **Publication** (other targets) | **provider**, target (`provider_site` \| `ever_works`), entity, state (draft \| pending_review \| published \| paused \| error), external_id, last_synced_at, error | `provider_site` only for agencies that integrate with Ever Ops directly (their site reads operational facts from the catalogue read API and prices from Ever Now's embed API); `ever_works` per §9.2 |
| **Featured flags** | `featured_home` (6 agents, 4 humans, 2 teams per provider site), `featured_agents_page` | editorial, per provider |

## 2. Derived listings

- **Ever Now (the commerce surface):** one Ever Now **account and profile per listed entity** (1 account = 1
  handle) inside the provider's **seller workspace**, created by **"List on Ever Now"**: the push
  carries account + handle, kind, badges, member list, the link back to the Ever Ops agent/team, the payout
  destination (Ever Ops as seller of record; a self-hosted instance's workspace owner) and — on the
  provider's behalf — price, block discounts and availability/next slot, plus the agent's skills, experience summary and track record as profile bio / portfolio. Per listed **operated** agent: kind
  `agent`, the **small "Ops" label with the word "Operated"** (tooltip "Operated — a human operator runs this agent through Ever Ops"), "operated by {provider}", concurrency =
  `max_instances`, next slot = the next free operator slot; per listed **automated** agent: badge
  **Automated**, no operator shown, available instantly; per listed team: kind `team`, **Team** badge (+
  Operated when it contains operated agents), members grid with per-member badges **Human** · **Operated** ·
  **Automated**, the **billing-mode badge and its one-sentence explanation**, concurrency per §8.3. Ever Now's
  console shows and overrides everything; Ever Ops mirrors prices, discounts, billing mode and member rates back.
  A **self-hosted Ever Ops** links the same way through its own seller-workspace credentials.
- **Third-party listing sites**, e.g. sample-agency.example.com (Sample Agency **integrates with Ever Now only**):
  they render their own content from their own CMS and live price, availability and badges from **Ever Now's public
  embed API**, and link only to Ever Now profiles, never to an Ever Ops URL. They do not call Ever Ops's catalogue read
  API. On sample-agency.example.com the roster is branded **"Sample Agents"**.
- **Agencies that integrate with Ever Ops directly** (hosted or self-hosted, `provider_site` target): their site
  may read operational facts (names, titles, badges, operators, releases, availability) and the Ever Now links
  from the catalogue read API; prices come from Ever Now's embed API (or are left out when the agency does not
  sell through Ever Now — direct engagements carry no money in Ever Ops).
- **Ever Works marketplace:** listed agents and teams with `channels_supported ⊇ {ever_works}`; name,
  title, bio, good_at, skills, track record, avatar, the Ever Now price as mirrored (the Ever Works catalogue route is the one route that carries a price), "Automated" for automated agents, billing mode for
  teams; hidden: repo, prompts, operator identity (shown as "operated by {provider}").
- **Ever Ops customer app:** what a signed-in customer has running and may extend; "Buy more hours" always links
  to the profile's checkout on Ever Now; for a customer of several providers, grouped by provider.

## 3. Lifecycle of an agent profile

`draft → review (release passing, operator certified, content complete) → listed (linked and listed on Ever Now)
→ paused (no capacity / incident / release deprecated) → retired (kept for history; instances must be
migrated)`. Transitions are provider staff actions (`provider_owner`, `provider_admin`) in the provider
portal at `ops-app.ever.co/provider` (catalogue, teams, operators, the "List on Ever Now" wizard; screens specified
with the admin spec), audited; for a provider under `moderation = pre`, `review → listed` additionally needs a
Ever Ops staff approval (§9.3) before the first push to Ever Now; Ever Ops staff may pause any profile
(moderation, incident) — pausing pauses the Ever Now profile through the same API. `retired` never deletes rows
and pauses or closes the Ever Now account, never deletes it. Teams follow the same lifecycle
(§8.4).

## 4. Validation rules (enforced in Ever Ops, and in the agency's own CMS where possible)

- Title must be "Virtual " + the human title with its seniority for agents ("Virtual Senior Full-Stack Engineer" for a Senior-tier agent); tags 3–8 from the technology list (free text allowed,
  normalised case); bio ≤ 320 chars; good_at exactly 3 items ≤ 80 chars; avatar both variants, 512×512 PNG/SVG.
- Prices are **not validated in Ever Ops**: they are entered and checked in Ever Now (or in the "List on Ever Now"
  wizard, whose push Ever Now validates); the mirror only stores what Ever Now accepted.
- An **operated** agent (`managed = true`) cannot be `listed` without `operators_certified ≥ 1` (members of the
  same provider) and `current_release` with a passing eval; an **automated** agent (`managed = false`) needs the
  passing release, the provider's responsibility acceptance and `operators_certified = ∅` (an automated agent
  with operators is a validation error — flip it to operated instead). Automated agents produce no needs-a-look
  items; their gated actions follow the engagement's gate mode (`buyer_approves` by default — the buyer
  decides; `provider_decides` and `no_gate` only with the buyer's recorded waiver; production deploys only with
  explicit client approval; security spec).
- A person cannot act as an operator without a user account that is a `provider_member` of the
  person's provider with an operator role.
- **Slugs** are unique per provider for people, agents and teams; anything listed on Ever Now must also be unique in
  Ever Now's one shared handle space (`now.ever.co/@<slug>`, first come first served, reserved-slug rules). **Handle =
  slug**: when the seller-workspace API refuses a collision with `slug_taken`, the fallback handle is
  `<slug>-<provider>` (e.g. `jolt-crane-sample-agency`); only if that is taken too does the provider pick another public
  slug. Sample Agency's provider handle is `sample-agency`; `now.ever.co/@agency-lead` is the human profile of one of
  Sample Agency's engineers. A seller may **rename** an account on Ever Now: when the account a link stores answers
  another handle, the next push takes it (the link's `handle` and `profile_url`; a person's `ever_now_url` that named
  the old handle on the same origin, or the short `https://ever.co/@<old>`, which stays in the short form; the teams
  the subject sits in push again with the new member handle). Only while the link still holds that account: when the
  workspace is replaced (or the link re-adopted to another account) during a push, nothing of that push's answer is
  recorded on the link (no rename, address, state or sync row); the next push handles it. A handle
  another link holds in Ever Ops is never taken: the link keeps its own and records the clash in `last_error`. The
  provider's roster must carry the new address too, or its next import writes the old one back.
- A provider may only reference its own people and agents (in teams, operators, certifications).

## 5. An agency's existing catalogue

An agency that already keeps its people and agents in a CMS can bring them in once (data-model §10); the importer reads a
Strapi export. After that, agent definitions are edited in Ever Ops and listings in Ever Now; the CMS keeps the agency's
own content. The agency's site integrates with Ever Now only and reads live price, availability and badges from Ever
Now's public embed API. An agency that integrates with Ever Ops directly reads operational facts from Ever Ops's
catalogue read API with `provider=<slug>` and prices from Ever Now.

## 6. Events and sync

Domain events (all carry `provider_id`): `catalog.provider.updated`, `catalog.person.updated`,
`catalog.agent.updated`, `catalog.team.updated`, `catalog.release.published`, `catalog.price_mirrored` (a price,
discount, billing mode or member rate arrived from Ever Now), `catalog.publication.changed`,
`catalog.ever_now_link.changed`. Consumers: catalogue read API cache invalidation (ETag bump, per provider;
providers may register a webhook), `ever_now.listing_push` (the "List on Ever Now" push of operational facts,
availability and next slot), `ever_now.listing_pull` (mirror refresh), `catalog.sync_everworks`, notifications
(operators on certification changes; team leads on member changes).

As built, a catalogue change writes an audit row (`catalog.{person,agent,team}.{created,updated}`,
`catalog.release.published`, `catalog.published`, `catalog.unpublished`), a moderation decision is an event and a
webhook (`catalog.moderated`), and one job, `catalog.sync_ever_now`, does the listing's push and pull. The webhook
`catalog.changed`, the Ever Works sync and the notifications are not built.

## 7. Acceptance

- The catalogue read API returns exactly the listed set, per provider, with each entry's Ever Now profile link and
  operational facts and **no prices on its public routes** (the Ever Works catalogue route is the one exception, and authenticated provider / customer reads label a mirrored price `source = ever_now` with its sync time); a change in Ever Ops reaches the
  Ever Now profile on the next push (≤ 15 min, immediately for "List on Ever Now") with the link's sync state visible.
- Validation rules have tests; attempting to list an agent without a certified operator fails with a
  clear problem+json error.
- Provider isolation: a provider staff session can read and change only its own provider's people,
  agents, teams, price mirror rows and Ever Now links (tested per endpoint); Ever Ops staff can read all.
- A team appears on Ever Now with its members (each with Human / Operated / Automated), its billing-mode badge +
  sentence, price(s) and badges; a team whose member becomes unlistable is paused on Ever Now and every other
  target in the same run.
- "List on Ever Now" creates exactly one Ever Now account per listed profile in the provider's seller workspace
  (idempotent on the profile id) and never two profiles under one account; no Ever Ops screen or API shows a price
  that is not in the mirror.

## 8. Teams

### 8.1 Entity and members

A team is defined by a provider (teams spec §1): `members[]` = `{member_kind: human | agent, ref,
role: lead | engineer | qa | pm | design | specialist, instances (agents), managed (agents; copied from the
agent profile, may not be overridden to `true` for an automated agent), operator_ref (operated agents),
hourly_rate (mirrored from Ever Now, for "Billed per member"), hours_share (humans, optional)}`, a `lead_ref`,
`billing_mode` (mirrored), availability, concurrency, the Ever Now profile link, and `team_only_members[]`
(members that cannot be sold alone; maps to `team_only` on the member).

### 8.2 Validation rules

- One provider: every member and the lead belong to the team's provider.
- Exactly one `lead_ref`: a human member when the team has one, else (an all-automated team) the provider's responsible admin; the **Operated** ("Ops") badge appears when ≥ 1 member is an operated agent (any Ever
  Now seller may also list a team outside Ever Ops; the Operated (Ops) badge is only for Ever Ops-operated teams).
- Mixed members: every **operated** agent member has an `operator_ref` who is certified for that agent
  (not necessarily the lead — one human may drive many agents, or different humans drive different agents);
  **automated** agent members have no operator and the provider's responsibility acceptance.
- Every agent member has a passing current release and is not `retired`.
- A human member's `capacity_hours_week` and slot calendar cover the team's concurrency × expected hours.
- Pricing is checked **in Ever Now**, not here: `team_rate` needs a positive team rate — **any
  value, no floor**; `per_member` needs a rate on every member. Ever Ops only refuses to start metering a team
  whose mirrored billing mode is missing. Every surface carries the mode's badge and its sentence (teams spec §3,
  verbatim).
- Name 3–40 chars; tagline ≤ 80; description ≤ 1 200; slug rules as §4.

### 8.3 Availability and capacity

Team capacity = min over members of their free capacity: agents (`max_instances` − running, divided
by the member's `instances`), humans (calendar hours ÷ expected weekly hours), capped by the team's
`concurrency` (default 1 engagement at a time). The team's **next slot** is the first slot in which the
lead and every operator of its operated agents are free (operator slot calendars); Ever Ops pushes it to the
Ever Now listing. A paused member pauses the team's availability unless the provider marks a replacement.

### 8.4 Lifecycle and listing

`draft → review → listed → paused → retired`, like agents. `review → listed` requires §8.2 to pass
and, for `moderation = pre` providers, Ever Ops approval. Targets: Ever Now (team profile `now.ever.co/@<slug>`, Team
badge, members grid, team board — created by "List on Ever Now"), a directly integrating agency's site
(operational facts only), Ever Works (one marketplace entry; enabling it provisions all members). Changing members
of a listed team is a new team version: the catalogue keeps history and pushes the new member list to Ever Now;
running engagements keep their members until a team-level member replacement (teams spec §4).

### 8.5 Derived fields

`channels_supported` = intersection of agent members' channels; `tags` = union of members' tags
(top 8 by frequency); `tiers_summary` = "1 Lead human · 2 Lead agents · 1 QA agent (automated)"; `trial`: a team is
tried through the Ever Now trial slot ($9 verification fee charged by Ever Now and passed through to the
provider) when the provider offers it, scheduled at the team's next free slot; `badge_set` = Team (+
Operated if any operated agent); reference rate for `per_member` = Σ mirrored member rates.

## 9. Multi-provider rules

### 9.1 Ownership

Every catalogue row carries `provider_id`. Provider staff write only their provider's rows; the
catalogue read API exposes `provider {slug, name, site_url, logo}` on every entry so surfaces can
show "operated by {provider}" with a link to the provider's site.

### 9.2 Listing and publication per channel per provider

| Target | Who can publish | Extra rules |
|---|---|---|
| `ever` (Ever Now — the commerce surface) | the provider, through **"List on Ever Now"**: Ever Ops creates/updates one Ever Now account per profile in the provider's **seller workspace** through Ever Now's seller-workspace API; payout destination = Ever Ops as seller of record (hosted) or the workspace owner (self-hosted) | `listed` + Operated / Automated rules; team needs Ever Now's team kind and billing modes; Ever Ops moderation for `pre` providers before the first push. Prices, discounts and availability may be pushed on the provider's behalf; Ever Now's console shows and overrides everything and Ever Ops mirrors the result. While the push cannot create accounts, they are created in Ever Now and linked in Ever Ops (`ever_now_profile_links`). The accounts live in the provider's own seller workspace; when a provider leaves Ever Ops, the payout destination changes per the provider agreement once open purchases settle |
| `provider_site` | the provider (only agencies that integrate with Ever Ops directly) | the agency's site reads operational facts from the catalogue read API with `provider=<slug>` and prices from Ever Now's embed API; no Ever Ops approval; never used by sample-agency.example.com |
| `ever_works` | the provider, once enabled for Ever Works by Ever Ops staff | only agents/teams whose `channels_supported` include it; Ever Ops moderation |

A provider's site may list only its own entities; a page that aggregates several providers is an Ever
Now concern.

### 9.3 Moderation

Ever Ops staff moderate third-party providers' **agent definitions and team compositions**: `moderation = pre` (default
for a new provider: every first push to Ever Now waits in `pending_review` for an Ever Ops staff approval) or `post`
(pushed at once, reviewed afterwards). Checks: no impersonation, no real fictional
character names (agents carry invented names), honest titles ("Virtual …"), avatar licence, **correct `managed` flag**
(an "Automated" agent must not be presented as human-operated, and vice versa). Prices and discounts are not moderated
by Ever Ops (they are Ever Now's). Moderation actions are audited and visible to the provider.
