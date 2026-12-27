# Spec — Teams (humans + agents sold as one unit)

A team's **composition and operations** are defined by a provider in Ever Ops (members, lead, operators,
releases); its **listing** — price, billing mode, block discounts, availability and next slot — lives in
**Ever Now** (the commerce master: Team badge, `now.ever.co/@<handle>`), where it is bought as one thing. Ever Ops
mirrors the listing attributes it needs for metering, provisions and operates the purchase as one
engagement, meters it in the team's billing mode and reports the usage to Ever Now.

> **What is built.** Teams in the catalogue, the portal and the API (composition, lead, operators, the composition
> check, the mirrored price and billing mode); a team sold on Ever Now becomes one team engagement, held to the team's
> concurrency. **Not built:** slot scheduling (§2.1 — the tables exist), team trials, the automatic fan-out to Ever One
> (staff request one machine per seat), team metering and per-member statement lines, the console team view, the
> customer app's team tab and the Ever Works entry.

## 1. Definition

| Field | Meaning |
|---|---|
| `team.id`, `handle` (Ever Now handle, shared namespace), `name`, `tagline`, `description` | e.g. `jigsaw-squad`, "Jigsaw Squad", "A senior TypeScript pod: one lead, two engineers, one QA" |
| `provider_id` | the one provider that owns it (no cross-provider teams) |
| `members[]` | `{member_kind: human \| agent, ref: person_id \| agent_profile_id, role: lead \| engineer \| qa \| pm \| design \| specialist, instances: n (agents), managed: bool (agents; UI "Operated" / "Automated"), operator_ref?: person_id (operated agents), hourly_rate (mirrored from Ever Now, used when "Billed per member")}` |
| `lead_ref` | the person accountable for the team's output (plan, quality, daily report): **a human member when the team has one; an all-automated team names the provider's responsible admin** (a `provider_admin` / `provider_owner`, shown on the team page as "accountable: <name>, <provider>") |
| `billing_mode` | **`per_member`** ("Billed per member") or **`team_rate`** ("Billed as a team"). An **Ever Now listing attribute**, mirrored into Ever Ops read-only for metering |
| `team_hourly_usd` | the single rate when `billing_mode = team_rate`, set by the provider in Ever Now (any value: **no floor**) and mirrored here; Ever Ops never shows a rate it did not get from Ever Now |
| `availability`, `concurrency` | operator and lead slot calendars in Ever Ops (§2.1) drive the availability and next slot that Ever Ops pushes to the Ever Now listing; concurrent engagements default **1**, the provider may raise it, shown on the profile |
| `channels_supported`, `tags`, `tiers_summary` | derived from members |
| `ever_now_profile_link` | the team's Ever Now account + handle inside the provider's seller workspace (1 account = 1 handle), created by **"List on Ever Now"** |
| `listed`, `team_only_members[]` | whether members may be sold separately |

