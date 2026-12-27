# Catalogue — how it is implemented

The contract is [`specs/catalogue-spec.md`](specs/catalogue-spec.md), with [`specs/teams-spec.md`](specs/teams-spec.md),
[`onboarding.md`](onboarding.md) §10A, [`specs/agent-repo-spec.md`](specs/agent-repo-spec.md) §9 and
[`specs/integrations-spec.md`](specs/integrations-spec.md) §1. This page says how a provider gets into the catalogue, how
a profile is published per channel, where the code does something else than the specs say, and how each part is proven.
The conventions every operation follows (problems, idempotency, revisions, audit) are in
[`api-implementation.md`](api-implementation.md).

## Provider roster import (`ever-ops-admin import-provider-roster`)

```sh
ever-ops-admin import-provider-roster path/to/roster.toml [--registry <agents-registry checkout>] [--owner-email <owner>] [--dry-run]
ever-ops-admin import-provider-roster --builtin <name> …     # a roster shipped with the binary
```

- **Input: a roster file** (`ever-ops.roster/1`, TOML): `[provider]`, `[[humans]]`, `[[agents]]`, `[[teams]]` with their
  members. The rosters that ship with the binary are in [`crates/cli/rosters/`](../crates/cli/rosters/). **No price,
  discount or availability field exists** in the format (`deny_unknown_fields`: a `team_hourly_usd` is refused as an
  unknown field). Prices are Ever Now's, and the provider enters them there.
- **Input: the agents registry** (`--registry`, `ever-agents.registry/1`: `registry.json` +
  `manifests/<slug>/agent.lock.json`): each lock must match its entry's SHA-256, pass `agent.v1.json` (vendored,
  [`crates/domain/catalog/schema/SOURCE.md`](../crates/domain/catalog/schema/SOURCE.md)) and agree with the entry on
  provider, slug, version, channel and mode. A raw `agent.toml` is never read.
