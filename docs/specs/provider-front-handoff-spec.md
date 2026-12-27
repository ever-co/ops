# Provider front hand-off: a provider's own client app links into Ever Ops

> **Naming.** This is an Ever Ops document, so it names Ever Ops. The provider's own front decides its own words. Sample
> Agency's app says "See the work, via Ever" and never "Ever Ops". Nothing here requires a provider front to name
> Ever Ops.

---

## 0. Why

A provider may run its own client front, for example app.sample-agency.example.com: there a client of Sample Agency
reviews the agency's people, hires on Ever Now, sees "My hires", and asks to stop a hire. Watching and steering the
work happens in Ever Ops's customer app, and Ever Ops also runs the ending of an engagement.

For that to work without staff typing anything, the front needs four things from Ever Ops:

1. **A place to land:** stable per-engagement pages and the same Ever ID on both sides.
2. **A way to read state and file the stop:** an API key policy, and a contract for events and polling.
3. **The provider's own look** on the pages the client lands on.
4. **A clear answer** to what a stop means: notice, minimum term and unused hours.

> **What is built.** `/engagements/{id}` and its `overview` page, sign-in with Ever ID, `customer_signin_hint` on the
> activation page, reading engagements and filing an end request with a provider key (`provider.engagements.read` /
> `.write`), the offboarding record with its steps (§3.3, [`offboarding-spec.md`](offboarding-spec.md)) and provider
> webhooks with `engagement.state_changed`. **Not built:** the other tabs of §2.3, the silent `signin=ever_id` start,
> the `provider.engagements.end_request` scope, the DTO fields and list filters of P3, the dated end request of P4
> (`reason`, `client_request_ref`, `effective_at` and the job `engagement.end_due`), the webhooks
> `engagement.end_requested` and `engagement.offboarding_step`, and the provider band of §4.

## 2. Stable engagement links and "Continue with Ever ID"

### 2.1 Purpose

A front deep-links into the customer app's per-engagement pages, and the client signs in with the same Ever ID on
both sides. The customer-app spec designs both (§2.1, §6.2); this section **promises the URLs** as a contract that
other products link to.

### 2.2 Design

1. **The relying party.** Discovery, PKCE, JWKS, ID-token validation and identity linking, exactly as
   [`customer-app-spec.md`](customer-app-spec.md) §2.1 and [`api-spec.md`](api-spec.md) §1.3 describe.
   - The Ever ID issuer is configured directly (`auth.ever.co` on `ops-app.ever.co`), each environment with its own
     client `ever-ops-{env}`. Registering those clients in Ever ID is an operator step.
   - The `/login` button order is the one of customer-app-spec §2.1 and §2.2.
2. **The customer area routes of customer-app-spec §6**, in the order a provider front needs them:
   1. `/engagements/:id/overview`
   2. `/engagements/:id/diary`
   3. `/engagements/:id/hours`
   4. `/engagements/:id/approvals`
   5. the other tabs
3. **The URL contract below is stable** (§2.3).
4. **A sign-in hint** (not built). A deep link may carry `signin=ever_id`, and a signed-out visitor is then taken through
   Ever ID with as few clicks as possible (§2.3 rules 3–4).
5. **Ever ID at activation for Ever ID providers.** A provider whose clients already use Ever ID sets
   `customer_signin_hint = ever_id` (provider setting; `ever_id` or none, default none). The activation door (`/activate/<token>`) then offers
   "Continue with Ever ID" first, so the client's first identity in Ever Ops is the same one as on the front.

### 2.3 Contract

| URL (on `ops-app.ever.co`, `ops-app-stage.ever.co`, `ops-app-dev.ever.co`) | Lands on | Stable |
|---|---|---|
| `/engagements/{id}` | `303` → `/engagements/{id}/overview` | yes |
| `/engagements/{id}/{tab}`, where `tab` ∈ `overview`, `team`, `hours`, `time`, `connections`, `approvals`, `diary`, `usage`, `settings` | the tab of [`customer-app-spec.md`](customer-app-spec.md) §6.2 | yes |
| `/engagements/{id}/activate` | the activation flow (customer-app-spec §6.14) | yes |
| `/agents/{instance}/diary` | one instance's diary (customer-app-spec §6.4) | yes |

