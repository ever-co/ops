# Runbook — engagement lifecycle (Ever Ops, every provider)

For lead operators and admins of any provider working in Ever Ops. From signed client to wiped machine. States follow
[architecture](../architecture.md) §4.4; queue items follow the
[operator console spec](../specs/operator-console-spec.md). Machines are requested from **Ever One**; the final wipe
is confirmed by Ever Ops staff. "We" below is your provider (Sample Agency in the examples); "Ever Ops staff" are the
platform's people.

> **What the product does itself.** Engagements and their gate mode, waivers, retention and deploy consents; machine
> requests (by staff) and the states Ever One reports; the customer's pause and resume; the review queue; human time logs; operator certifications; Ever Now sales as hours; the offboarding record.
> **Not built, so done by hand or not available:** operator slots and calendars, trials, the metered hours and the usage
> reports and statements made from them, the daily report's creation and schedule, the *Automated* lane and the instance and
> team views of the console, the memory repository, connections other than Linear, hour notices, and the hibernation
> entry in the queue.

## 1. Start

### 1.1 Preconditions (lead operator, before anything is provisioned)

- [ ] Written plan accepted (scope, team, weeks, hourly budget, trial task) — onboarding §3.
- [ ] Ever Ops customer terms + DPA and your provider's ToS addendum for operated (and automated) agents
      accepted (customer app).
- [ ] Hours: trial **granted** (one per company per provider: you approved the application in your
      trial queue **and** Ever Now charged the $9 verification fee — never provision before the grant)
      **or** hours bought **on Ever Now** and imported as the engagement's balance **or**, for a **direct**
      engagement (your own client), the written plan names how *you* bill the client outside
      Ever Ops (Ever Ops only meters and issues the usage statement).
- [ ] **Start slot** known (§1.6): operated agents and teams start at the operator slot sold on Ever Now (or agreed
      on the direct door); automated agents start at activation.
- [ ] Named decision-maker and report recipients known.
- [ ] Client region choice recorded (default EU); **retention** after offboarding chosen by the client
      (7–180 days, default 30).
- [ ] **Operated** agents: operator assigned who is a member of **your provider**, **certified for the
      agent** and under load limit (spec §8–9). **Automated** agents: no operator; the client picked the **gate
      mode** at activation — `buyer_approves` (default: deploys, deletions, spending and external messages wait for
      **their** approval), `provider_decides` (the kinds your provider marked trusted run without per-action
      approval) or `no_gate` (no per-action approval) — the last two only with the client's recorded waiver; your
      provider admins watch the *Automated* lane (console §3.2A) and decide budget extensions for automated agents.
- [ ] **Deploys**: if the client wants the agent to deploy, a client owner enabled "agent may deploy to
      <environment>" in the customer app; each deploy is then approved by the client (operated agents: you review
      first); only for an **automated** agent under `no_gate` may the owner have given a separate standing deploy consent at activation; merges (`pr.merge`) always need the client's approval of each PR.
- [ ] The client's connections are **granted to this engagement** (repos, channels, tracker
      projects); a client who also works with another provider may already have connections — use
      only what is granted here.

### 1.2 Provision (per instance)

- [ ] Instance id reserved; engagement and instance recorded.
- [ ] Machine requested from **Ever One** (Provisioner API via the console job) from the current
      base image in the client's region; firewall deny-all inbound.
- [ ] Enrolled (Ever One reports `machine.ready`): instance identity, Tailscale tag
      `tag:agent-instance`, OpenBao role, release pin.
- [ ] Smoke eval passed (record the result).
- [ ] Client workspace attached: GitHub App installation id, granted repos only.
- [ ] Connectors bound and routed: chat channel(s), tracker, e-mail; test one inbound event and one
      outbound acknowledgement in a scratch thread.
- [ ] Budgets set: hourly model budget `[models.budget]` (from the release, enforced by the Ever
      One inference gateway), client weekly cap (customer app), hours-balance notices
      80/100 %.
- [ ] Operator joined the client channel under their own name.
- [ ] Memory repo for this client × provider created (`ever-ops-memory/<provider>--<slug>-memory`);
      **kickoff brief** written and confirmed
      ([kickoff-brief.md](kickoff-brief.md)).
