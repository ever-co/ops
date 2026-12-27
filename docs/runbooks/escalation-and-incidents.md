# Runbook — escalation and incidents

A template for anyone who runs Ever Ops or operates agents on it. Copy it, put your own people, times and channels in,
and keep it where your on-call can find it. The times below are examples: set the ones your contracts promise.
Queue kinds and SLA policies refer to the [operator console spec](../specs/operator-console-spec.md) §3.

> **What the product does itself.** The review queue, the customer's pause and resume of an instance, staff suspend and
> resume of an engagement, the gate and approval history, GlitchTip and the metrics. **Not built, so done by hand:** the
> *Automated* lane, live streams and take-over, the budget and cost alerts, credits and usage-report adjustments, incident
> records, paging, kill switches and the status page.

Two parties can own an incident. The **provider** owns its clients and its agents. The **platform operator** (whoever runs
this Ever Ops installation) owns the platform itself and anything that touches more than one provider. When one agency
self-hosts Ever Ops for itself, it is both.

## Severity

| Sev | Definition | Examples | Ack (example) | Mitigate (example) | Who leads |
|---|---|---|---|---|---|
| **SEV1** | Harm to a client or their data, security exposure, or all instances down | secret leaked, wrong client's data shown, destructive action shipped, platform or gateway outage | 15 min, at any hour | 60 min | the provider's admin; the platform operator when the platform or more than one provider is involved |
| **SEV2** | One client materially affected, no harm yet | instance down in client hours, wrong PR merged by the client on our approval, client escalates, hours blown | 30 min in business hours, 2 h otherwise | 4 business hours | assigned operator → lead |
| **SEV3** | Degraded, contained | agent stuck, budget hit, eval fail after upgrade | per SLA policy | next business day | assigned operator |

**First rule:** stop the bleeding before you investigate. Pausing the instance is always allowed, never needs approval, and
is never billed.

**Second rule:** preserve the evidence. Do not reboot, rebuild or destroy an agent machine during an incident. Agent
machines are disposable only after a verified export.

## Roles

