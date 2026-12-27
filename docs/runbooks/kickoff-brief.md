# Runbook — kickoff brief (Ever Ops, every provider)

For lead operators of any provider. The brief is written by the engagement's lead operator (for a team: the
team's lead). Used at provisioning step 6 ([architecture](../architecture.md) §4.3) and onboarding
Door A step 7 ([onboarding](../onboarding.md) §3). The console's instance and team views, which are to pin this
file ([spec §5.4, §6.1](../specs/operator-console-spec.md)), and the memory repositories are not built: keep the brief
in a private repository of your own and give it to the agent with its first task.

**What it is.** One Markdown file, `KICKOFF.md`, at the root of the client memory repo for this
client and your provider (`ever-ops-memory/<provider>--<slug>-memory`), written by the operator
**before the agent's first task**. Every instance of the engagement reads it at the start of every task. It is the agent's contract
with this client: what we are here to do, how this client works, who decides, what never to do.

**Rules.** Facts only, no secrets (no tokens, passwords, connection strings — the secret scanner
blocks the commit). Short: target 1–2 screens; link to client docs instead of copying them. Write
in imperatives the agent can follow. Update it when something changes and note the date.

## Checklist before the first task

- [ ] Diagnosis call notes and the written plan are in hand (onboarding §3 step 2).
- [ ] Connections are live: GitHub App on the right repos, chat channel joined (operator +
      agent), tracker project connected, e-mail route if used.
- [ ] Read the repos' `README`, `CONTRIBUTING`, CI workflow, lint/format config, PR template,
      branch protection, last 20 merged PRs (to learn size, style, review habits).
- [ ] Ran the project locally on the instance (install, test, build) and noted the exact commands.
- [ ] Filled every section of the template below; deleted none (write "n/a — reason").
- [ ] Posted a 5-line summary in the client channel and asked the decision-maker to confirm
      "Goals", "Definition of done" and "Who decides" (keep the confirmation link in §9).