- [ ] Daily report schedule set (time, days, client timezone, channel, e-mail list).
- [ ] State `ready` before the start slot. First task created. The meter starts with the first `working` minute at
      or after the start; nothing is metered before it.

### 1.3 Trial → paid

- [ ] Trial task delivered and reviewed with the client (short call or written summary). The trial grant is valid
      30 days from its scheduled start.
- [ ] `trial.expiring` handled: send the **profile's Ever Now page** ("buy your first block on Ever Now") — Ever Ops
      sells no hours. Direct-door clients: agree the next step outside Ever Ops. The $9 verification fee is not
      credited and not refunded; it is passed through to your provider on its payout statement.
- [ ] No purchase within 2 business days after the trial: pause the instance; after 72 h stopped it is
      hibernated as **start → export → verify export → destroy** (one export per hibernation, §5); offboard
      (§5) with the client's confirmation.

### 1.4 Team engagements (start)

A team ([teams spec](../specs/teams-spec.md)) is one engagement with all its members. The **team's
lead operator** owns every step below.

- [ ] Preconditions §1.1 hold for the team as a whole; every **operated** agent member has its certified
      operator of your provider (any operator — one human may drive several agents; not necessarily the
      lead); **automated** members are marked as such in the roster; every human member's calendar
      covers the team's concurrency and expected hours.
- [ ] Provision **every agent member** per §1.2 (× its `instances`), all under the one engagement;
      the console shows readiness per member (spec §6.1). Human members assigned and invited to the
      channel.