| Role | Does |
|---|---|
| Assigned operator | First responder for their instances; client communication for SEV2/3 |
| Lead operator | Owns SEV2 for their engagements (for a team: the team's lead); approves credits up to the limit you set |
| Provider on-call | First responder for SEV1 and SLA breaches outside the operator's hours |
| Provider admin | Leads a SEV1 confined to the provider's clients; client communication for SEV1; larger credits; the provider's own legal notices; first responder for its **automated** agents, which have no operator |
| Platform operator | Leads a platform-wide or cross-provider SEV1; fixes the API, console, gateway and database; data-processor notices |

## Scenarios

### 1. Stuck agent (`task.stuck`, SEV3)

- [ ] Open the plan and the diary. Classify: loop, missing access, ambiguous task, harness error, environment broken.
- [ ] Loop or ambiguity: add a note with the missing fact or a narrower step; restart the task.
- [ ] Missing access: ask the client (template T1); the instance waits on the client and is not billed.
- [ ] Two restarts without progress: take over, or re-scope the task with the client.
- [ ] Stuck minutes caused by you are not billable: note the window in the diary and credit it in the next usage report.

### 2. Wrong action shipped (SEV2; SEV1 if data or security)

- [ ] Pause the instance. Do not delete evidence.
- [ ] Contain: revert the PR (a new revert PR, never a force-push), retract or correct the message, reopen the ticket, cancel
      the CI run if a deploy is in flight. If a **deploy** shipped it, ask the client to roll back through their own CI and
      disable "agent may deploy to <environment>" until the root cause is closed.
- [ ] Tell the client (T2) before they find it.
- [ ] Fix forward through normal review. Time spent fixing your own mistake is not billed.
- [ ] Root cause: which review check should have caught it? Add it to the kickoff brief, the review checklist or the agent
      policy.

### 3. Client unhappy (SEV2)

- [ ] Reply as a human, the same business day. Offer a call; listen first, then restate the problem in writing.
- [ ] Send a concrete plan (T3): what changes, by when, how they will see it.
- [ ] Credits go out as **usage-report adjustments**; Ever Ops issues no refunds. Money back for hours bought on Ever Now is
      the client's request **on Ever Now**.
- [ ] Offer an operator change or a pause without penalty; review again after a week.

### 4. Budget or hours used up

- [ ] Model budget: extend it, re-route to a cheaper model, or split the task. For an **automated** agent the request goes to
      the provider's admins, never to the client. Never pass the overrun on to the client.
- [ ] Client hours at 100 % or the weekly cap: tell the client the same day (T4); finish only the current commit, then stop.

### 5. Security suspicion (`security.suspicion`, SEV1 until disproven)

- [ ] Pause the instance. Tell the provider's admin **and** the platform operator.
- [ ] Preserve: export the gateway log, the diary, the session recording and the related error-tracking issues for the
      window; take a forensic copy of the machine before anything is destroyed.
- [ ] Rotate: the instance's own credentials, git installation tokens and inference token; ask the client to rotate any
      credential of theirs that was exposed (T5).
- [ ] Scope: which repositories, channels and data did the instance touch since the last known good time? Could anything
      cross to another engagement or provider?
- [ ] Decide on notices: your contracts and data-protection law set the deadlines.
- [ ] Resume only on a fresh machine from the base image, after the root cause is known.

### 6. Automated agent misbehaves (SEV2; SEV1 if data or money is involved)

- [ ] The provider's admin pauses the instance.
- [ ] Check the engagement's **gate mode** and its waiver record, then the approval history: what the client approved, what
      ran as a provider-**trusted** kind (`provider_decides`) or **ungated** (`no_gate`), what the gate held, what expired.
      Under `buyer_approves` the gate must have held every irreversible action (agent-repo-spec §3.5); under the other modes
      only what the waiver covers may have run. A deploy without the client's approval or `no_gate` deploy opt-in, a trusted
      kind the provider never marked, or an ungated action without a current waiver is a **security incident** (scenario 5).
- [ ] Decide with the client: resume as automated, switch the agent to **operated**, or end.

### 7. Outage

| What is down | Check | Do |
|---|---|---|
| One instance | its state and heartbeat in the instance view | restart the machine; re-provision from the image if it does not come back; the wait is not billed |
| Gateway or connectors | inbound webhooks failing, actions not sent | pause the agents of affected clients; post T6 by hand |
| API or console | `/healthz` and `/readyz` of each role, the server log, error tracking | fix forward or roll back the release; tell providers and clients |
| Database | connections, disk, replication | stop writes before you restore; follow your backup procedure ([self-hosting guide](../../deploy/selfhost/README.md)) |
| Ever Now link (purchases in, usage reports out) | webhook failures, unacknowledged usage reports | purchases are delivered again and swept by `slot_id`; usage reports queue and retry with the same keys; tell clients only if an activation is late |
| Ever One (provisioner, inference gateway) | its status, provision failures | no new provisioning; running instances continue unless inference is down |
| LLM provider | inference error rate | fall back to another allowed model; if there is none, pause and post T6 |

## Communication templates

In a client's own tools (chat, tracker, e-mail) name **the provider** and, where the platform is mentioned, call it
**"Ever"**. Never paste internal host names.

**T1 — need access**
> To finish <task> we need <access/item> from <person>. Until then <agent> is working on <other
> task>; nothing is billed while it waits on this.

**T2 — we shipped something wrong**
> Heads-up: <what happened> at <time>. We have <contained it: reverted / retracted>. Impact:
> <what was affected or "none beyond X">. Fix: <PR link / ETA>. The time spent on this is on us.
> I will confirm when it is closed.

**T3 — plan after a complaint**
> Thank you for telling us. What we heard: <restatement>. What changes from today: 1) … 2) …
> You will see it in <report / demo> on <date>. If it is not better by then, <option: new
> operator / pause without charge>.

**T4 — hours running out**
> You have <h> h left (cap <N>/week). At the current pace that is <when>. To keep going, an owner can buy more hours
> on Ever Now: <Ever Now profile link>. Otherwise <agent> pauses at zero after finishing its current commit.
> (Direct engagements: "…To keep going, reply here and we'll arrange more hours.")

**T5 — security notice**
> We detected <event> on <date time UTC> affecting <scope>. We paused the agent, rotated the
> credentials under our control, and preserved logs. Please rotate <client credentials>. Our
> next update is at <time>. Contact: <name, phone>.

**T6 — service disruption**
> Our agents for <client> are paused because of <a platform issue | a model provider issue | <tool> trouble>
> since <time>. Nothing is billed during the pause. Next update at <time>; status: <status page link>.

## After the incident

- [ ] The queue item is resolved with a note; diary entries corrected; credits sent as usage-report adjustments (a new
      revision of the affected days).
- [ ] SEV1/SEV2: a blameless postmortem — timeline, impact, root cause, what the gate missed, actions with owners. The client
      gets a summary for SEV1.
- [ ] Update the kickoff brief, review checklist, agent policy or evals so it cannot repeat silently.
