# Purchases in: a sale on Ever Now becomes an engagement in Ever Ops

This spec records what is built and why; it narrows [`integrations-spec.md`](integrations-spec.md) §1.6–§1.8 to
what Ever Now really sends. Where the two differ, **this file is right about the wire format**; integrations-spec holds
the design for minute pools, trial slots and the seller→buyer relay, which Ever Now does not have.

Ever Now is the commerce side. **Ever Ops sells nothing here and sets no price:** it stores what Ever Now
reported about a purchase and counts hours.

## 1. What Ever Now really sends

Read from `ever-co/now` (its webhook catalogue and its seller-workspace API).
The JSON Schemas of the five events below and Ever Now's own fixtures are copied into
`crates/contracts/evernow/fixtures/events/` (source commit in `SOURCE.md` there). Two tests keep both sides
honest: the contract crate reads Ever Now's fixtures into its typed payloads, and `ever-now-fake` validates every
sale event it emits against the copied schemas.

| Fact | integrations-spec | Real |
|---|---|---|
| Envelope `timestamp` | RFC 3339 text | **unix seconds** (a number). Ever Ops reads both |
| `webhook-id` header | the event id | the **delivery's** id. The event id is the body's `id`: the dedupe key |
| Who bought | `buyer_handle`, `buyer_email` on `time.slot_won` | `buyer` is an **account id**; `buyer_handle` is always `null` at the sale; there is **no e-mail**. The buyer is named on `slot.contact_exchange_ready` (after the payment is captured) and the contact is read back with `GET /v1/seller-workspace/slots/{id}` (`buyer_contact {email, handle}`, scope `payouts.read`) |
| `seller` | an account id | the **handle** (the same as `seller_handle`) |
| Price | `price_paid{…}` | `price{…}`; `seller_fee_minor` and `net_minor` are **`null` at the sale** (fixed at settlement) |
| Minutes | `pool_minutes` | always `null`: Ever Now has no minute pools. A fixed-price purchase carries `block_hours`; any other sale is its window `slot{start,end}` |
| `expires_at` | the pool's validity | `null` on every sale (`settlement` is always `block`) |
| `sale_type` | `auction`, `buy_now`, `trial` | `auction`, `buy_now` (trial slots are not built on Ever Now) |
| `slot` | — | a window `{start,end}` on `time.slot_won` / `_started` / `_ended`; the **slot id as text** on `time.slot_cancelled` and `slot.contact_exchange_ready`. `slot_id` is the id everywhere |
| Refusals | problem documents | **plain text** `"<code>: <sentence>"` |
| Replay | `GET …/events` → `{items}` | `GET …/events?after&limit` → `{events, next_after, limit}`, oldest first, scope `events.read` or `webhooks.write` |
| Usage reports, the seller→buyer relay, trial decisions | routes | **no such routes** |

`engagement_ref` is the checkout's opaque `ref` (1–64 of `[A-Za-z0-9-]`); Ever Now's web app does not send it,
so a top-up is found by the buyer's account id (§3.1).

## 2. Data

Migration `20261101003400_ever_now_sales.sql`:

- **`ever_now_sales`** — one row per slot the provider's seller workspace sold, keyed by Ever Now's slot id.
  It is (a) the idempotency key of the import, (b) where a slot's later facts wait when they arrive before the
  sale, and (c) what staff and the provider read when a sale became no engagement. States: `pending` (a later
  fact arrived first), `imported`, `unmatched` (with `problem`), `ignored`. No price column. Provider-scoped RLS
  (`provider_isolation`, read only); written by the worker.
  `buyer_handle` keeps the buyer's public handle from `slot.contact_exchange_ready`, so the placeholder is named
  even when that event arrives before the sale.
- **`organizations.ever_now_buyer_ref`** — the buyer's Ever Now account id (unique): how a returning buyer's
  next purchase finds the organization.
- **`entitlement_pools`** — the CHECK on an Ever Now pool's fee and net accepts "both or neither": at the sale Ever
  Now states neither, and Ever Ops does not invent a zero.

