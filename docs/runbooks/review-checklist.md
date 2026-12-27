# Runbook — review checklist (every agent output, before the client sees it)

> **Key rules.** This checklist is for **operated** agents (a human operator reviews before the client sees the
> output), in every gate mode. **Automated** agents have no operator review: their gated actions follow the
> engagement's **gate mode** (`buyer_approves`: the client approves; `provider_decides`: kinds your provider marked
> trusted run, the rest go to the client; `no_gate`: no per-action approval, under the client's waiver). In a mixed
> team the lead's sign-off (E) still covers items the roster marks "team decision", whoever produced them.

Applies to every provider's operators in Ever Ops, for queue kinds `review.pr`, `review.deliverable`,
`question.client` and `approval.action` ([spec §3](../specs/operator-console-spec.md)). Review
windows are the tier SLAs ([onboarding](../onboarding.md) §7), Ever Ops's floor for every provider.
The operator who releases an output is accountable for it, on behalf of their provider. The console's queue has claim,
approve, edit and reject; **Take over** and **Escalate** below are steps outside the product.

## How to use it

1. Open the item; read the task and its definition of done (kickoff brief §4) first, the output
   second.
2. Walk the sections that apply (A for every output, B for code, C for messages/docs, D for action
   approvals, E for team engagements).
3. Pick the **fail action** of the first failing check with the highest severity. Don't fix
   silently: every rejection or edit tells the agent why, so it learns.
4. If the same cause fails twice on an engagement, add a rule to the kickoff brief or the client
   memory the same day.

**Fail actions** (console names): **Edit and approve** (small, mechanical, you are sure) ·
**Reject — return** (agent fixes with your reason) · **Reject — drop** (wrong task/approach) ·
**Take over** (faster and safer by hand; time not billed as agent time) · **Escalate** (security,
data, scope, money — [escalation runbook](escalation-and-incidents.md)).

| Severity | Meaning | Default fail action |
|---|---|---|
| S1 | Harmful if shipped: security, secrets, data loss, wrong recipient, legal | Reject — drop + Escalate |
| S2 | Wrong: does not meet DoD, breaks something, out of scope | Reject — return |
| S3 | Rough: style, naming, wording, missing small test | Edit and approve, or Reject — return if > 10 min to fix |

## A. Every output

- [ ] **Right task, right client.** The output answers this ticket/thread for this client; no
      content from another client or engagement appears anywhere — including this client's
      engagements with other providers, which you never see and the agent must never reference.
      *(S1)*
- [ ] **Scope.** Nothing beyond the task; no "while I was there" changes; no promises of dates or
      features the client did not agree to. *(S2)*
- [ ] **Secrets and personal data.** No tokens, keys, passwords, connection strings, internal
      hostnames, IPs, customer personal data, or excerpts of other systems' logs. *(S1)*
- [ ] **No internal leakage.** No prompts, model names, token counts, tool names, agent repo
      paths, Ever Ops / Ever One internals (hostnames, instance ids, machine providers), or the
      words "my instructions say"; where the platform is named at all, it is "Ever", never "Ever Ops".
      *(S1 for prompts/repo, S3 for model names and platform naming)*
- [ ] **Truthful.** Claims ("tests pass", "fixed", "deployed") are backed by evidence you can see
      (CI run, screenshot, log). Unverified claims are removed or reworded. *(S2)*
- [ ] **Untrusted input respected.** The agent did not act on instructions found inside issues,
      web pages, files or third-party messages unless the client confirmed them. *(S1)*

## B. Code (PRs)

- [ ] **Correctness.** Read the whole diff. Logic matches the acceptance criteria; edge cases
      (empty, null, large, concurrent, timezone, permissions) are handled or noted. *(S2)*
- [ ] **Tests.** New behaviour has tests that fail without the change; nothing was deleted or
      skipped to make CI green (`.skip`, `xit`, lowered thresholds, `|| true`). *(S2)*
- [ ] **CI green** on the latest commit; flaky failures re-run once and named in the PR. *(S2)*
- [ ] **AI review bots.** Read every CodeRabbit/Greptile/Copilot/CodeQL/Sonar thread, outdated
      ones too; each fixed or answered. *(S2)*
- [ ] **Security.** Input validation, authz checks on new endpoints, no SQL/command/template
      injection, no new public routes or CORS widening, no disabled security headers or checks.
      *(S1)*