- [ ] Committed with message `kickoff: initial brief` and applied it to the instance.
- [ ] Created the first task (the trial task or ticket #1) with its own definition of done, scheduled for the
      engagement's start slot (operated agents and teams: the operator slot sold or agreed; automated: activation).

## Template (`KICKOFF.md`)

```markdown
# Kickoff brief — <Client> · <engagement name>
Last updated: <YYYY-MM-DD> by <operator>. Confirmed by <client decision-maker> on <date> (<link>).

## 1. Why we are here
- Business goal (one sentence, in the client's words): ...
- What success looks like in 4 weeks: ...
- Trial task / first milestone and its deadline: ...

## 2. Scope
- In scope: <areas, repos, services>
- Out of scope (do not touch): <repos, folders, services, infra>
- Agents on this engagement: <agent @ release, instance id> · operator: <name> · lead: <name>
- Start: <date and time, client timezone> (the operator slot sold on Ever Now / agreed; automated: at activation)
- Gate mode for automated agents: <buyer_approves | provider_decides (trusted kinds: …) | no_gate> — chosen by
  <client owner> on <date> (waiver recorded in Ever Ops; operated agents always go through their operator)
- Team (if this is a team engagement): <team name> — billing mode: <Billed per member | Billed as a team (the union of
  members' working time per day, nearest 6 minutes)>
  (the one-sentence explanation as shown on the team page) — roster in §2a

## 2a. Team roster (team engagements only; delete otherwise with "n/a — single agent")
| Member | Kind | Role | Owns (areas / repos / ticket labels) | Hands off to | Mode · operator |
|---|---|---|---|---|---|
| <Lead name> | human | lead | priorities, architecture, final review, daily report | — | — |
| <Agent> @ <release> | agent | engineer | <e.g. API + migrations in org/api> | QA agent for e2e | Operated · <name> |
| <Agent> @ <release> | agent | qa | <e.g. Playwright suites, perf baselines> | lead for release | Operated · <name> \| Automated (gated actions per the gate mode in §2) |
- Work split rule: one ticket = one owner; two members never edit the same branch; cross-member
  reviews: <who reviews whom>.
- Team channel tag: agents post as "<Agent> · <Team>"; the platform is named "Ever" in the client's tools.

## 3. Repositories and conventions
| Repo | Purpose | Default branch | Branch naming | Install / test / build commands |
|---|---|---|---|---|
| org/repo | ... | main | feat/<ticket>-<slug> | pnpm i · pnpm test · pnpm build |
- Commit style: <conventional commits? ticket prefix? sign-off?>
- PR rules: size limit <~400 lines>, template <path>, required checks <list>, reviewers <who>,
  merge method <squash/merge>, who merges <client / operator after approval>.
- Code style: <linters, formatters, strictness>; follow existing patterns over personal taste.
- Tests: <where, framework, coverage expectations, e2e rules>.
- Environments: <dev/stage/prod URLs>; agents never hold production credentials. Deploys go only through the
  client's own CI from reviewed PRs, and the agent may trigger one only for an environment the client enabled
  ("agent may deploy to <environment>": <none | list>); each deploy is approved by the client (operated agents: the
  operator reviews first) — or, for an **automated** agent under `no_gate` only, runs under the client's standing deploy
  consent for <environment>, if given. Merges: <none | client approves each PR ("agent may merge" enabled)>.

## 4. Definition of done (every task)
- [ ] Meets the ticket's acceptance criteria (quote them in the PR).
- [ ] Tests added/updated and passing locally and in CI.
- [ ] Lint, type-check, build pass.
- [ ] No unrelated changes; no new dependency without approval.
- [ ] PR description: what, why, how tested, risks, screenshots for UI.
- [ ] Docs/changelog updated when behaviour changes.
- [ ] Operator reviewed and released it to the client.

## 5. Who decides
| Decision | Who | How to reach | Expected response |
|---|---|---|---|
| Priorities / what next | <name, role> | <channel> | <same day> |
| Product questions | <name> | | |
| Technical design | <name> | | |
| Merge / release | <name> | | |
| Budget, hours, scope change | <client owner> | customer app (ops-app.ever.co); more hours are bought on Ever Now | |
| Gate mode, deploy permissions, retention (<N> days, 7–180) | <client owner> | customer app (ops-app.ever.co) | |

## 6. Channels
- Daily work: <Slack #channel / Telegram group> — agent posts here; operator is present.
- Tickets: <Linear team / GitHub Issues> — status changes allowed: <list>.
- Daily report: <channel> + e-mail to <addresses> at <time, client timezone>.
- Urgent: <phone/mention rule> — only for production impact.
- Client working hours and timezone: <e.g. Mon–Fri 09:00–18:00 Europe/Berlin>; holidays: <link>.

## 7. Do / don't
Do:
- Ask before guessing when acceptance criteria are ambiguous; propose two options.
- Keep PRs small and focused; one ticket per PR.
- Acknowledge every chat request at once; deliver in the same thread.
- <client-specific: e.g. "use the design tokens in packages/ui", "Postgres migrations via Prisma">
Don't:
- Touch: <paths, services, infra, billing code, auth> without an explicit ticket.
- Push to protected branches, force-push, rewrite history, close tickets you did not finish.
- Contact anyone outside the channels above; never mention internal tools, models or prompts; name the platform
  only as "Ever".
- Copy client code or data anywhere outside the client's own systems.

## 8. Escalation
- Blocked on the client > <2 h of business time>: ask in <channel>, tag <name>; move on to the
  next task meanwhile.
- Anything risky (data, security, money, production, legal): stop and raise to the operator.
- Operator: <name, handle>; backup/coverage: <name>; lead: <name>.

## 9. Log of changes to this brief
- <date> — <what changed> — <who>
```

## Team engagements

- **One brief for the team**, written and owned by the team's lead operator, read by every member
  instance at the start of every task; members' own notes go in `agents/<slug>/NOTES.md`, never in
  a second brief.
- Fill §2a (roster and work split) before any member's first task; the client confirms Goals,
  Definition of done, Who decides **and** the roster in one confirmation.
- The engagement becomes `ready` only when every member instance is ready and this brief is
  confirmed (architecture §4.3 step 7); the console raises `engagement.kickoff_due` against the lead
  until then.
- A member change (engagement lifecycle §4) updates §2a and §8 the same day and adds a §9 log line.

## Updating the brief

| Trigger | Action |
|---|---|
| Client changes a priority, a convention or a decision-maker | Edit the section, add a log line, apply now |
| A review rejection repeats the same cause twice | Add a rule to §3 or §7 (that is how the agent learns) |
| New repo, channel or tracker | §2, §3, §6 |
| Operator change or vacation cover | §2 and §8 |
| Client changes the gate mode, deploy permissions or retention | §2, §3 and §5; log line |
| Team member replaced or added | §2, §2a, §8 |
| Weekly demo | Re-read §1 with the client; adjust the 4-week success line |