- **What it writes** (one transaction, system pool): the provider (created `active` when `kind = internal`, else
  `onboarding`: activation is staff's checklist), people (with their Ever Now profile URL; `sold_alone_in_ops` true), the
  owner's user and its `provider_owner` / `operator` memberships, agent definitions, operator certifications (the default
  operator, `also_certified`, and the manifest's `operators.certified`), the registry's releases (immutable; the agent's
  current release), teams and their seats (a lead seat and member seats; an operated seat names a certified operator).
- **Deterministic and re-runnable.** Rows are found by slug; a new row gets the seed sets' id
  (`md5('ever-ops-seed:<kind>:<slug>')`), so an import and a seed of the same roster describe the same rows. Every update
  is guarded with `IS DISTINCT FROM`, so a second run touches no row (`changed: false`, every column of every table
  identical). Seats that leave the roster are **closed** (`active_during`), never deleted; a seat that comes back reopens
  on the same row.
- **Never invented:** `track_record` stays empty unless the roster states it; `experience_summary` and `skills` come from
  the roster, else the agent's own manifest, else empty / the tech list. A human without a sign-in e-mail is a certified
  operator in the catalogue and becomes an operator *member* at the first sign-in (identity linking by verified e-mail).
- **Titles and tiers:** the title rule is checked (`"Virtual "` + the human title with the tier's seniority: Senior →
  "Senior", Lead → "Lead", Engineer → neither). An agent sits at `engineer`, `senior` or `lead`: a specialist is an
  agent at one of these tiers.
- **Billing mode:** a team's `billing_mode` in the roster is the *initial* value only. The import never changes it on an
  existing team: Ever Now's listing is the master, and the database keeps it equal to the newest mirror row.
- **Manifest vs catalogue `managed`:** the catalogue is authoritative; a mismatch is reported as a note.
- **No price stored from the lock:** the manifest's `pricing.rate_cents` (with currency, ladder and block size) is the
  provider's listing *proposal* for Ever Now; it is dropped before the manifest is stored on `agent_releases`.

**A human's Ever Now profile.** `people.ever_now_url` holds the profile **URL as Ever Now serves it**
(`https://now.ever.co/@<handle>`; the handle is usually, not always, the person's slug). It is on the provider DTO and
request bodies (`ever_now_url`, validated as an Ever Now profile URL: anything else is `422`) and on the public person card
next to `upwork_url` ("Hire Us on Upwork"): a link, never a price. "List on Ever Now" takes a human's handle from it.

**Proof:** `crates/integration-tests/tests/roster_import.rs` — a whole roster on a fresh database (every count, the
release from the registry fixture, the title and tier rules, no mirror row) and a second run that changes nothing; the same
on top of the seed (same ids, copy and tiers corrected, then nothing); a seat closed and reopened; and the controls: a
wrong title, a specialist tier, an uncertified operator, a price field, another provider's slug, a tampered lock, a foreign
lock. The registry fixture (`crates/integration-tests/fixtures/agents-registry/`) is the agent template's example agent as a
`stage` release candidate.

## Provider onboarding

Every step is an API operation; **a second agency is onboarded end to end without anybody touching the database**
(`crates/integration-tests/tests/api_onboarding.rs`; on a running stack `tools/e2e/onboard-agency.mjs`).

| Step | Operation | Who | Notes |
|---|---|---|---|
| apply | `POST /v1/public/provider-applications` | anybody | honeypot `contact_fax` (a filled one is answered `202` and dropped); an in-process per-IP limiter before any database work; **5 per IP (an IPv6 /64) per day** counted in the database under a per-address advisory lock (HMAC of the address under a key derived from `EVER_OPS_TOTP_KEY`, never the address); one live unconfirmed application per work e-mail (a repeat is answered `202`, no second mail); no price or fee field (`422`); a one-time **confirmation link** (48 h) to the work e-mail, sent after the commit; an application never confirmed is **purged** once its link expired and a day passed since it was filed (the worker, hourly, through the definer function `purge_unconfirmed_provider_applications()` — the worker role holds no DELETE on the table) |
| confirm | `POST /v1/public/provider-applications/verify {token}` | the applicant | once (`410 token_invalid` after); only confirmed applications reach the desk |
| desk | `GET /v1/staff/provider-applications[/{id}]`, `POST …/{id}/decline {reason}` | staff (`platform.providers.read` / `write`) | the reason is mailed to the applicant only when the address was confirmed |
| invite to onboard | `POST /v1/staff/providers {…, application_id}` | staff | the application becomes `invited` (only a confirmed, undecided one); the owner gets an onboarding mail; the provider starts `onboarding` |
| agreement | `GET /v1/provider/{p}/legal/requirements`, `POST …/legal/acceptances {kind, version}` | a `provider_owner` in person (`403 owner_required` for other roles, `key_not_allowed` for keys) | Ever Ops's **operations** terms; the newest published version (accepted ahead of its effective date); a version whose text is not final is marked `placeholder: true`; append-only acceptances; stamps `providers.agreement_*` (on every call, idempotent); **reading the requirements is owner-only too** (other members see the agreement step on the checklist) |
| payout account | `GET/POST /v1/provider/{p}/payout-accounts {rail: bank, holder_name}` → `POST /v1/staff/providers/{slug}/payout-accounts/{id}/verify` | owner / billing; staff verify | a record without bank details: where Ever Ops pays what Ever Now remits. `rail: stripe_connect` is refused (`422`): Connect onboarding and write-only bank details are not built. The first account is the default (concurrent adds serialise on the provider row) |
| operators | `POST /v1/provider/{p}/invitations {email, roles, person?}` → the invitee: `POST /v1/provider/invitations/accept {token}` | `provider.members.manage`, in person; the invitee in their own `web` session | **consent first**: a one-time link (`cmi_…`, 7 days) is mailed and nothing changes for that account until its owner, signed in with the invited address, accepts (`410 token_invalid` for another account, a used or expired link); acceptance creates the memberships and, with `person`, links the account to that catalogue person (an operator person becomes `is_operator`); a role is granted only by someone holding all its scopes (`403 role_not_grantable` — an admin cannot hand out billing; an owner may grant any invitable role); nobody invites themselves; owners are not invited |
| certification | `POST /v1/provider/{p}/operators/{person}/certifications {agent_slug}`, `DELETE …/{agent}` | `provider.operators.manage` | per agent; only operated agents; only an operator member (`422 not_an_operator`); revoking is refused while the person is the default operator or drives a team seat; the checklist counts only certified operator members of live agents |
| agent repos | `POST /v1/provider/{p}/releases {git_tag, git_sha, lock}`, `GET …/catalog/agents/{slug}/releases` | `provider.releases.manage` (a provider key from the agent repo's CI works) | `lock` is the `agent.lock.json` **file's text** (its SHA-256 is the stored `lock_sha256`, as in the registry): `agent.v1.json`, provider = this provider (`422 provider_mismatch`), `managed` = the catalogue's (`422 managed_mismatch`), the `[policy]` floor checked **on the server** (agent-repo-spec V10 / V25 and the closed vocabulary of its §3.5: `unknown_action`, `policy_overlap`, `policy_floor_missing`, `client_kind_auto_approved`, `automated_policy_invalid`; the roster import applies the same check), `git_tag` = `v<version>` (V15), an rc version is a `stage`/`dev` release and a plain one `stable`/`dev` (V16), a version once (`409`); `set_current` defaults to true only for `stable` (a `stage` release becomes current when asked, a `dev` one never); the listing proposal (`pricing.rate_cents`) is **not stored** |
| publish | `POST /v1/provider/{p}/catalog/{kind}/{slug}/publish` → `POST /v1/staff/catalog/{kind}/{slug}/moderation` | provider, staff | the first publication of an external provider waits for Ever Ops moderation |
| checklist | `GET /v1/provider/{p}/onboarding`, `GET /v1/staff/providers/{slug}/onboarding` | members, staff | required: agreement, payout account verified (or `internal`), a certified operator, an approved catalogue entry; shown: an agent release, the Ever Now workspace |
| activate | `POST /v1/staff/providers/{slug}/activate` | staff (`platform.providers.write`) | `409 onboarding_incomplete {checks}` until every required step is done; `onboarding → active` |

The provider portal shows the checklist and has screens for the catalogue, releases, operators and invitations; the
agreement and the payout account are set through the API ([`provider-portal/README.md`](provider-portal/README.md)). The
generated isolation suite runs with `ever_now.seller_workspace` on, so it covers the "List on Ever Now" routes too.

## Publication per channel

`POST /v1/provider/{p}/catalog/{kind}/{slug}/publish?channel=…` publishes one profile per channel:

| Channel | What happens |
|---|---|
| `provider_site` (the default) | the provider's public feed and the public read API (`/v1/public/providers/{slug}/catalog`, `/v1/public/{agents,people,teams}/{slug}`), for agencies that integrate directly |
| `ever_now` | **"List on Ever Now"**, the same act as `POST /v1/provider/{p}/ever-now/listings/{kind}/{slug}` (below) |
| `ever_works` | the wish is recorded (`catalog_sync` row, status `disabled`); nothing is sent to Ever Works |

`unpublish` pauses every channel; an Ever Now account is paused, never closed.

## "List on Ever Now"

Ever Ops talks to Ever Now's seller-workspace API through its own contract crate (`crates/contracts/evernow`), with the HTTP
client in `crates/plugins/evernow` and a stand-in with its own binary in `crates/plugins/evernow-fake`. Everything Ever Ops
**reads** from Ever Now (the workspace, accounts, listings, events, sales) speaks Ever Now's real shapes:
[`specs/now-sync-spec.md`](specs/now-sync-spec.md). The **push** described here speaks the shapes the stand-in serves, which
the real Ever Now refuses; `EVER_OPS_EVER_NOW_PUSH` turns it on or off (off by default on a hosted instance, on when
self-hosted). With the push off, a provider's existing Ever Now accounts are adopted instead (now-sync-spec §6.1).

1. **Link the workspace.** `PUT /v1/provider/{p}/ever-now/workspace {workspace_ref, credential}` needs a `provider_owner`
   acting in person with a fresh second factor. Ever Ops checks the `ever_now_ws_…` credential with Ever Now: a credential
   that belongs to another workspace, or one Ever Now refuses, gets `422`. Ever Ops then registers its webhook at
   `<hooks>/v1/webhooks/ever-now/{workspace}`. It seals the credential and the webhook secret (XChaCha20-Poly1305 under
   `EVER_OPS_CONNECTORS_KEK`, with the provider and purpose bound as associated data) into `provider_integrations` (kind
   `ever_now`). Neither secret is ever returned. The steps run in order with nothing held across the calls to Ever Now: a
   check across providers (another provider's workspace gets `409`), then Ever Now, then the provider's transaction.
   Re-linking the same workspace (a rotated credential) keeps the registered webhook. Another workspace is refused (`409`)
   while profiles are still listed on the current one; moving is a staff command (now-sync-spec §6.3).
2. **List a profile.** Listing is idempotent and answers `202`. The profile must be published and approved. An agent needs a
   current release, a certified default operator and a managed mode that matches its release. A team must pass its
   composition guard (`409 team_incomplete`). The request carries no body, so **no listing attribute is accepted from Ever
   Ops**. A handle another listed profile already holds falls back to `<handle>-<provider>`.
3. **Push (worker job `catalog.sync_ever_now`).** The worker creates one account per profile. The handle is the slug; for a
   human, it is the handle from the Ever Now profile URL. When the handle is taken, the worker uses `<handle>-<provider>`.
   It then pushes the operational profile:
   - `managed_by: ever-ops` and `ever_ops_link {instance_url, kind, ref, provider_ref}`;
   - `automated`, `model_info`, `autonomy`, `skills`, `experience_summary` and `track_record` (empty unless stated);
   - `operated_by`, team members by handle, and the disclosure "AI agent operated by {provider} via Ever…".

   The profile is pushed again only when its hash changes. The listing rules are checked on every push too: an agent whose
   release is blocked, or a team that stops passing its guard, is **paused** with the reason in `last_error`, and resumes
   once the rule holds again.

   A push holds no row lock and no data transaction while it calls Ever Now. One push per link at a time is kept by a
   transaction-scoped advisory lock. The account is recorded as soon as Ever Now creates it.
4. **Edits.** A push is queued by every catalogue write on an agent, person or team, and also by:
   - the provider's profile (its name and site appear as "operated by");
   - a release, a certification or a revocation;
   - staff moderation and activation;
   - the roster import.

   A link has at most one waiting push (`ever_now_push_waiting`), so a burst of edits, or a provider looping `pull`, queues
   one. A 15-minute sweep pushes every link again, even unchanged, to repair edits made on Ever Now's side; its jobs queue
   behind fresh edits. The worker tick defaults to 5 s (`EVER_OPS_WORKER_TICK_MS`).
5. **Prices are read back, never written.** Prices, trials, block discounts and a team's billing mode are entered in Ever
   Now's console, and the contract trait has no listing write. `GET …/ever-now/listings/{kind}/{slug}` shows the link and
   the mirrored listing, read-only; `POST …/pull` re-reads it. How the mirror is kept, and why it never goes back in time:
   now-sync-spec §6.2.

**A delivery from Ever Now** is verified as a Standard Webhooks delivery (`401 signature_invalid` otherwise), stored once in
`webhook_inbox` and handed to the job `ever_now.handle_event`. The verification is bounded: the body is at most 256 KiB and
hashed once, with at most 8 signatures and a 1 KiB header; the database connection is released before verifying; an unknown
workspace gets the same `401`; replays are keyed by workspace and event id.

**Configuration.** Listing needs the flag `ever_now.seller_workspace` plus `EVER_OPS_EVER_NOW_URL` and
`EVER_OPS_CONNECTORS_KEK`. When any of them is missing, the routes are left out of the OpenAPI document and answer
`404 feature_disabled`. A hosted instance refuses an `EVER_OPS_EVER_NOW_URL` that is not `https`.

**Known limit:** the `hooks` role shares the system pool and the one connectors key with the other roles. A hosted
deployment that wants to narrow it needs a key for `hooks` that opens only webhook secrets and a definer function instead of
the system pool; neither exists.

### The stand-in (`ever-now-fake`)

Run it with `ever-now-fake --listen 127.0.0.1:18090 --workspace "<name>"`: it prints the workspace id and a test credential.
Everything is kept in memory.

| Route | What it does |
|---|---|
| `GET /v1/seller-workspace` | workspace, payee |
| `GET POST /v1/seller-workspace/accounts`, `GET PATCH …/accounts/{id}` | accounts: handle, kind, display name, paused |
| `GET PUT …/accounts/{id}/profile` | the operational profile |
| `GET PUT …/accounts/{id}/listing` | the listing: `version`, `currency`, `price_minor`, `block_discounts`, `billing_mode`, `team_rate_minor`, `member_rates`, `trial`, `next_slot_at`, `concurrency`, `paused`. Ever Ops only reads it |
| `GET POST /v1/seller-workspace/webhooks`, `GET …/events` | webhook registration (the secret is returned once), the event log |
| `GET /v1/public/profiles/{handle}` | the public profile as a buyer sees it: badges `agent`/`human`/`team` plus an operated or `automated` badge |
| `POST /_console/purchases`, `POST /_console/slots/{id}/{step}` | a buyer wins a slot (refused while the listing has no price) and the slot moves on; the stand-in's tests check every sale event it emits against Ever Now's own JSON Schemas |
| `POST /v1/seller-workspace/usage-reports` (`usage.write`) | the contract's `UsageReport` (`slot_id`, `day`, `minutes`, `revision`); idempotent per slot, day and revision (any accepted revision re-posted answers `duplicate: true`; other minutes under it `409 revision_conflict`; a lower one `409 stale_revision`; revision 0 `422`); a correction is a higher revision; beyond the pool `422 pool_exceeded`; an unknown or foreign slot `404`; `202 {report_id, duplicate, pools[], settlement}`. The real Ever Now has no such route |
| `GET /v1/seller-workspace/slots[?since]`, `GET …/slots/{id}`, `GET …/payouts[?since]` (`payouts.read`) | the read APIs: the sale, its pool, the accepted revisions and the settlement per accepted report (the minutes a revision newly draws above the day's high-water mark × hourly ÷ 60, less the 10 % seller fee: a correction down neither frees the pool nor claws back, so down and up again never pays twice; a trial settles its $9 fee once, in full, as a `trial_fee` line, and its minutes settle nothing); the payouts; `?since` is an RFC 3339 instant, compared as one (`422` otherwise) |
| `POST /_console/payouts {workspace_id}` | pays every unpaid settlement line of a workspace; one currency per payout; an unknown workspace `404`; emits **`payout.paid`** with `lines[{slot_id, report_id?, kind (usage \| trial_fee), minutes?, amount_minor}]` |
| `GET /console`, `GET /console/accounts/{handle}` | stand-ins for the seller console pages: the target of the provider portal's **Edit in Ever Now** (`console_url`) |
| `POST /_console/workspaces`, `PUT /_console/accounts/{handle}/listing`, `POST /_console/handles/{handle}/hold`, `GET /_console/{log,deliveries}` | stand-ins for Ever Now's console. The write log records every write by source (`workspace_api` or `console`), which is how the tests prove that Ever Ops never wrote a price |

A credential carries scopes (`accounts.write`, `listing.write`, `availability.write`, `webhooks.write`, `payouts.route`,
`payouts.read`, `usage.write`, `trial.decide`), and the stand-in enforces them route by route. Deliveries are signed and
retried.

**Proof:** `crates/integration-tests/tests/ever_now_listing.rs` runs over real HTTP in both directions:

- a roster is imported and a team listed; an operational edit reaches the public API, the provider feed and the Ever Now
  profile within 60 s; a console price reaches the mirror;
- no commercial field in any write Ever Ops made, while the same check sees the console's writes;
- a forged delivery or an unknown workspace gets `401`, and a replayed delivery is stored once;
- a non-member gets `403` on every route;
- re-linking keeps one webhook, and another workspace gets `409` while profiles are listed;
- a blocked release pauses the account with its reason, and it resumes once the release is available again.

The tests of the sales side are listed in now-sync-spec §8.

## Where the catalogue differs from the specs

| What | The code | The spec |
|---|---|---|
| the Ever Now channel's name | `channel=ever_now` in the API, `ever_now` as the target of `catalog_sync` and of the profile links | catalogue-spec §9.2 writes the target as `ever` |
| an agent's tier | `engineer`, `senior` or `lead`, as catalogue-spec §1 says; the database also accepts the value `specialist` | data-model §9 gives some seeded agents the tier `specialist` |
| a release's version | semantic versioning with a pre-release (`0.1.0-rc.1`), as agent-repo-spec §8.1 and V16 need | data-model §4.2 accepts `^\d+\.\d+\.\d+$` |
| the release record | also keeps `channel`, `lock_sha256`, `manifest_sha256` and `runtime_digest` (agent-repo-spec §9.1), immutable like the rest of the row | data-model §4.2 does not list them |
| an operator's handle in a manifest | matched to the person's slug with `.` and `_` read as `-` (`ada.l` → `ada-l`): the manifest's syntax allows dots, catalogue slugs do not | agent-repo-spec is silent |