- [ ] **One** channel / project for the team; agents post as themselves with the team tag ("Jolt Crane ·
      Jigsaw Squad"); in the client's tools the platform is only ever named "Ever".
- [ ] **Start** = the team slot: the intersection of the free slots of every operated member's operator and the
      lead (§1.6).
- [ ] **One** kickoff brief for the team, with the roster section filled
      ([kickoff-brief.md](kickoff-brief.md), Team section); confirmed by the client.
- [ ] **One** daily report schedule (team variant of the [template](daily-report-template.md)),
      sent by the lead.
- [ ] State `ready` only when every member instance is `ready` and the brief is confirmed. The team's
      hours are reported in its **billing mode** as listed on Ever Now: team-hours for "Billed as a team" (the union
      of the members' working time per day, rounded to the nearest 6 minutes),
      each member's hours for "Billed per member" ([metering spec](../specs/metering-billing-spec.md) §4A).

### 1.5 Human-only engagements

- [ ] No machine is provisioned. The human logs time in the provider portal (timer or manual) with a
      description and task link per log; overlapping logs are refused.
- [ ] The client approves the week in Ever Ops (auto-approved after 72 h); answer any dispute on your
      desk within 1 business day.
- [ ] Approved minutes go into the daily **usage reports** to Ever Now (hours bought there) or the **usage
      statement** of a direct engagement (you bill outside Ever Ops). Ever Ops issues no invoices and adds no fee.

### 1.6 Scheduling trials and hires (operator slots)

Operated agents and teams are **slot-based like humans**: a trial or a hire starts at the **next free slot of a
human operator**, never "instantly". Automated agents start at activation. Trials exist on **every tier — Engineer,
Senior, Lead — and for teams** (a team's 240 minutes are its pool); "Book a scoping call" is an extra option, never
a substitute.

- [ ] **Keep your operators' availability calendars current** in the provider portal (working hours, leave, load
      limit). The operator slot scheduler turns them into free slots and publishes them to Ever Now every 15 min;
      Ever Now shows them as the profile's **next slot** and as "Starts: <date>" on hires and trial applications.
- [ ] **Trial application arrives** (from Ever Now's trial slot, or your own form on the direct door): it shows in
      your trial queue with the **proposed start** (the next free slot of the agent's certified operator; for a team,
      the intersection of its operators' and lead's slots). The slot is **held for 48 h**.
- [ ] **Decide within 1 business day**: approve (the client then pays $9 on Ever Now and the grant is scheduled at
      the held slot) or reject (the slot is released; nothing is charged). On the direct door there is no payment
      step in Ever Ops — if you charge a verification fee there, you do it yourself.
- [ ] **Hire bought on Ever Now**: the sold slot is reserved in the operator's calendar automatically; check the
      operator's day plan and the kickoff brief are ready before the start.
- [ ] **Never move a sold slot silently.** If the operator becomes unavailable before the start, assign another
      certified operator for the same slot; if none exists, propose a new start to the client in writing and record
      it (the delay is not billed; Ever Ops reports the new start to Ever Now, which owns the pool's `expires_at`).
- [ ] If the client writes before the start, the agent answers "I start on <date>, the next free slot of my
      operator" and queues the request (gateway `ack.scheduled`); nothing is metered before the start.

## 2. Weekly cadence

| When | What | Who | Output |
|---|---|---|---|
| Every working day | Queue within SLA; daily report at client time | operator | report sent and logged |
| Monday 10:00 (operator tz) | **Hours review**: last week's billable hours per instance vs diary; credits for our incidents (sent as usage-report adjustments); hours balance; projection; every day's usage report acknowledged by Ever Now | operator → lead signs | hours confirmed; usage statement sent (direct engagements) |
| Monday | Load check: instances per operator, breaches, waiting(operator) minutes | lead | reassignments if needed |
| Wednesday | Memory hygiene: repeated rejection causes → kickoff brief / memory rules; stale notes cleaned | operator | memory commit |
| Friday | Weekly report variant ([template](daily-report-template.md)) | operator | sent |
| Friday (or agreed slot) | **Weekly demo**, 30 min: what shipped (live, on their staging), what's next, decisions, hours; record the call if the client agrees | lead + operator | demo notes in engagement notes; decisions into kickoff brief |
| Monthly | Release review: upgrade instances to the latest agent release with green evals (one at a time, idle window) | lead | release log |

## 3. Pause and resume

| Case | Do | Billing |
|---|---|---|
| Client asks to pause | Pause each instance (reason "client request"; for a team: "Suspend team" pauses every member); confirm in channel with the resume steps | nothing billed while paused (machine/volume cost is your provider's Ever One usage) |
| Hours exhausted | Instance goes `suspended` at zero (for a team every member instance); the agent points the client to the profile's Ever Now page to buy more hours; send T4 ([escalation](escalation-and-incidents.md)) | — |
| Direct engagement unpaid (you bill outside Ever Ops) | Lead decides; your provider admin pauses the instances | — |
| Our incident | Pause (no approval needed) | not billed |
| Resume | Resume; check release is current, smoke eval green, connections healthy (one test event), re-read kickoff brief; tell the client "back on <task>" | meter restarts with `working` |

**Hibernation (agent machines stopped 72 h).** A machine paused for 72 h is hibernated by Ever One: **start → export
→ verify the export → destroy** — exactly one export per hibernation, kept for the engagement's retention period; if
the export or its verification fails the machine stays stopped (`hibernate_export_failed` in your queue) and is never
destroyed. Resume re-provisions from the base image and restores the export. Only **agent machines** are destroyed this way;
no other resource is deleted.

Paused > 30 days without a date to resume → start offboarding with the client's confirmation.

## 4. Scale up and down

**Up (new instance of the same or another agent)**

- [ ] Client asked in writing (channel or the customer app) and has hours/cap for it.
- [ ] Operator capacity: under load limit after adding; else assign a second certified operator.
- [ ] Provision per §1.2; the new instance reads the same kickoff brief; split work so two
      instances never edit the same branch (one task stream each).
- [ ] Update the report: hours per instance.

**Down**

- [ ] Agree the date; let the instance finish its current task (or hand the task to another).
- [ ] Merge or close its open PRs with the client; reassign its open tickets.
- [ ] Pause, then export → verify → destroy per §5 steps 3–7 for that instance only (the engagement continues).

**Team member changes** (spec §6.1 "Member replacement")

- [ ] Reason recorded (release upgrade with a changed persona, agent retired, human on leave or
      leaving); replacement is a member of your provider with the same role, certified operator in
      place.
- [ ] Tell the client in the team channel before the change (template: "From <date>, <new member>
      takes over <role> on <team> from <old member>; the team's hours and plan do not change.").
- [ ] Provision the new member first (§1.2), hand over its open tasks and branches, then pause and
      export → verify → destroy the old member's instance (§5 steps 3–7 for that instance).
- [ ] Update the kickoff brief's roster and §9 log; the team identity, hours balance and listed rate stay.
- [ ] Scaling a team (more instances of a member) is a team-level change too: client's written
      request, capacity check, same steps.

## 5. Offboarding

Triggered by the end date, the client's stop request, or `engagement.offboarding_due`. For a team
engagement every step covers all member instances at once (one notice, one final statement, one
confirmation e-mail); human members are released back to your provider's calendar.

> **The record.** Once staff end the engagement, every step below is written on its offboarding record, which
> the client reads on the engagement's page ([`../specs/offboarding-spec.md`](../specs/offboarding-spec.md)).
> You mark `notice`, `handover` and `export` when they are done
> (`POST /v1/provider/{provider}/engagements/{id}/offboarding/{step}`, body `{"state": "done"}`; the export may be
> `"skipped"`); your console queue shows what still waits. The worker records the final hours, the routes it
> switched off and the archived machines; staff confirm the wipe. The record does not do steps 4 to 7 for you.

1. [ ] **Notice:** confirm the stop date in writing; list open work and what we will finish.
2. [ ] **Finish or hand over:** open PRs merged/closed by the client; tickets reassigned to
       client people; a handover note (where things are, what is half-done) posted in the
       client's tracker or docs.
3. [ ] **Final hours:** last report with total hours; the last day's **usage report** sent and acknowledged by
       Ever Now (direct engagements: the final usage statement). **Refunds are handled in Ever Now, Ever Ops only
       supplies usage**: if the client asks for money back, point them to Ever Now — the 30-day money-back covers
       unused hours of the first block only; worked hours are never refunded; quality complaints go to your
       correction remedy (redo) or Ever Now's dispute flow.
4. [ ] **Export for the client** (if the client asked): client memory repo as a zip or pushed to a repo in
       *their* org; diaries and audit trail as CSV/JSON; any artefact not already in their tools.
       Record what was exported and where.
5. [ ] **Revoke:** this engagement's grants removed (repos deselected, channels and tracker
       projects un-granted); if no other engagement of the client uses them, GitHub App removed
       (ask the client to uninstall), chat bots removed from their channels, tracker webhooks
       deleted; OpenBao roles and the inference-gateway (LLM proxy) token revoked and the
       Tailscale node expired (Ever One, through Ever Ops); operator leaves the channel.
6. [ ] **Export → verify → destroy the machine:** instance → `archiving`; Ever One takes the **workspace export**
       (encrypted, to the target's export storage), **verifies it** (decrypt + manifest check) and only then
       **destroys the machine** — `destroy` is refused without a verified export. Memory
       repo frozen (read-only). The retention clock starts: the client's setting, **7–180 days, default 30**.
7. [ ] **Wipe at the end of retention:** your provider admin requests the wipe; a **Ever Ops staff member** confirms
       as the second person (spec §2.3 `offboarding.confirm_wipe`). Then: the export is deleted
       (crypto-shred) and Ever One reports the verified wipe, memory repo deleted (client owns it, has the export),
       recordings and transcripts deleted per the DPA. Meter, usage reports and audit records are kept as required by
       law.
8. [ ] **Confirmation e-mail** to the client owner (template below); engagement → archived.

> The machine is destroyed only after its export is verified; client data itself is destroyed only here, at the end
> of the agreed retention window, under the contract (DPA) and with two people. Never ad hoc, never earlier without
> the client's written request, never anything other than this client's instance data.

**Confirmation e-mail template**

> Subject: Your <Provider> engagement is closed — <Client> (e.g. "Your Sample Agency engagement is
> closed — Acme")
>
> Hi <name>, this confirms the end of <engagement> (<team name>, if a team) on <date>. Summary:
> <N> operated agent-hours (teams: <N> team-hours or member-hours by billing mode) and <M> human hours over <weeks> weeks; <PRs merged>,
> <tickets closed>. Export delivered: <what, where>. Access removed: GitHub App, chat bots,
> tracker webhooks (please also uninstall <app> from your GitHub org if no other engagement uses
> it). The agent machines were destroyed on <date> after a verified export; that export, the memory copy and the
> recordings on our side and on Ever were deleted on <date> at the end of your <N>-day retention period (you chose
> <N> between 7 and 180 days). The audit summary is attached; your other engagements, if any, are not affected.
> Thank you — <lead operator>, <Provider>.