Existing tables used as designed: `engagements` (`channel = ever_now`, `external_ref` = the first slot id,
`external_buyer_ref` = the buyer's account id, `ever_now_profile_link_id`), `entitlement_pools`
(`kind = ever_now_slot`, `ever_now_slot_id` unique), `handoff_tokens` (`kind = ever_now_activation`),
`needs_a_look_items` (the provider's console queue), `webhook_inbox`, `ops_job`.

## 3. The events

A delivery is verified and stored by the `hooks` role (`POST /v1/webhooks/ever-now/{workspace_id}`); the worker
job `ever_now.handle_event` applies it in **one transaction**. Rules for every event:

- **Once.** A delivery is deduplicated by the event id (`webhook_inbox.source_event =
  ever_now:<workspace>:<event id>`); a sale by its slot id. A redelivery, the replay and a second event about the
  same sale change nothing.
- **In any order.** Every event takes an advisory lock on the slot and records its fact on the slot's row. A
  fact that arrives before `time.slot_won` waits there (`state = pending`) and is applied when the sale arrives.
- **Nothing is dropped.** See §3.6.

### 3.1 `time.slot_won` — the engagement and its hours

1. **Workspace.** `workspace_id` must be the workspace the delivery's URL names; otherwise `unmatched`.
2. **Profile.** The provider's `ever_now_profile_links` row with the seller's handle; else the row of the agent,
   team or person the profile's own `ever_ops_link.ref` names (its `provider_ref` is not trusted: the row must
   be this provider's). No row and `managed_by = ever-ops` → `unmatched`; no row and no mark → `ignored` (a
   person selling their own time from the same workspace is none of Ever Ops's business).
3. **Minutes.** `pool_minutes`, else `block_hours × 60`, else the window; rounded **down** to a multiple of six
   (a pool's unit) — never more than was sold. Under six minutes → `unmatched`. `sale_type = trial` →
   `unmatched` (importing trial grants is not built).
4. **Engagement.** In this order: the engagement a "Buy more hours" link named (`engagement_ref` = its id, same
   provider and profile, not ended, **and its organization is this buyer's**); else the buyer's running
   engagement for the same profile; else a new one:
   `draft`, `channel = ever_now`, kind from the link (agent / team / human), `starts_at = scheduled_start`, the
   team's billing mode as sold. A human engagement gets its `engagement_members` row.
5. **Organization** (only for a new engagement not named by a link): the one carrying the buyer's account id,
   else a placeholder `pending_claim` organization (`now-<account id>`, named "Ever Now buyer XXXXXX" until the
   buyer is named).

   `engagement_ref` is a checkout parameter: whoever buys chooses it. A purchase that names another buyer's
   engagement is therefore **not** a top-up of it — it lands on the buyer's own organization. Otherwise a
   stranger who knows an engagement's id could put a six-minute sale on a placeholder organization and be mailed
   its claim link. (A colleague who buys more hours from another Ever Now account gets an engagement of their
   own: the rule is one buyer account per organization, because Ever Now names no organizations.)
6. **Pool.** `kind = ever_now_slot`, `ever_now_slot_id = slot_id`, the minutes, `valid_from = scheduled_start`,
   `valid_until = expires_at`, `gross_minor = price.amount_minor`; fee and net only when Ever Now states both and
   they add up.
7. The provider's queue gets `ever-now-new-buyer` (info); the provider's `engagement.created` webhook fires for a
   new engagement.

### 3.2 `slot.contact_exchange_ready` — the buyer is named

The payment was captured. The placeholder takes the buyer's handle as its name (while unclaimed, and only if no
other organization carries that handle), and the job `ever_now.send_activation` is queued (§4). Nothing is
mailed before this event: a sale whose capture is declined never mails anybody.

### 3.3 `time.slot_started` — the engagement runs

`draft` → `active` (`started_at` = the window's start). A **team at its concurrency** stays `draft` and the
provider's queue gets `ever-now-team-at-capacity` (critical): the schema refuses a team more running engagements
than its concurrency, and Ever Now does not know that number. If the buyer has not activated, the
queue gets `ever-now-not-activated` (warn).

### 3.4 `time.slot_ended` — Ever Now's window closed

Recorded. **The hours stay.** Ever Now settles a block by its window; Ever Ops counts the minutes the engagement
really uses, so closing the window takes nothing away. An engagement whose start was never heard is set running.
The engagement is ended by the lifecycle (offboarding), never by this event.

### 3.5 `time.slot_cancelled` — the pool is revoked

Both reasons (`buyer_cancelled`: refunded in full; `capture_declined`: never paid) revoke the pool's remaining
minutes (`status = revoked`). An engagement that never started and has no other live pool ends. The sale's
activation links stop working. Minutes already used stay used.

### 3.6 What is kept when nothing can be done

| Case | Kept as | Shown |
|---|---|---|
| The sale names no profile of the provider but carries the Ever Ops mark | `ever_now_sales.state = unmatched` + `problem` | the provider's queue (`ever-now-sale-unmatched`), `GET /v1/provider/{p}/ever-now/sales?state=unmatched`, `GET /v1/staff/ever-now/sales?state=unmatched` |
| A profile Ever Ops does not operate | `ignored` + `problem` | the same lists |
| A body Ever Ops cannot read | the raw event in `webhook_inbox` with `last_error = unreadable` | the provider's queue (`ever-now-event-unreadable`) |
| An unknown workspace | refused at the door like a bad signature (which workspaces are linked does not leak) | Ever Now's delivery log; nothing is stored because nothing verified |

## 4. Activation

- **Token.** `ops_act_` + 256 random bits; only its SHA-256 is stored (`handoff_tokens`, `kind =
  ever_now_activation`, `intent = activate`, the placeholder organization, the engagement, `external_ref` = the slot
  id, the masked e-mail). Valid **14 days**, redeemed **once**. One token is minted per mail, so every mail
  carries a link that works; **one claim per organization** — the first redemption makes every other link of
  that organization answer "already used".
- **E-mail** (job `ever_now.send_activation`, worker): reads `GET /v1/seller-workspace/slots/{id}` with the
  provider's workspace credential, takes `buyer_contact.email`, mints the token, mails
  `<EVER_OPS_PUBLIC_URL>/activate/<token>` through the instance's mail provider. The mail names the provider, the
  profile and the start; never a price. While the contact is not exchanged yet the job retries; after eight
  attempts, with a credential lacking `payouts.read`, or with no address on the buyer's account, the provider's
  queue gets `ever-now-activation-unsent` and the job parks. Also:
  - No database connection is held while Ever Now or the mail server is asked, and one run has 45 seconds.
  - A mail that fails is retried with the queue's backoff; the token of a mail that did not leave ends at once
    (nobody holds it). After twelve tries the provider is told and the job parks. The reason is kept without
    any address in it (a mail server's refusal usually quotes the recipient).
  - A deployment that sends no mail does not pretend: nothing is marked sent, and the provider's queue says to
    issue the link by hand.
  - A sale older than the link's lifetime (14 days) is **not mailed by itself**. A first link replays the
    workspace's whole history (§5); a buyer of months ago gets a link only when a person issues one.
  - The link goes only to the buyer whose organization it claims (the sale's buyer is the organization's).
- **Preview** `GET /v1/activate/{token}` (no session): provider, kind, profile, start, minutes, expiry, `state`
  (`ready` | `redeemed` | `expired` | `cancelled`), `signin_hint` (`ever_id` when the provider set
  `customer_signin_hint`) and — only while the link is `ready` — the masked address it was sent to.
  An unknown token is `404 handoff_invalid`. Opening an expired link raises `ever-now-activation-expired` for
  the provider.
- **Redemption** `POST /v1/activate/{token}/redeem` (a `web` session): the placeholder becomes `active`, the
  caller its `owner`; answers `{org_id, engagement_id, next: "/engagements/<id>/overview", first_time}`. The same
  person again: the same answer. Anybody else: `409 invalid_state {state: redeemed}`. Past 14 days: `410
  expired`. A cancelled sale: `409 invalid_state {state: cancelled}`. The claim clears the "has not activated"
  items of every provider this buyer bought from.
- **By hand.** `POST /v1/staff/ever-now/sales/{slot}/activation-link` (`platform.sync.run`, a factor presented
  in the last five minutes — the link claims an organization) and `ever-ops-admin ever-now activation-link --slot
  <id>` answer a fresh link once — for an instance without mail, a bounced mail, or a hand-over through Ever
  Now. The mint and its audit row (the sale's organization and provider, who asked) are one transaction.
- **The link is a credential.** It is never logged (the web server's error log names `/activate/<token>`), and
  no error report carries one (the browser's reports are scrubbed of `ops_act_…`).
- **Back to the link after signing in.** The page that needs a session sends the visitor to sign in and the
  sign-in lands back on it. The remembered landing is a same-origin path of printable ASCII, kept in an
  HttpOnly cookie (`__Host-ops_next` on https) for 30 minutes; every sign-in overwrites it or forgets it, so one
  visitor's link never waits in a shared browser for the next. Only this origin's own pages may name the
  landing: a sign-in form posted from another site signs in like any other and lands on `/hello`.

Not built (integrations-spec §1.7 describes them): the terms / gate-mode / connections wizard
after the redemption, the copy through Ever Now's seller→buyer relay (Ever Now has no such route), the age key.

## 5. The catch-up

Every `EVER_OPS_EVER_NOW_CATCH_UP_SECS` (default 300; the first run at start) the worker replays each linked
workspace's events from its cursor (`provider_integrations.settings.events_after`) and stores each one exactly as
a delivery is stored — the same key, so what the webhook delivered is a no-op and what it missed is handled. A
new endpoint hears nothing from before its registration; the first catch-up brings that in. Needs the scope
`events.read` or `webhooks.write`.

- **It never wedges.** An item of a page that is no readable envelope (a missing or fractional `timestamp`, one
  outside 2000–2100: milliseconds sent by mistake) is raised once on the provider's queue
  (`ever-now-event-unreadable`), and the cursor passes it.
- **The stored cursor trails the newest events by one minute.** Ever Now mints an event's id inside its business
  transaction, so an event with a smaller id can commit after a larger one was read. Events younger than the
  hold are read again by the next pass; the inbox keeps one copy.
- **It runs beside the job loop, not on it**, with a five-minute limit, and is not started again while the
  earlier pass still runs. The same holds for the price read-back (§6.2).
- **A first link replays the whole history.** Old sales become engagements with their hours; none of them is
  mailed by itself (§4).

## 6. The workspace webhook

Linking a workspace (`PUT /v1/provider/{p}/ever-now/workspace`, or `ever-ops-admin ever-now link-workspace`)
registers `<EVER_OPS_HOOKS_URL>/v1/webhooks/ever-now/{workspace_id}` for **every event Ever Ops consumes**.
An endpoint registered for fewer events is replaced on the next link: Ever Now keeps one live endpoint per URL
and cannot widen one, so the old one is disabled and the URL registered again.

A link is also how the endpoint is **repaired**:

- Ever Now turns an endpoint off by itself after repeated failed deliveries. The stored endpoint is reused only
  while `GET /v1/seller-workspace/webhooks` still lists it live; otherwise the URL is registered again.
- When an earlier link registered the endpoint and never got the answer (a timeout, a killed command), Ever Now
  holds a live endpoint whose signing secret Ever Ops does not have and answers `409 endpoint_exists`. A secret
  is answered once, so that endpoint is disabled (never deleted) and the URL registered again.

### 6.1 A workspace whose accounts Ever Now manages

When the accounts were created on Ever Now's side (its own roster import, the console), Ever Ops **adopts** them
instead of creating them: `ever-ops-admin ever-now adopt --provider <slug>` lists the workspace's accounts and
links each one whose handle is the slug of the provider's team, agent or person of the same kind (a person also by
the handle of its Ever Now URL, with or without a trailing slash). Nothing is created or written on Ever Now. A
link is what §3.1 finds a sold profile by. An account that cannot be linked because something else already
holds the handle, the account or the profile — a closed link, another account of the same profile, another
provider — is reported as a **conflict** (not as "linked before"), and the command exits non-zero.

**The push switch.** `EVER_OPS_EVER_NOW_PUSH` (`on` | `off`) says whether the worker writes to Ever Now at all
("List on Ever Now": creating accounts, pushing profiles, pausing an account whose team fails the composition
guard). Default: **off on a hosted instance**, on when self-hosted. Off, the worker only reads — events, sales,
the buyer's contact — and push jobs stay due. Keep it off while Ever Now's roster import owns the accounts: with
it on, a team whose agents have no released version is paused on Ever Now by Ever Ops. (The push does not speak
Ever Now's real shapes for accounts, profiles and the listing read-back; see §7.)

### 6.2 The price read-back (read only)

Every price Ever Ops shows is read from Ever Now. For each linked account the worker reads the listing in Ever
Now's real shape and writes it to the read-only mirror (`ever_now_price_mirror`, one row per listing version,
`source: ever_now` + `read_at`):

| Ever Now (`GET /v1/seller-workspace/accounts/{id}/listing`, and the `listing.updated` event) | Mirror |
|---|---|
| `mode = fixed_price`, `list_price_minor` (the **hourly** list price) | `hourly_minor`; a team's is `team_hourly_minor` (unless it bills per member) |
| `offers[]` (`hours`, `discount_bps`; the API's base `offer: "block"` entry is the listing itself, not an offer) | `block_offers` |
| `billing_mode` (`team_rate` \| `per_member`) | `team_billing_mode` (and, through a trigger, the team's) |
| `currency`, `version` (a digest, text) | `currency`, `source_version` — a version Ever Now comes back to is stored again with a suffix, so the newest row is always what Ever Now holds now |
| `paused` | an adopted link's state: `paused` \| `active` (Ever Now is the master of whether such an account sells) |
| `mode = auction`: `floor_minor` per `block_minutes` | no hourly price is mirrored (Ever Ops computes none); floor and block size stay on the link for display |

When it runs: on every `listing.updated` delivery (from the event itself, no call back), at worker start and
every `EVER_OPS_EVER_NOW_READ_BACK_SECS` (default one hour), after `ever-ops-admin ever-now adopt`, and on demand
with `ever-ops-admin ever-now read-listings [--provider <slug>]`. It runs with the push off: it writes nothing to
Ever Now. Ever Now's public projection (`GET /v1/profiles/{handle}`) is not used: the workspace route carries
the same listing with its version.

- **The mirror never goes back in time.** Every write carries when Ever Now held the facts (an event's own
  time; the moment a read-back asked). Ever Now retries a delivery for hours and the catch-up re-reads events,
  so an old `listing.updated` can arrive after a newer one: it is acknowledged and not applied.
- **A pass never holds the worker.** It runs as its own task (§5), holds no database connection while Ever Now
  is asked, stops at the first account for which Ever Now does not answer at all (the others would wait for the
  same timeout), and one account's failure — a refusal, or the database while its facts are stored — never
  stops the others.
- `read-listings`, `catch-up` and `adopt` exit non-zero when a provider failed or no listing could be read.

### 6.3 Replacing a workspace

A provider whose profiles are listed on one seller workspace is not linked to another by accident: the
listings' accounts live on the first. The link is refused and says so. Nothing in the product "unlists" (an
unlisted profile is paused), so the way through is a staff step:

```sh
ever-ops-admin ever-now link-workspace --provider <slug> --replace <the workspace id Ever Ops holds>
```

- `--replace` must name the workspace the provider is linked to; anything else is refused (and so is the
  workspace being linked), and so is a provider with listings on a third workspace.
- **Refused while the old workspace has open sales.** Everything still to happen to a sale — the capture that
  names the buyer and sends the activation (read back with that workspace's credential), the start, a refund
  that revokes the hours — arrives only from the workspace that sold it: its webhook URL and its event replay.
  Once the link moves, Ever Ops refuses the old workspace's deliveries at the door (§3.6) and replays the new
  one only, so such an engagement would keep hours Ever Now refunded and its buyer might never be mailed. The
  command therefore refuses, naming each one, while the old workspace has a sale in `ever_now_sales` that is
  `pending`, or `imported` with an engagement that has not ended, and not cancelled; or a delivery from it the
  worker has not applied yet. A sale that is over (cancelled, `unmatched`, `ignored`, its engagement ended)
  holds nothing and stays as it is, on its own workspace (a sale never changes its workspace). The check runs
  in the plan, before Ever Now is called, and again in the link's transaction under the provider's row lock.
- An engagement bought on one of the listings is not orphaned otherwise: the listing moves as the same row.
  An engagement with no sale from the old workspace (a direct one, or the demo seed's) hears nothing from it.
- The listings **move with the link, in its transaction**. Each keeps its row, its handle and everything that
  hangs on it (the engagements bought on it, their hours, the price history). It loses its account — that one
  is the old workspace's — and waits: `sync_state = requested`, no account, `created_by_job =
  ever_now.replace_workspace`, its payout destination the new workspace's payee. A closed or archived link
  stays on the old workspace as history. Nothing is deleted and nothing is written to Ever Now; the old
  workspace's accounts (and a webhook endpoint registered there, if it was ever linked) stay as they are
  there. The same transaction writes the audit row `ever_now.workspace_replaced` (from where, which listings,
  the accounts they had there).
- **Run again, it moves nothing.** Once the provider is on the new workspace and nothing is listed on the old
  one, `--replace <old>` replaces nothing and writes no audit row: the link is an ordinary re-link of the same
  workspace (a rotated credential is stored, the webhook and the replay cursor are kept).
- `ever-ops-admin ever-now adopt` then **attaches** the account the new workspace holds to the waiting listing of
  the same agent, team or person — the same row — whatever handle the listing had before (Ever Now's handle
  wins). A listing whose handle or account another link holds is reported as a conflict, as ever. Where the push
  is on, "List on Ever Now" creates the account instead. Run `adopt` right after the link: until then a sale
  of a moved listing is found by its handle or by the profile's Ever Ops mark only (§3.1).
- The API route (`PUT /v1/provider/{p}/ever-now/workspace`) replaces nothing: a provider links its own
  workspace there, and is told that moving is a staff step.

Why it exists: the demo seed (`seed --set demo`, dev only) puts Sample Agency on a placeholder workspace
`ws-sample-agency` and lists two of its profiles there (`jigsaw-squad`, and a person as `ever`), so the first link of
the real workspace on a demo-seeded database is refused without `--replace`. A database without the demo seed is not affected: neither the `sample-agency`
seed nor the roster import (`import-provider-roster --builtin sample-agency`) links a workspace or lists a profile,
so its first link needs no `--replace` (proved in `ever_now_link_replace.rs`).

## 7. Not built, and why

| Item | Why |
|---|---|
| "List on Ever Now" in Ever Now's real shapes (create account, profile push) | The client reads the real workspace overview, account list, listing, events, slot read-back and webhook routes (§6.2); the **push** speaks the shapes `ever-now-fake` serves, which the real API refuses (`422` on unknown fields). With the real Ever Now, accounts are adopted (§6.1) and the push stays off |
| A scheme rule for `EVER_OPS_EVER_NOW_URL` (https only) | a deployment may reach Ever Now over the cluster's own network; the hosted value is the https origin. Not enforced in code |
| A test of the real-shape listing read over HTTP | `ever-now-fake` answers `GET …/listing` in a shape of its own, so the reader of Ever Now's real shape is proven on Ever Now's own fixtures (`crates/contracts/evernow`) and runs over HTTP only against a real Ever Now |
| Trial slots (`sale_type = trial`, `trial.*`) | Ever Now does not sell them |
| Usage reports out | Ever Now has no usage-report route; block settlement needs none |
| Slot bookings, machine provisioning timed to the start | the engagement and its hours exist; the instance request is a staff step |
| `money.refund_*`, `escrow.*`, `payout.paid`, `feedback.revealed` | stored and acknowledged as `ignored` |
| The post-activation wizard (terms, gate mode, connections, kickoff) | there are no screens; the API serves the gate mode, retention and connections |

## 8. Tests

- `crates/contracts/evernow` — Ever Now's fixtures read into the typed payloads; the copied schemas refuse Ever
  Now's own invalid fixtures (the control).
- `crates/plugins/evernow-fake` — every emitted sale event validates against the copied schemas; the replay's
  page shape; the read-back names the buyer only after the capture.
- `crates/domain/engagements` (`purchases`) — the minute rounding, the placeholder's slug and name, the mail.
- `crates/integration-tests/tests/ever_now_sales.rs` — **the full path** over real HTTP: a signed
  `time.slot_won` v2 from the fake → the engagement and its pool → the capture → the activation mail → the
  preview → the redemption → the client reads the engagement and its hours; then the start, a top-up, a team at
  capacity, a stranger's purchase that names somebody else's engagement, out-of-order delivery, missed
  deliveries and the catch-up, a full replay, an unreadable item in the replay, the cursor's hold, cancellations,
  unmatched and ignored sales, an expired link, staff's fresh link, and the controls (another person, a customer
  on the provider's list). The second test: an orphaned endpoint replaced, a live one reused, a dead one
  registered again; adoption by handle and by URL, a conflict; the read-back; listing events in and out of
  order.
- `crates/integration-tests/tests/ever_now_link_replace.rs` — §6.3 on the demo seed: the refusal without
  `--replace` and of a wrong one, the refusals while sales are open (also one that arrives between the plan
  and the store), the move (same rows, the engagement on its listing, the audit row, another provider
  untouched), the second run that moves nothing (before and after `adopt`), `adopt` attaching the real
  accounts to the same rows, the read-back; and the control: a database with the `sample-agency` seed and the
  roster import links its first workspace without `--replace`.