Rules:

1. **The id.** `{id}` is the engagement's UUIDv7, exactly as the provider API returns it. The provider API also
   returns these URLs ready-made (§3.2 P3 `links`), so a front never builds one itself.
2. **Tabs that do not apply** answer `303` to `overview`, never `404`. Examples: `diary` on a human engagement, or
   `time` on an agent engagement. A front can then use one link shape for every kind.
3. **Signed out.** The visitor goes to `/login?next=<path>`, using the existing same-origin `safe-next`.
4. **The `signin=ever_id` hint.**
   - The app starts the Ever ID flow at once with `prompt=none`, a silent attempt.
   - If the attempt succeeds, the callback (state, nonce and PKCE checked as in §2.1) lands on `next`.
   - If it answers `login_required` or `interaction_required`, `/login` shows "Continue with Ever ID" first.
   - The silent start sets only the sealed `ops_oidc` cookie. No session exists until the callback verifies.
   - A silent start runs only with `signin=ever_id`, and only for configured issuers.
   - An Ever ID identity links to an existing user with the same e-mail automatically only when the e-mail's domain
     is verified for one of the user's orgs. Otherwise `409 identity_link_conflict` waits for staff; rule 5 of §2.2
     is what avoids the conflict in the first place.
5. **Not a member** of the engagement's org: a real `404` page. It says *"This engagement isn't in any of your
   organizations. You're signed in as <e-mail>."*, with **Switch account** and *"Ask an owner of the organization
   to invite you."* It never names the org.
6. **Member of several orgs:** the engagement's org becomes the active org.
7. **Ended engagement:** read-only, and reachable through the retention window. After the wipe, `overview`
   shows the closing summary. The row stays, the content is gone.
8. **Renames.** A renamed path keeps a `301` from the old one for 12 months. Unknown query parameters are ignored.

### 2.5 Acceptance criteria

1. **Already linked.** A client with an Ever ID session and a linked identity clicks "See the work, via Ever" on
   `app-dev.sample-agency.example.com`. They land on `ops-app-dev.ever.co/engagements/{id}/diary` signed in, with no
   further click.
2. **Signed out of Ever ID.** The same link shows `/login` with Ever ID first. After sign-in the client lands on
   the diary.
3. **Not a member.** A non-member gets the `404` page of rule 5, and no engagement data is in the response. As a
   control, a member gets the page.
4. **Tabs that do not apply.** `diary` on a human engagement answers `303` to `overview`.
5. **State check.** A forged `state` on the callback after a silent start ends on the real `401` page, and no
   session is created.
6. **URL contract test.** A route test covers every URL in the contract table. Renaming a route without its
   `301` fails it.
7. **Activation.** The activation page of a `customer_signin_hint = ever_id` provider shows Ever ID first. As a
   control, other providers keep the default order.

---

## 3. The provider API for a provider's own client front

### 3.1 Purpose

The front shows each hire's state and offboarding steps, and files the client's stop, without anyone typing
it in, through the provider API. Two documented policies would stand in the way; P1 below settles them:

- "Sample Agency uses keys for release CI only".
- `integrates_via = ever_now_only`, read as "Sample Agency's systems do not talk to Ever Ops"
  ([`api-spec.md`](api-spec.md) §4.4: "sample-agency.example.com does not call these endpoints").

The front also needs two pieces:

- **A join** from the front's own request to the Ever Ops engagement.
- **A push** of the events the front needs to the provider's endpoints.

### 3.2 Design

**P1. Policy: `integrates_via` governs sales doors, not operations.** A client front exists so that clients can see
what operators are doing, and that happens in Ever Ops.