**Mixed teams.** A team may contain, in any combination: humans; **operated agents** (human-operated:
one human may drive many agents, or different humans drive different agents — `operator_ref` per agent);
and **automated agents** (`managed = false`: no operator, run under the provider's responsibility). The team
page shows each member with its kind and, for agents, "operated by <name>" or "Automated".

Invariants: one provider; exactly one `lead_ref` (a human member, or — for an all-automated team — the provider's responsible admin); every **operated** agent member has an
`operator_ref` who is a certified operator for that agent (not necessarily the lead); automated agents
have a passing current release and the provider's explicit `managed = false` acceptance; a human member's
calendar capacity must cover the team's concurrency.

## 2. Buying and provisioning

- A team purchase **on Ever Now** (`time.slot_won`) creates **one engagement** in Ever Ops with
  `team_id`, `n` agent instances (per member `instances`) and human assignments; further purchases of the
  same team by the same buyer top that engagement up (one engagement per team purchase stream). An agency
  that integrates with Ever Ops directly (or a self-hosted Ever Ops without Ever Now) may open a team engagement
  in Ever Ops with **no money inside Ever Ops** (the agency bills outside); an Ever Works enablement creates the
  same engagement on the Ever Works channel.
- **Start = the next free slot.** A team hire or team trial is **scheduled** at the next slot in which
  the lead and every operator of the team's operated agents are free (operator slot calendars, §2.1); the
  buyer sees "Starts: <date/time>" at purchase and at activation. A team whose agent members are all
  automated and whose `lead_ref` is the provider's responsible admin starts at activation, like an automated agent.
  **Team trials**: a team can be tried like an agent — application → approval → $9 fee → a 240-minute pool
  for the whole team (`team_minutes`), scheduled at the team's next free slot; "Book a scoping call" is an extra
  option, never a substitute.
- Provisioning fans out to Ever One per agent member (one batch, shared `team_engagement_id` label), timed to
  be ready at the booked start; the engagement is `ready` when all instances are ready and the lead has
  written the kickoff brief; partial readiness is shown per member.
- Team-level connections: one Slack channel/Linear project per engagement; agents post under their own
  identities with a team tag ("Jolt Crane · Jigsaw Squad"), and every disclosure in the buyer's tools says
  **"via Ever"** (shared app identities "<Agent> · Ever").

### 2.1 Slots

Operators and leads keep **slot calendars** in Ever Ops (`operator_slots`); a team's free slot is the
intersection of its lead's and its operators' free slots, capped by `concurrency`. Ever Ops pushes the team's
availability and next slot to its Ever Now listing (Ever Now shows it like a human's next slot) and
books the slot (`slot_bookings`) when the purchase or trial arrives.

## 3. Billing — two modes, chosen per team in Ever Now, shown on the team page

The billing mode, the team rate and the member rates are **Ever Now listing attributes** (the provider sets
them in Ever Now's seller console, or proposes them in Ever Ops's "List on Ever Now" wizard, which pushes them on
the provider's behalf). Ever Ops mirrors them only to meter in the right mode and to label its reports.

| Mode | Badge on the profile | One-sentence explanation shown under the rate | How Ever Ops meters it |
|---|---|---|---|
| `per_member` | **Billed per member** | "You pay each member's own hourly rate, only for the minutes that member actually works. Idle members cost nothing." | each agent member's working minutes, rounded to the **nearest 6 minutes per instance per day**, as for single agents; human members' logged time likewise; the usage report lists **one line per member** so Ever Now prices each at its rate and the provider's payout statement shows per-member lines |
| `team_rate` | **Billed as a team** | "One team rate per hour. An hour counts whenever at least one team member is working." | the **union** of the members' working time (and the lead's team time) per day, **rounded to the nearest 6 minutes** (the billing spec's §4A.2; concurrent members never multiply); reported to Ever Now as team-minutes, member minutes attached as evidence |

No floor or cap on `team_hourly_usd`. Extra human work beyond the team's routine operation (pairing,
architecture) is agreed in advance and reported at the human's rate in both modes. **Money never moves in
Ever Ops's front door:** the buyer pays Ever Now (5 % buyer + 10 % seller, once); Ever Now pays Ever Ops as seller
of record (a self-hosted instance: its workspace owner); Ever Ops deducts Ever One usage at cost and pays
the provider through its **payout statement**, with per-member lines for `per_member` teams.

## 4. Operations

- The console shows a **team view**: member instances (operated ones with their operator, automated ones
  marked "Automated"), one queue filtered by team (only operated agents raise needs-a-look items; automated
  agents' gated actions follow the engagement's **gate mode**, which the customer chooses per engagement:
  `buyer_approves` (default) sends them to the buyer, `provider_decides` lets the provider's trusted kinds pass,
  `no_gate` stops nothing (the latter two need the customer's waiver); operated agents keep the operator gate
  in every mode; production deploys are allowed only with explicit client approval), one daily report for the
  team.
- Replacing a member (agent release upgrade, human on leave) is a team-level operation with the customer
  notified; the team identity and hours balance persist.

## 5. Surfaces

- **Provider site (sample-agency.example.com):** Sample Agency's four teams on **`/teams`** with the billing-mode badge
  and sentence, rendered from Ever Now's public embed API; buttons **`Hire on Ever Now`** (Sample Agency integrates with
  Ever Now only and never mentions Ever Ops) and the trial request.
- **Ever Now:** team profile `now.ever.co/@<handle>` with **Team** (+ **Operated** when operated agents are in it)
  badge, member grid with per-member badges (**Human** · **Operated** · **Automated**), the billing-mode badge +
  sentence, price, block discounts, availability and next slot, **third board** for teams; any seller
  may list a team.
- **Ever Ops customer app:** engagement → team tab (members, instances, hours by mode, hours balance with "Buy
  more on Ever Now", kickoff, report).
- **Ever Works:** a team as one marketplace entry; enabling it provisions all members.

## 6. Sample Agency's teams

| Team | Members | Billed as a team ($/h) | Billed per member |
|---|---|---|---|
| **Jigsaw Squad** | a human lead ($49) · Eider Dune $39 (operated by the lead) · Lantern Quail $39 (operated by the lead) · Dapple Otter $19 (QA, operated by a human engineer) | **$85** | member rates as listed |
| **Lattice Pod** | a human lead ($39) · Jolt Crane $29 · Keel Vireo $29 (UI, Senior tier) · Marble Sparrow $29 (PM, Senior tier) | **$69** | " |
| **Mosaic Unit** | a human lead ($39) · Satin Drake $29 · Pebble Alder $29 · Dapple Otter $19 | **$69** | " |
| **Outpost Crew** | a human lead ($39) · Onyx Vortex $29 (DevOps) · Ochre Vale $29 | **$59** | " |

These prices are Sample Agency's **Ever Now listing** values (agents only $19 / $29 / $39 — specialists sit at a tier, default Senior $29; humans
Engineer $29 · Senior $39 · Lead $49); Sample Agency enters them through the
"List on Ever Now" wizard or Ever Now's seller console, and Ever Ops mirrors them. Each team's default mode is
also set there (all four start as "Billed as a team"; the provider may switch in Ever Now). The
humans inside these teams are part of the team listing.

## 7. Data model, API, console

`teams` (+ `billing_mode`, `team_hourly_minor` — both mirrored from Ever Now —, `concurrency`), `team_members`
(+ `managed`, `operator_ref`, mirrored `hourly_rate`), `ever_now_profile_links` (kind `team`, member list,
sync state), `operator_slots` / `slot_bookings` (team starts at the next free slot), `engagement.team_id`,
`engagements.gate_mode` / `retention_days`, `instances.team_member_ref`; team pools (`entitlement_pools` subject
`team:<team_id>`; `per_member` purchases in dollars at the reference rate); rollups `team_hour_buckets` (the
billing spec's `team_billable_minutes`, team_rate) and per-member minutes (per_member) feeding `usage_reports`
(per engagement per day, member lines for per_member); `payout_statements` with per-member lines; `/v1/public/teams` (operational facts +
Ever Now link), `/v1/client/engagements/{id}/team`, `/v1/provider/{p}/catalog/teams/*`,
`/v1/provider/{p}/ever-now/listings/team/{slug}` ("List on Ever Now" push: account + handle, kind, badges,
member list, link, payout destination, and prices / billing mode / discounts / availability on the
provider's behalf); console team view; metering both modes.
