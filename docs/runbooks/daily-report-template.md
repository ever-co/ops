# Runbook — daily report (Ever Ops, every provider)

For operators of any provider working in the Ever Ops console (Sample Agency names are examples). One report per
engagement per client working day, written and sent by the operator under their own name. For a **team** engagement:
one report for the whole team, by the team's lead operator (§Team variant).

> **What is built.** The API of a stored report: the operator reads and edits its draft and marks it sent
> (`…/console/daily-reports/{id}`, `…/send`), and the customer reads it once sent. **Not built:** the job that creates the
> report and its draft 60 min before send time ([spec §7](../specs/operator-console-spec.md)), the schedule, the hours rollup, and posting the report to
> the client's channel and e-mail list.

> **Key rules.** A fully automated engagement gets the automated daily summary instead of an operator's report.
> Before its first slot an operated engagement sends no report. **Hours used** shows the hours remaining of what the
> client bought **on Ever Now** (more hours are bought there, never from you or Ever Ops); the same day's minutes go
> into Ever Ops's usage report.

## Rules

1. **Send time:** default 17:30 in the **client's** timezone on their working days (kickoff brief
   §6). Late is worse than short: a 3-line report on time beats a perfect one tomorrow.
2. **From you, about the work.** First person plural for the team ("we merged…"), agent names for
   who did what. You are the author; the agents are your team.
3. **Five sections, fixed order:** Done · Next · Blocked · Decisions needed · Hours used. Optional
   sixth: Ideas. Omit empty sections except Hours used.
4. **One line per item**, starting with a verb, ending with a link (PR, ticket, thread). No line
   longer than two sentences. Target ≤ 300 words.
5. **Decisions are numbered questions with options**, so the client can answer "1: A, 2: yes".
6. **Hours in billable hours** (6-minute increments, nearest), today + week-to-date + hours remaining (bought on Ever
   Now) or weekly cap; direct engagements: today + week-to-date only. Human hours on a separate line, only if
   pre-agreed. When fewer than 20 % remain, add one line: "More hours: <Ever Now profile link>".
7. **Never include:** token counts, model names, costs, prompts, internal notes, rejection reasons,
   internal hostnames or tools, blame, or anything not yet released to the client.
8. **Bad news first and plainly**: a slipped date, a mistake we shipped, a risk. Say what we are
   doing about it.
9. **Same content to chat and e-mail.** Chat: the report as one message in the agreed channel
   (thread replies go under it). E-mail: subject `Daily update — <Client> — <Mon 27 Oct>`.