| | `ever_now_only` | `direct_only` | `ever_now_and_direct` |
|---|:-:|:-:|:-:|
| Direct hire / trial doors (`/start…`), `POST /leads`, signed hand-off key | — | ✓ | ✓ |
| "List on Ever Now" | ✓ | — | ✓ |
| Read its own customers' engagements by key, file end requests by key, provider webhooks (this section) | ✓ | ✓ | ✓ |
| Deep links to existing engagements' pages | ✓ | ✓ | ✓ |

With this reading:

- `ever_now_only` still keeps Sample Agency's integration Ever Now-only by construction. No Sample Agency page can start
  a sale or a trial in Ever Ops, and every purchase stays on Ever Now.
- It does not stop Sample Agency's own systems from following the engagements those purchases create.

**P2. A key for a client front.** The provider owner mints one `ops_prov_` key per environment (for example
"app.sample-agency.example.com (prod)"). Its scopes are exactly:

- `provider.engagements.read`
- **`provider.engagements.end_request`**, a narrow scope

The key should have an IP allow-list and an expiry of at most 365 days.

The narrow scope is not built: `POST /engagements/{id}/end-request` takes `provider.engagements.write`. By design it:

- Grants `POST /engagements/{id}/end-request` and nothing else.
- Goes to `provider_owner` and `provider_admin`, may be put on a key, and joins the closed vocabulary of
  [`api-spec.md`](api-spec.md) §1.3.2.
- The route accepts it or `provider.engagements.write`.

A client-front key therefore cannot send plans, change teams, propose caps or touch trusted actions.

**P3. The join** (not built). The engagement DTO (`GET /engagements[/{id}]`) carries:

- **`origin_ref`**: the `engagement_ref` of the Ever Now purchase that created the engagement, when that value is
  not one of Ever Ops's own engagement ids. It is opaque, at most 64 characters of `[A-Za-z0-9-]`, and set once.
  For the import ([`integrations-spec.md`](integrations-spec.md) §1.7 step 2,
  [`metering-billing-spec.md`](metering-billing-spec.md) §8.1 step 2):
  - An unknown `engagement_ref` is neither a match nor an error.
  - The import goes on to the other keys and stores the value as `origin_ref` on the engagement it creates.
  - A "buy more" ref, which is one of Ever Ops's own engagement ids, tops up that engagement and sets nothing.
- **`ever_now.slot_ids[]`**: every Ever Now slot whose pool feeds the engagement.
- **`end_request`**: `{state: none | requested | due | ended, requested_at?, effective_at?, client_request_ref?}`.
- **`offboarding`**: `{steps: [{step, state: pending | done | skipped, done_at?}]}`, with the steps of §3.3.
- **`links`**: `{overview_url, diary_url, hours_url, approvals_url}`, absolute URLs of the §2.3 contract on this
  instance's origin.

The list takes three filters: `?origin_ref=`, `?ever_now_slot_id=` and `?updated_since=` (RFC 3339).

**P4. The end request, made for a front** (not built; the route takes `{message}` and answers
`202 {engagement_id, state: "requested"}`). The body:

```json
{
  "message": "The client asked to stop: project finished.",
  "reason": "customer_request",
  "client_request_ref": "etr-stop-01jdq9",
  "requested_at": "2026-11-27T10:12:00Z",
  "effective_at": null
}
```

- `reason` is `customer_request` or `provider_decision`.
- `client_request_ref` is optional, at most 64 of `[A-Za-z0-9-]`, and is the front's own id.
- `effective_at` may be `null` (the default) or a later instant.
- `Idempotency-Key` is required, as on every 🔁 route.

Answers:

- `202 {engagement_id, state: "requested", effective_at}`. A `null` `effective_at` is computed by §5's rule: the
  end of the next business day in the customer org's time zone (Monday to Friday; public holidays are not counted
  out).
