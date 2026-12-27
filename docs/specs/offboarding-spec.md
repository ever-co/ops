# Offboarding an ended engagement: the record and the worker

The worker implements the steps of [`../runbooks/engagement-lifecycle.md`](../runbooks/engagement-lifecycle.md)
§5 as [`provider-front-handoff-spec.md`](provider-front-handoff-spec.md) §3.3 names them.

## 1. What it is

When staff end an engagement, the worker writes the engagement's **offboarding record**: one row per step of the
runbook, with who moves the step, what was done and when. The client and the provider's operator read the same
record. The worker moves every step it can vouch for from a fact in the database; a person marks the rest.

**Nothing here deletes anything.** The machine and its workspace export are Ever One's: destroyed only after a
verified export, wiped only at the end of the retention period. Ever Ops records that it happened.

## 2. The steps

| # | `step` | Moved by | Done when |
|---|---|---|---|
| 1 | `notice` | operator | the stop date is confirmed in writing |
| 2 | `handover` | operator | open work is finished or handed over |
| 3 | `final_hours` | system | at once: the engagement's prepaid hours are written on the step ("2 h 00 min used of 5 h 00 min bought on Ever Now"); where nothing was prepaid, or the engagement is direct, what was used is what the meter counted — the same rule as the hours balance |
| 4 | `export` | operator | the client's export is delivered, or `skipped` when none was asked |
| 5 | `access_revoked` | system | at once: the engagement's routes into the client's tools are switched off (the connections stay the client's; a machine's tokens and network access end with the machine) |
| 6 | `machine_archived` | system | every machine of the engagement is `destroyed` — a state only Ever One's `wipe.completed` after a verified export sets. An instance that never got a machine (ended while `requested`, or failed before provisioning) has nothing to archive and does not count. `skipped` when no machine was ever provisioned |
| 7 | `retention_wipe` | staff | the machines are archived, the retention period is over, the engagement is under no legal hold, and a staff member confirmed the wipe (the second person, runbook §5 step 7). `skipped` by the system when nothing was kept (no machine) |
| 8 | `closed` | system | every other step is done or skipped: one confirmation e-mail per owner of the organization is queued (§5) and the engagement is archived |

States: `pending` → `done` | `skipped`. A step that is settled stays settled (the database refuses a second
change). The record's own state is `not_started` (the engagement has not ended), `in_progress` or `closed`.

## 3. Who does what

- **The worker.** The job `engagement.offboard` (queued by staff `end`) writes the record and makes the first
  pass. Every five minutes the worker passes over every open record again: a machine may have been destroyed
  since, a retention period may have ended. The pass reads every open record, page by page (most wait weeks
  for their retention, so none may hide behind the oldest). A pass over one engagement is one transaction and
  is idempotent — it writes no step and no event twice — and it never waits on the network (the e-mail: §5).
- **The operator** (`provider.console.operate`): `POST /v1/provider/{provider}/engagements/{id}/offboarding/{step}`
  with `{state: "done" | "skipped", detail?}` for `notice`, `handover` and `export` (`skipped` only for the
  export). While any of the three waits, the provider's queue carries `engagement-offboarding`; it clears itself.
- **Staff** (`platform.engagements.write`, a factor presented in the last five minutes):
  `POST /v1/staff/engagements/{id}/offboarding/retention_wipe`. Refused (`409 invalid_state`) while the machines
  stand, while the retention period runs, and while the engagement is under a **legal hold**. When the period
  is over the provider's queue carries `engagement-retention-ended` — not under a legal hold, where nobody is
  asked for a wipe.
- A mark that repeats the step's state answers the record again (and runs the pass, so a caller retrying
  after a failure gets the record closed); a contradicting one, a system step, or the other party's step is
  `409 invalid_state`; an unknown step or state is `422`. Every mark is audited with its scope and request id.

## 4. Who reads it

- The client: `GET /v1/client/engagements/{id}/offboarding`, and the engagement's overview page shows the steps
  once the engagement has ended.
- The provider: `GET /v1/provider/{provider}/engagements/{id}/offboarding`, and the console queue items above.
- Both sides get `engagement.offboarding_step {engagement_id, step, state, done_at}` on their event topics for
  every step that settles.

## 5. The closing e-mail

What it says: what ended and when, then one line per step from the record (the hours, the export, the access,
the machines, the kept data) and the retention the client chose. No price. It is signed by the provider, with
the deployment's brand on its last line.

How it goes: the transaction that settles `closed` queues one job `engagement.offboard_mail` per owner of the
organization (members and users that are not archived). So the record closes exactly when its e-mails are owed,
and each is queued once. The worker sends each on its own:

- it reads what it needs, releases its connection, and only then talks to the mail server — no transaction and
  no lock waits on the network, and a send has 30 seconds;
- a failing send retries with the queue's backoff (30 s doubling to an hour) and is parked after 12 tries, where
  staff see it; one owner's bad address neither repeats another owner's mail nor retries for ever;
- an owner who left the organization since gets nothing; a deployment that sends no mail
  (`EVER_OPS_MAIL_PROVIDER=none`) completes the job unsent, with a warning in the log;
- a mail can go twice only if the worker dies between the send and the job's completion.

An organization nobody ever claimed has no owner: the step says so and closes.

The record's texts do not name the product: a step's detail is the same on a provider's own front.

## 6. Data

Migration `20261101003500_engagement_offboarding.sql`: table `engagement_offboarding_steps`
(`engagement_id`, `step`, `position_order`, `marked_by`, `state`, `actor`, `detail`, `done_at`), readable by the
engagement's organization and provider (row-level security, read only); written by the worker and by the API's
marks.

## 7. Limits and what is not built

- **Not built:** the webhook `engagement.offboarding_step` for a provider's own front. The event is on the
  topics, not in the webhook catalogue.
- **Not built:** the two-person wipe as a request / confirm flow (`offboarding.confirm_wipe`). The provider is told
  on its queue and staff confirm; the provider's request is not recorded as its own act.
- **Not built:** a system mark for `final_hours` from an acknowledged usage report. Ever Now has no usage-report
  route.
- **Not built:** a screen where the operator marks steps. The API and the queue item exist; the marks are made
  through the API.
- A step's `detail` can still be rewritten by the system pool after the step settled (the guard freezes the
  state, the actor and the time, not the text); nothing in the code does.
- The periodic pass opens one short transaction per open record every five minutes and has no filter for the
  records that cannot move.