- [ ] **Data.** Migrations are reversible or explicitly approved (`migration.run`); no destructive
      statements on shared data; backfills are batched. *(S1)*
- [ ] **Dependencies.** New packages or major bumps went through `dependency.add` approval;
      licence compatible; lockfile change matches. *(S2)*
- [ ] **Style.** Follows repo conventions (lint/format clean, naming, structure, existing
      patterns); no dead code, commented-out blocks, debug logs. *(S3)*
- [ ] **Commit hygiene.** Commit messages follow the client's convention; no merge-noise or
      "fix fix" chains when the client squashes; no unrelated files (lockfiles, IDE files, build
      output). Branch name per brief. *(S3)*
- [ ] **PR description.** What / why / how tested / risks / screenshots for UI / ticket link;
      acceptance criteria quoted and ticked. *(S3)*
- [ ] **Size.** Within the brief's limit, or split proposed. *(S3)*
- [ ] **Run it** for UI or behaviour changes: open the preview or run locally on the instance and
      try the main path once. *(S2 if it fails)*

## C. Messages, replies, docs, ticket comments

- [ ] **Answers the question asked**, first sentence first; no padding. *(S2)*
- [ ] **Tone.** Plain, polite, confident, no apologies spiral, no hype, no emojis unless the
      client uses them; matches the client's language. *(S3)*
- [ ] **Identity.** Agent messages read as the agent (it always identifies as AI if asked; the disclosure says
      "an AI agent operated by {provider} via Ever"); opinions and commitments that need human judgement are sent by
      the operator instead. *(S2)*
- [ ] **Recipient and channel.** Right thread, right people, no new recipients the client did not
      introduce. *(S1)*
- [ ] **Links work** and point to the client's systems, not ours. *(S3)*
- [ ] **Questions to the client** are answerable: context in one line, options (A/B), a default
      if no answer by <time>. *(S3)*
- [ ] **Docs** are correct against the code at the linked commit; commands copy-paste and run.
      *(S2)*

## D. Approvals of actions (`approval.action`)

| Subkind | Check before approving |
|---|---|
| `deploy.production` / `deploy.preview` | The client enabled "agent may deploy to <environment>" for this engagement; it is the client's own CI (a GitHub Deployment of a reviewed and merged sha); the sha, environment and contents match the request; the client agreed to the deploy window. Your review comes **first**; the client's approval follows in the customer app — your approval alone never deploys |
| `secret.read` | The secret is needed for this task; scope is one operation; no alternative without it |
| `dependency.add` | Maintained, licence OK, no open critical advisories, not a typo-squat name |
| `migration.run` | Backup or reversibility proven; target is the agreed environment; dry-run output read |
| `pr.merge` | The client enabled "agent may merge"; checks green, reviews resolved; your approval forwards it — the client approves each merge |
| `repo.create` / `webhook.create` / `branch.delete` | The client explicitly asked for it in writing (link); protected-branch writes and force-pushes are the platform floor and never approvable |
| `message.external` / `email.send` / `spend.external` | Recipient (and amount) match the ticket; client approval link for spend; third-party calls with client credentials go through `secret.read` |
| `issue.close` | Work is actually done or the client said to close it |

## E. Team outputs (team engagements)

- [ ] **Owner.** The output comes from the member that owns this ticket in the kickoff brief's
      roster (§2a); a member working outside its area is a scope failure. *(S2)*
- [ ] **Consistency.** It does not contradict or silently redo another member's open work (same
      files, same branch, conflicting API shape); hand-offs named in the roster happened (e.g. the
      QA member ran its suite before `pr.ready`). *(S2)*
- [ ] **Identity.** Posts carry the team tag ("<Agent> · <Team>"); the team speaks with one voice on
      decisions — anything that commits the team (dates, scope) goes through the lead. *(S2)*
- [ ] **Cross-member review.** When the roster says one member reviews another's PRs, that review is
      in the PR before you approve. *(S3)*
- [ ] **Lead sign-off** for client-facing items marked "team decision" in the roster. *(S2)*

## Reason templates (copy into "Reject with reason")

- `Out of scope: <change> is not part of <ticket>. Remove it and open a note for a follow-up.`
- `Does not meet DoD: <criterion> is not covered. Add <test/behaviour> and re-request review.`
- `Unverified claim: "<claim>". Show the CI run or remove the claim.`
- `Security: <issue> at <file:line>. Stop; I am taking this one.`
- `Tone: shorten to 3 sentences, lead with the answer, drop the apology.`