- Repeating the request with the same `client_request_ref` returns the same answer.
- A different ref while a request is open gives `409 already_requested`.
- An ended engagement gives `409 ended`.

At `effective_at`, the job `engagement.end_due` pauses every live instance of the engagement with
`paused_by = end_request`. Metering stops then, whether or not staff have run `end` yet; `effective_at` never ends the engagement by itself —
staff still run `end`, which starts archiving. The staff desk lists the
request with `effective_at` as its due time, and an overdue one raises a needs-a-look item. Staff `end`, the export,
the verify and the destroy are unchanged (runbook §5). The customer app shows a banner on the engagement:
*"Ending on <date> at your request."*

**P5. Push, and poll as the fallback.** In the provider webhook catalogue (`PROVIDER_EVENTS`):

- **`engagement.state_changed`** is emitted on **every** engagement state change, not only staff commands:
  scheduled, active, paused, suspended and ended. The payload is `{engagement_id, state, previous_state, by:
  customer | provider | staff | system, at}`. As built it is
  `{engagement_id, state, by: "staff"}` and sent for the staff commands suspend, resume and end only.
- **`engagement.end_requested`** (not built): `{engagement_id, client_request_ref?, requested_at, effective_at}`.
- **`engagement.offboarding_step`** (not built as a webhook): `{engagement_id, step, state, done_at}`.

No payload carries the customer's contact. The front reads names through the DTO it is authorised
for. Delivery, signing and retries are as for every Ever Ops webhook (Standard Webhooks). The poll fallback is
`GET /engagements?updated_since=` and `GET /engagements/{id}`.

### 3.3 Offboarding steps (from [`../runbooks/engagement-lifecycle.md`](../runbooks/engagement-lifecycle.md) §5)

| `step` | Done when | Marked by |
|---|---|---|
| `notice` | the stop date is confirmed in writing | operator (console checklist) |
| `handover` | open work is finished or handed over, and the handover note is posted | operator |
| `final_hours` | the last usage report is acknowledged by Ever Now | system |
| `export` | the client's export is delivered (`skipped` when none was asked) | operator / system |
| `access_revoked` | grants, bots, webhooks, tokens and the Tailscale node are removed | system |
| `machine_archived` | the workspace export is verified and the machine destroyed | system (Ever One event) |
| `retention_wipe` | the retention wipe has been confirmed by two people | system |
| `closed` | the confirmation e-mail has been sent | system |

### 3.5 Acceptance criteria

1. **Scope limits.** A key with `{provider.engagements.read, provider.engagements.end_request}` lists the
   provider's engagements and files an end request. The same key gets `403` on `send-plan`, `PUT …/team`,
   `PUT …/caps` and `PUT …/trusted-actions`. As a control, a key with `provider.engagements.write` succeeds.
2. **`ever_now_only`.** For a `ever_now_only` provider, reads and end requests by key work. `POST /leads` and
   `POST /handoff-key/rotate` stay `403`.
3. **Tenancy.** Another provider's engagement id answers `404`. The control is the provider's own id, and the
   dirty control is a key of provider A used on B's slug.
4. **The join.** An imported purchase with an unknown `engagement_ref` creates an engagement with that
   `origin_ref`, and `?origin_ref=` finds it. A purchase whose ref is an existing engagement id tops it up and leaves
   `origin_ref` unset.
5. **End request.** It is idempotent on `client_request_ref`. A `null` `effective_at` is the end of the next business
   day: a Friday 15:00 request ends Monday 23:59:59 in the org's zone. At `effective_at` the instances are paused,
   and no minute is metered after it.
6. **Webhooks.** Every state change, end request and offboarding step reaches the provider's endpoint, signed, with
   no customer contact. A privacy test with a fixture carrying an e-mail fails it.

---

## 4. A branded hand-off

### 4.1 Purpose

The branding stays the same once the client leaves the provider's front. Without it the page the client lands on is
Ever Ops's own, with a small provider chip, and only a self-hosted Ever Ops has its own origin.