10. **No activity day:** send one line only if something is blocked on the client ("No agent work
    today: waiting on staging credentials from Sam, see #12"). Otherwise skip and log the skip.

## Template

```markdown
**Daily update — <Client> — <Weekday DD Mon>**  ·  <operator name>, operator for <agent names>

**Done**
- <Verb> <what> — <agent> · <link>
- ...

**Next** (by tomorrow's update)
- <Agent>: <task in progress> → <expected state> · <link>
- ...

**Blocked**
- <What> — needs <what> from <whom> since <day/time> · <link>

**Decisions needed**
1. <Question>? A) <option> B) <option> — we will go with <default> on <day> if we don't hear back.
2. ...

**Hours used**
Today <h.h> h (<agent> <h.h>, <agent> <h.h>) · Week <h.h> h · Remaining <h.h> h of <N> bought
<Human hours, if any: <name> <h.h> h — <what, pre-agreed on <date>>>

**Ideas** (optional)
- <One suggestion with the reason and the cost in hours>
```

## Good example

```markdown
**Daily update — Acme — Tue 28 Oct**  ·  Dana Petrova, operator for Jolt and Rex

**Done**
- Merged invoice PDF export with tests for 3 currencies — Jolt · github.com/acme/api/pull/412
- Fixed the flaky checkout e2e (race on cart reload), CI green 5 runs in a row — Rex · #418
- Answered Sam's question on refund rounding in #billing — Jolt · thread

**Next** (by tomorrow's update)
- Jolt: refunds API, PR ready for your review by noon
- Rex: Playwright coverage for the admin invoice list (8 scenarios)

**Blocked**
- Staging deploy of #412 — needs the STAGING_SMTP secret added in your CI by Sam, since Mon 15:00

**Decisions needed**
1. Refunds over 30 days: A) reject in the API B) allow with a manager flag — we will build A on
   Thursday if we don't hear back.

**Hours used**
Today 9.4 h (Jolt 5.6, Rex 3.8) · Week 17.2 h · Remaining 22.8 h of 40 bought

**Ideas**
- The invoice service builds PDFs synchronously; a queue would cut p95 from 4 s to < 1 s.
  About 6 operated agent-hours. Want it after refunds?
```

Why it is good: every line is a fact with a link; the blocker names a person and a time; the
decision has options and a default; hours add up; the idea is costed and optional.

## Bad example (do not send)

```markdown
Hi team!! 🚀 Great progress today! Jolt worked really hard on lots of things, including the
invoice stuff and some refactoring of the auth module which was messy. We used about 3.1M tokens
(mostly Opus) so it was an intense day. Rex had some issues with tests but the reviewer bot
rejected it twice so I fixed it myself. Tomorrow we'll keep going on everything. Let us know if
you have questions! Hours: a lot, will send later.
```

| Problem | Rule broken |
|---|---|
| Cheerleading, emoji, no facts or links | 4 |
| "refactoring of the auth module" — out-of-scope work the client never asked for, mentioned casually | Review checklist A (scope) — should never have shipped |
| Tokens and model name | 7 |
| Rejection story and internal tooling | 7 |
| "keep going on everything" — no Next items | 3, 4 |
| No hours | 6 |
| No decisions asked though refunds policy is open | 5 |

## Team variant (team engagements)

One report for the team, sent by the **lead operator** (or their coverage) under their own name;
other operators on the team add their members' lines to the draft before T−15 min. Same rules 1–10,
with these changes:

- **Header** names the team: `Daily update — <Client> — <date> · <Team name>, led by <lead>`.
- **Done** and **Next** are grouped **per member** (agents by name, humans by short name); a member
  with working minutes today must appear in Done or Next.
- **Blocked** and **Decisions needed** stay team-wide (one list, numbered across the team).
- **Hours used** follows the team's **billing mode** (shown as its badge in the header line):
  **"Billed as a team"** → **team-hours** (the billable unit, [metering spec](../specs/metering-billing-spec.md) §4A: the union of the members' working time per
  day, rounded to the nearest 6 minutes — never the sum): today, week, hours
  remaining; underneath, working hours per member for transparency. **"Billed per member"** → each
  member's billed hours today and this week (idle members show 0), then the hours remaining. Pre-agreed extra human hours on a separate line in both modes.
- **Automated members** (no operator) appear in Done / Next like the others, marked
  "(automated)"; their gated actions waiting for the client's approval (under `buyer_approves`, or untrusted kinds
  under `provider_decides`, every merge, and any production deploy not covered by an automated agent's `no_gate` standing
  consent) are listed under **Decisions needed** ("Approve in
  your Ever portal: <action> · <link>"); actions that ran without approval under the client's chosen gate mode are
  listed in Done like any other work.
- A **human-only** engagement uses the single-engagement template with **Hours used** = hours
  logged today / this week and how many are still waiting for the client's weekly approval.

```markdown
**Daily update — <Client> — <Weekday DD Mon> · <Team name>**, led by <lead name>

**Done**
- *<Member>*: <Verb> <what> · <link>
- *<Member>*: ...

**Next** (by tomorrow's update)
- *<Member>*: <task in progress> → <expected state> · <link>

**Blocked**
- <What> — needs <what> from <whom> since <day/time> · <link>

**Decisions needed**
1. <Question>? A) … B) … — we will go with <default> on <day> if we don't hear back.

**Hours used**
Team today <h.h> team-h · Week <h.h> team-h · Remaining <h.h> of <N> bought
(working hours: <agent> <h.h>, <agent> <h.h>, <human> <h.h>)
```

Example (Sample Agency's "Jigsaw Squad" team):

```markdown
**Daily update — Acme — Wed 29 Oct · Jigsaw Squad**, led by Ada Novak

**Done**
- *Eider*: Merged the NestJS refunds module with migrations and tests · github.com/acme/api/pull/431
- *Lantern*: Reviewed Eider's PR and fixed two Angular forms on the admin refunds page · #432
- *Dapple*: Playwright suite for refunds, 12 scenarios, green 3 runs · #433

**Next** (by tomorrow's update)
- *Eider*: refunds webhook to the accounting service, PR by noon
- *Dapple*: performance baseline for the invoice list

**Decisions needed**
1. Partial refunds: A) by line item B) by amount — we will build A on Friday if we don't hear back.

**Hours used**
Team today 7.2 team-h · Week 15.6 team-h · Remaining 24.4 of 40 bought
(working hours: Eider 5.4, Lantern 3.1, Dapple 4.0)
```

## Weekly variant (Friday)

Replace **Done** with **This week** (3–7 headline outcomes), add **Next week** (plan), keep
Blocked/Decisions/Hours, and add the weekly demo link (see
[engagement lifecycle](engagement-lifecycle.md)). Teams: the weekly variant keeps the per-member
grouping and adds one line on member changes, if any.

## Pre-send checklist

- [ ] Every Done line links to something the client can open.
- [ ] Nothing in the report is still waiting for review.
- [ ] Hours match the diary/meter for today and the week (teams: team-hours match the team-hour
      rollup, member hours match each instance's meter).
- [ ] Nothing names Ever Ops internals or another provider; where the platform is named it is "Ever"; the report is
      from your provider's operator about your provider's work; the hours match the day's usage report.
- [ ] Forbidden content scan: tokens, model names, internal hosts, prompts, costs.
- [ ] Sent to the right channel **and** e-mail list, and marked as sent in Ever Ops.