### 4.2 Design

**Co-branding on the hosted origin** (not built).

- **The band.** On the pages of a provider's engagements, a provider band sits under the Ever Ops header:
  - the provider's **moderated logo**
  - its **display name**
  - a **"Back to <front name>"** link to a provider setting, `client_front_url`
- **Where it shows:** `/engagements/{id}/*` and `/agents/{instance}/*` of that provider's engagements, and the
  activation page of its purchases.
- **Where it does not show:** a dashboard or list that mixes providers keeps the chips of customer-app-spec §1.4.
- **The header** keeps the Ever Ops logo: the "via Ever" wording binds the provider's own front, not Ever Ops's
  product name.
- **`client_front_url`** must be `https`, and its origin must be one of `providers.site_origins`.
- **Name and logo** go through the existing catalogue media moderation.
- **No provider colours (no accent in the band), CSS, fonts or scripts.** The Ever Ops design system, its accessibility and the CSP stay
  exactly as they are.
- **Licence.** The provider grants Ever Ops a licence to show its name and logo for its engagements, in the provider
  agreement.

A custom domain per provider is not offered on the hosted origin; a self-hosted Ever Ops covers "own origin".

### 4.4 Acceptance criteria

1. **Two providers.** A Sample Agency engagement shows the Sample Agency band with logo, name and "Back to
   app.sample-agency.example.com". In the same org, another provider's engagement shows that provider's band. The
   dashboard shows chips only.
2. **Bad front URL.** A `client_front_url` outside `site_origins`, or one using `http`, is refused with `422`.
3. **Moderation.** A logo not yet moderated is not shown. The band falls back to the name.
4. **CSP.** The CSP of a co-branded page is byte-identical to that of a plain one. No provider-supplied style or
   script reaches it.

---

## 5. Ending an engagement — notice, minimum term, unused hours

### 5.1 Purpose

Ending works like this: the client's written request → the provider's `end-request` → staff `end` →
offboarding. The front's "Stop" confirmation states three things:

- how much notice a client must give
- whether there is a minimum term
- what happens to unused hours outside the first block's 30-day money-back

### 5.2 Rules

The operations terms carry the clause text. In short:

- **Notice.** A stop request takes effect at the **end of the next business day** after it reaches the provider:
  `end_notice_business_days` = 1, Monday to Friday, in the customer's time zone. The client may name a later date.
- **Minimum term.** **None** beyond the hours already bought. A block is the commitment, and nothing else is owed.
- **Work in hand.** It is **finished or handed over** by that time (runbook §5 steps 1–2). No new task starts after
  the request. Working Hours up to the effective time count. **Nothing is metered after it**: the instances are
  paused (§3.2 P4).
- **Pause is the instant brake.** Pausing stops metering at once, at any time, and does not end anything.
- **Before the start,** stopping means cancelling on Ever Now, with a full refund (`time.slot_cancelled`). It is not
  an end request.
- **Unused hours follow Ever Now's rule.**
  - Within `money_back_days` (30) of the client's **first** purchase from that provider, the unused hours of that
    **first block** are refunded on request, on Ever Now.
  - Otherwise unused hours are **not refunded**. They stay usable with the same provider until the validity shown
    at purchase (`expires_at`). A new hire of the same profile from that provider before then draws them first.
  - After expiry they settle as Ever Now's pool rule says.
  - If the provider stops offering the service, unused hours are refunded whatever the window.
  - Worked hours are never refunded.
  - The $9 trial fee is never refunded.

### 5.3 Acceptance criteria

1. **The operations terms** carry the notice, minimum-term and unused-hours clauses of §5.2.
2. **The front's confirmation** for a stop can be written from §5.2 alone: effective time, work in hand, final
   report, access removed, unused hours.
3. **The metering spec** carries the re-hire rule: a new engagement of the same provider and profile draws
   unexpired pools of an ended one first ([`metering-billing-spec.md`](metering-billing-spec.md)).
