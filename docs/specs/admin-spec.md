# `ops-admin.ever.co` — Ever Ops staff admin and provider portal, build specification

Build-level spec for `apps/admin` (staff) and the `/provider/*` area of `apps/web` in `ever-co/ops` (architecture
§12 P1/P2/P3). The staff admin at `ops-admin.ever.co` is for **Ever Ops staff only**; the **provider portal** is what an
agency's own admins, operators and billing people use, a role-scoped route group of `ops-app.ever.co` (§4A). Both
share the editing components and the editing model of §5. The spec **excludes the operator console** (needs-a-look
queue, instance view, session attach, daily report composer, team view), which has its own spec:
[`operator-console-spec.md`](operator-console-spec.md) — served at `ops-app.ever.co/console/*` for provider
operators (api-spec §5A.5) and reachable by Ever Ops staff for incidents at
`ops-admin.ever.co/console` (api-spec §6.5). This spec reserves the `/console/*` routes and the console scopes for
it and does not describe them.
Companion: [`customer-app-spec.md`](customer-app-spec.md) (customer area of `ops-app.ever.co`). Contract:
[`api-spec.md`](api-spec.md). Sibling specs: [`ui-kit-spec.md`](ui-kit-spec.md),
[`observability-spec.md`](observability-spec.md), [`deployment-spec.md`](deployment-spec.md),
[`teams-spec.md`](teams-spec.md), [`catalogue-spec.md`](catalogue-spec.md).

**Read first:** [`../README.md`](../README.md), [`catalogue-spec.md`](catalogue-spec.md) (content
model), [`../architecture.md`](../architecture.md) §3/§4/§6/§7/§8/§10/§11,
[`metering-billing-spec.md`](metering-billing-spec.md), Ever One's design docs.
The staff admin is built on Ever Now's admin app (`apps/admin`: `serve.mjs`, `origin-guard.mjs`, `src/gate.tsx`,
`src/authority.ts`, `src/server/session.ts`, `src/server/staff.ts`, `src/routes/{login,2fa,scopes}`).

> **Key rules.** Ever Ops has no fee of its own, no price floor and no special rate for any provider, Sample Agency
> included: admin and portal show prices read-only, mirrored from Ever Now, with an **Edit in Ever Now** link.

> **What is built.**
>
> - **Staff admin:** `apps/admin` has its sign-in page (e-mail link and the admin origin's issuers) and `/hello`; none
>   of the screens of §3–§9 exist. The staff API (`/v1/staff/*`) serves the second factor (enrol, confirm, present,
>   recovery), `me`, catalogue moderation, engagements (list, create, read, change, end, suspend, resume, gate,
>   offboarding steps), Ever Now sales and their activation links, gateway apps, instances (list, create, read, retry a
>   step), provider applications and providers (create, activate, members, onboarding, payout-account verification).
>   The scope vocabulary is the list in `crates/domain/identities/src/lib.rs`; `authority.ts` (§1.4) is not built.
> - **Provider portal (§4A):** the desk, the catalogue of agents, humans and teams, prices read from Ever Now, releases,
>   operators and the second factor. The provider API also serves engagements, the console queue, "List on Ever Now",
>   API keys, webhook endpoints, legal acceptance, payout accounts and statements, time logs and tasks.
> - **Not built:** the staff screens, the break-glass switch of §2.2 (the e-mail link always works for staff, and every
>   staff action needs the TOTP), revisions and the publish pipeline of §5, entity translations (§5.5), media (§5.6),
>   the bulk tools of §7, and the reports, incidents, legal-version and flag pages.

---

## 0. Assumptions

| # | Assumption |
|---|---|
| B1 | Product defaults: prices are each provider's, set in Ever Now; Gauzy is Sample Agency's timesheet mirror, for direct engagements only; retention is per engagement, 7–180 days, default 30, chosen by the customer; minutes round to 6, nearest, per instance per day; `deploy.production` always needs the client's explicit approval; no third-party operators *inside a provider* (other agencies are providers in their own right); operated agents and teams start at the next free operator slot; Sample Agency lists 25 agents; errors go to GlitchTip; public forms use honeypot + rate limits + e-mail verification, no captcha; commerce is Ever Now's and operations are Ever Ops's (the Now-vs-Ops boundary). |
| B2 | Staff admin is a **separate SolidStart 2 app and image** (`ghcr.io/ever-co/ever-ops-admin`, port 3001 per deployment spec) on its own origin `ops-admin.ever.co` (`ops-admin-dev.` / `ops-admin-stage.` in lower envs), built on Ever Now `apps/admin`: own cookie, `X-Robots-Tag: noindex, nofollow` on every response, hydration runtime never stripped, `origin-guard.mjs`. The **provider portal** is the `/provider/*` route group of `apps/web` (image and Service `ever-ops-web`) on `ops-app.ever.co` (§4A). |
| B3 | Staff sign in by e-mail link or through an issuer of the admin origin (`EVER_OPS_OIDC_ADMIN_ISSUERS`; on the hosted service Ever ID, with a confidential client of its own whose secret the API holds) and then present a **local TOTP second factor** (Ever Now `crates/auth` `totp.rs`, seed encrypted with `EVER_OPS_TOTP_KEY` held outside the DB). Being staff = holding at least one live `platform.*` grant (as in Ever Now: **no `is_staff` bit**). Provider members use the same TOTP machinery on `ops-app.ever.co` (§4A.1). |
| B4 | All staff data goes through `/v1/staff/*`, all provider-portal data through `/v1/provider/{provider}/*`, called by server functions (or the same-origin `/v1` proxy) with `x-ops-session`. Every staff action passes `require_scope` and receives the non-`Clone` `#[must_use]` `AuthorisedAction` witness whose only consumer writes the `staff_audit` row **inside the action's own transaction** (Ever Now `crates/api/src/staff.rs`); provider actions write `audit_events` with `provider_id` the same way. |
| B5 | **Agency website content is not edited here.** Page copy, case studies, testimonials, logos, jobs, applications, packages, team stats, footer and navigation, redirects and SEO overrides belong to each agency's own site/CMS. Admin edits **Ever Ops entities** only: providers, catalogue as **operational definitions** (humans, agents, teams, operators, slot calendars, releases, media — prices are mirrored read-only from Ever Now), engagements, usage and payouts, operations, Ever Ops legal versions. Legal *text* comes from the legal package; admin registers legal *versions*. |
| B6 | Catalogue entities store localized fields as JSONB `tr` per the data-model (English source, per-field fallback, `published_locales` / `machine_translated`). 13 locales: **ar, bg, de, en, es, fr, he, it, nl, pl, pt, ru, zh** (ar, he RTL), because agency sites (sample-agency.example.com) publish in all of them. **Catalogue text is English-first**: English is required and published; machine translation and the per-locale moderation of §5.5 are **gated behind the flag `catalog.translations` (off by default)**. |
| B7 | Media lives in MinIO: public bucket `ever-ops-media-{env}` served at `https://ops-media.ever.co/…` (`-dev.` / `-stage.` in lower envs), private bucket `ever-ops-private-{env}` (exports, raw imports). Imported legacy files keep their original path in `media_assets.legacy_path`. |
| B8 | Admin and portal UI are English only, strings externalized under `admin.*` / `m.provider.*` in `packages/kit/messages/en.json` (`@ever-ops/messages`). |
| B9 | The worker owns every slow or external operation (provisioning through Ever One, "List on Ever Now" pushes and price-mirror pulls, usage reports to Ever Now, the Ever Works sync, media variants, imports, feed revalidation webhooks, exports, payouts). Admin enqueues and watches; it never calls third parties itself. |
| B10 | Endpoints in §10 are the concrete staff and provider API ([`api-spec.md`](api-spec.md) §5A, §6). |

---

## 1. Staff roles and scopes

### 1.1 The closed scope vocabulary (`ever_ops_auth::PlatformScope`, mirrored in `apps/admin/src/authority.ts`)

Ever Ops staff only. Each scope is granted individually; **no scope implies another** (as in Ever Now:
`platform.scope.grant` is implied by nothing and cannot grant itself). Reads that expose customer PII,
money, provider payouts or audit data need their own read scope; other reads need any live grant.
Provider staff never hold these scopes; provider scopes are §4A.1.

| Scope | Purpose (shown on the grant page) | Dangerous actions under it (step-up §2.4) |
|---|---|---|
| `platform.providers.read` | Read providers, their members, agreements, Ever Now seller-workspace links, payout-account status. | — |
| `platform.providers.write` | Onboard, activate, edit, suspend, reinstate and offboard providers; reset a provider member's factor on the owner's request. | suspend, offboard |
| `platform.catalog.write` | Edit any provider's humans, agents, teams and media on that provider's documented request (never prices — they are Ever Now's); curate platform facets (categories, technologies). | — |
| `platform.catalog.moderate` | Approve / request changes / hide provider catalogue entries per channel; cross-provider release kill switch. | release kill switch, hide a published entry |
| `platform.engagements.write` | Create and edit engagements, team, caps, plans on a provider's behalf (prices are Ever Now's; gate mode and retention are the customer's); manage unassigned leads and direct-door trial applications. | — |
| `platform.engagements.suspend` | Suspend and resume engagements; end engagements (starts archiving). | end engagement |
| `platform.clients.read` | Read customer organizations, members, connections (metadata only), legal acceptances. | — |
| `platform.clients.write` | Edit customer org profiles on a verified request, change roles on a verified request, process deletion requests, issue customer API keys. | process deletion, ownership change |
| `platform.clients.support_view` | Open a time-boxed, read-only, audited view of a customer's app. | open support view |
| `platform.billing.read` | Read entitlement pools, usage reports and usage statements, Ever Now payout imports, Ever Works settlements, the ledger, reconciliation, Stripe Connect events, per-provider Gauzy sync. | — |
| `platform.billing.adjust` | Grant staff minute credits (`staff_credit` pools) and correct metered minutes (adjustment usage reports to Ever Now), issue and settle at-cost provider usage invoices (`CMU-`), resend usage reports, replay webhooks and Connect events. | credits over threshold, invoice write-off (two-person, §9) |
| `platform.billing.refund` | Record an Ever Now refund, revocation or dispute outcome that the webhooks and the nightly sweep missed (clawback fallback). Refunds themselves are executed in Ever Now. | any clawback (two-person over threshold) |
| `platform.payouts.run` | Prepare, approve, hold and release provider payouts. | approve a payout (two-person over threshold) |
| `platform.operators.manage` | Incident-time operator reassignment and certification overrides across providers. Day-to-day work is `provider.operators.manage`. | decertify with live assignments |
| `platform.provisioning.run` | Provision, pause, resume, snapshot, resize, upgrade release of instances through Ever One; read platform health. | — |
| `platform.provisioning.destroy` | Destroy an instance's machine through Ever One — only as **export → verify → destroy** (the agent-machines exemption: the workspace export is verified first and kept for the engagement's `retention_days`). | always (type-to-confirm, two-person within retention) |
| `platform.console.operate` | *(owned by the operator console spec)* Incident access to the needs-a-look queue and instance view of any provider. | per console spec |
| `platform.instances.attach` | *(owned by the operator console spec)* Break-glass attach to an instance session. | per console spec |
| `platform.incidents.manage` | Declare, update and close incidents (scope, billable flag, affected providers). | declare a non-billable fleet-wide incident |
| `platform.sync.run` | Push/retry "List on Ever Now" listings and the Ever Works sync; pull Ever Now price mirrors; replay inbound webhooks. | — |
| `platform.queue.manage` | Retry, reschedule or cancel worker jobs; view parked jobs. | cancel a money job |
| `platform.import.run` | Run a provider's legacy catalogue import and its parity checks. | apply import to prod |
| `platform.legal.publish` | Register and publish Ever Ops legal versions (platform terms, customer terms, DPA, provider agreement, trial terms, operated-agents addendum, gate waivers, deploy consent). | publish a material legal version |
| `platform.settings.write` | Edit tiers (labels, defaults), SLAs, moderation rules, the default retention days, the applicant-PII anonymisation window, the slot booking horizon, payout cadence and holdback, and required legal documents. | change the default retention, the anonymisation window or payout defaults |
| `platform.flags.write` | Create and change feature flags. | flip a flag in prod |
| `platform.reports.read` | Read margin, token, conversion, operator, provider, team and receivables reports. | — |
| `platform.audit.read` | Read the staff audit log and the customer and provider audit logs. | — |
| `platform.read_all` | *(owned by the operator console spec)* Read every provider's console data (queue, instances, engagements) for incidents and audits. | — |
| `platform.kill_switch` | *(owned by the operator console spec)* Pause / hold instances across providers (kill switches). | always |
| `platform.act_on_behalf` | *(owned by the operator console spec)* Approve, edit or reject a provider's queue item during a declared incident or at the provider admin's written request; labelled "acted as Ever Ops staff". | always (reason) |
| `platform.scope.grant` | Grant and revoke staff scopes. Implied by no other scope. | always |

**31 scopes** — the closed staff list is canonical in api-spec §1.3.1 (the three console scopes above included).
There are no website content scopes: website content belongs to the agency's own CMS.

### 1.2 Presets (UI shortcuts only; stored as individual grants)

| Preset | Scopes |
|---|---|
| Owner | all |
| Provider success | `platform.providers.read`, `platform.providers.write`, `platform.catalog.moderate`, `platform.clients.read`, `platform.engagements.write` |
| Moderator | `platform.catalog.moderate`, `platform.catalog.write`, `platform.providers.read` |
| Customer support | `platform.clients.read`, `platform.clients.support_view`, `platform.engagements.write`, `platform.billing.read` |
| Incident commander | `platform.incidents.manage`, `platform.provisioning.run`, `platform.console.operate`, `platform.instances.attach`, `platform.operators.manage` |
| Ops engineer | `platform.provisioning.run`, `platform.sync.run`, `platform.queue.manage`, `platform.import.run`, `platform.flags.write` |
| Finance | `platform.billing.read`, `platform.billing.adjust`, `platform.billing.refund`, `platform.payouts.run`, `platform.reports.read` |

*(Account and operator work are provider roles, §4A.1.)*

### 1.3 Grant rules

- Grants are rows `staff_scope_grants(user_id, scope, granted_by, granted_at, reason, revoked_at?, revoked_by?)`.
- A grant does nothing until the account has a TOTP factor **enrolled and presented on the current
  session** (Ever Now's "enrol-before-effect").
- Nobody can grant or revoke their own `platform.scope.grant`; granting `platform.scope.grant` to someone
  else needs a second `platform.scope.grant` holder's confirmation (two-person, §9). The UI warns when
  fewer than two live `platform.scope.grant` holders exist.
- Revoking a scope takes effect on the next request (no cache).
- A staff member who is also a member of a provider (e.g. one who also works at an agency) holds
  the two independently; admin shows a "also provider member of Sample Agency" note on `/staff/:id`, and
  staff actions on that provider's objects ask for a reason that names the conflict.

### 1.4 `authority.ts` contract

Built on the Ever Now module with only the vocabulary changed: `SCOPES` (the tuple above), `SCOPE_PURPOSE`,
`refusalFor(session, scope)` with the **same order as the API's `scope_refusal`**: no session →
factor not enrolled → factor not presented → scope not held → session expired, each returning one
sentence; `pageRefusal`, `may`, `navFor` (filters on grant only), `minutesLeft`. A unit test pins the
order and every sentence. The provider portal has the same module over `provider.*` scopes derived from
roles (`apps/web/src/provider-authority.ts`), with an extra first refusal "you are not a member of this
provider".

---

## 2. Authentication, second factor, session, origin isolation

### 2.1 Sign-in

1. `/login` → one button per issuer of the admin origin (on the hosted service **Continue with Ever ID**)
   (form POST `/login/start`, origin-guarded) → OIDC code + PKCE exactly as the
   customer app (customer app spec §2.1) but with the admin origin's own client, redirect
   `https://ops-admin.ever.co/auth/callback`, sealed cookie `ops_admin_oidc` (Path=/auth, 10 min), and
   `prompt=login` always (no silent SSO into admin). As built, the paths are those of the customer app (customer app
   spec §2.1) on the admin origin, with the attempt cookie `__Host-ops_admin_oidc` and the API's
   `POST /v1/auth/oidc/{issuer}/exchange`, which answers `403 not_staff` as in step 2.
2. Callback → `POST /v1/staff/auth/oidc/exchange {issuer, code, code_verifier, redirect_uri, nonce}` → the
   API verifies the ID token, finds the staff account linked to the subject, and answers:
   - `{session_token, expires_at, account, factor:{enrolled, …}}` when the account holds ≥ 1 live
     `platform.*` grant → admin sets `__Host-ops_admin` and redirects to `/2fa`;
   - `403 not_staff` otherwise → real 403 page "This account has no Ever Ops staff access" (no session
     minted). A provider member who lands here sees the same page with a link to `ops-app.ever.co/provider`.
3. `/2fa`: **enrol** (QR + secret shown once, confirm with a code, 10 recovery codes shown once with
   copy/download) or **present** (6-digit code or a recovery code). Ever Now `totp.rs` semantics: one
   acceptance per time step (compare-and-set), lockout after 5 failures for 15 min, a seed rewrite
   de-authenticates every session of that account.
4. Linking a subject to a staff account: `platform.scope.grant` holders invite staff by e-mail on
   `/staff` (§4.12); the invitee's first sign-in with that verified e-mail links the subject to the account.

### 2.2 Break-glass e-mail link (identity-provider outage)

Behind flag `auth.staff_magic_link` (default **off**; switched on only for an identity-provider outage, with the switch itself audited): `/login/email` → Ever Now staff magic link
(`POST /v1/staff/auth/login` answers identically for every address; 15-min single-use token) →
`/login/verify` → same TOTP step. Allowed only for accounts with an enrolled factor. Every use raises
an alert to `#ops` (notify) and an audit row `auth.break_glass`.

### 2.3 Session policy

| Item | Value |
|---|---|
| Cookie | `__Host-ops_admin` (prod/stage), `ops_admin_session` (dev http); `HttpOnly; Secure; Path=/; SameSite=Strict` |
| Audience | `staff` (refused on `/v1/client/*`; client sessions refused on `/v1/staff/*`) |
| Absolute TTL | **12 h**, no renewal (Ever Now `STAFF_SESSION_TTL`); cookie `Max-Age` from `expires_at` |
| Idle timeout | **2 h** without a request |
| Session clock | header shows "Session ends in 3 h 12 min"; warning toast at 15 min |
| Sign out | `POST /logout` → API revokes → cookie cleared → `/login` |
| Concurrent sessions | allowed; `/me` lists them with revoke |

### 2.4 Step-up

Dangerous actions (column 3 of §1.1, plus everything in §9) require a TOTP code presented within the
last **5 minutes**: the API answers `403 factor_stale`; the admin opens `StepUpDialog` (code input)
→ `POST /v1/staff/2fa/present` → the user clicks the action again.

### 2.5 Origin isolation

- Own image, own Deployment and Ingress; nothing else served on `ops-admin.ever.co`.
- `X-Robots-Tag: noindex, nofollow` on every response; `robots.txt` `Disallow: /`; no sitemap; no
  analytics, no third-party script or font; no external images except the Ever Ops media host.
- `origin-guard.mjs` (Ever Now, unchanged logic): state changes need `Sec-Fetch-Site ∈ {same-origin,
  none}` or `Origin` host == `Host`; `same-site` refused (`ops-app.ever.co`, `now.ever.co`, `ever.co` are
  same-site).
- CSP: `default-src 'self'; script-src 'self' 'nonce-{n}'; style-src 'self' 'nonce-{n}'; img-src
  'self' data: blob: https://ops-media.ever.co https://ops-media-dev.ever.co https://ops-media-stage.ever.co;
  connect-src 'self'; frame-src <the registered site origins of providers> (catalogue preview pane only,
  §5.3); frame-ancestors 'none'; form-action 'self' https://auth.ever.co; base-uri
  'none'; object-src 'none'`.
- `Cache-Control: no-store` on all HTML and `/v1` responses.
- Every environment is public, no Basic-Auth gate; staff access rests on sign-in and TOTP.
- The provider portal (§4A) follows the `ops-app.ever.co` rules (customer app spec §14) with the same
  `noindex` and `no-store` headers.

---

## 3. Shell, gate pattern, shared UI behaviour

- **Layout:** header 60 px (logo "Ever Ops admin" + env badge `DEV`/`STAGE`/`PROD` in warning/
  info/danger tone, provider filter (All providers / one provider, remembered per user), command
  palette, session clock, user menu); sidebar grouped: *Desk* · *Providers* (Providers, Moderation) ·
  *Catalogue* (Agents, Humans, Teams, Categories & technologies, Translations, Media) · *Sales* (Leads,
  Trials, Engagements, Customers) · *Operations* (Provisioning health, Incidents, Operators, Console →) ·
  *Money* (Usage & pools, Payouts, Reports) · *System* (Sync, Jobs, Import, Legal versions, Flags, Settings,
  Staff, Audit). `navFor(session)` shows only items whose scope is granted (Ever Now rule: filter on the
  grant, not on the factor, so the desk explains why things are inert). *(There is no Site content
  group — case studies, testimonials, logos, jobs, applications, packages, team stats, footer products,
  navigation, redirects: website content lives in each agency's own CMS.)*
- **Provider labelling:** every list row and detail header of a provider-owned object shows the
  provider chip; cross-provider lists are filterable by provider; nothing merges two providers' money
  without a per-provider breakdown.
- **Gate:** every page wraps its body in `<Gate scope=… title=…>` (Ever Now `gate.tsx`): a real HTTP 403
  naming the missing scope and the fix ("Enrol or present your second factor").
- **Controls:** every action button is live or disabled with a visible `Reason` sentence from
  `refusalFor`.
- **Reads:** `Read<T> = {ok:true,data} | {ok:false,status,message}` (Ever Now `server/staff.ts`); failures
  render `ReadFailure` with the API's own words and status.
- **Tables:** `DataTable` with server-side sort/filter/cursor pagination, column chooser saved per
  user (localStorage), CSV export of the current filter where the scope allows, row → detail page.
- **Forms:** native `<form>` + SolidStart `action()` (works without JS, Ever Now rule); inline validation
  mirrors server rules (§6); optimistic concurrency with `If-Match: <rev>` → `409 stale` shows a
  "Someone else changed this — review their changes" diff dialog; unsaved-changes guard on navigation.
- **Confirmations:** `ConfirmDialog` with consequences listed; type-to-confirm for the actions in §9;
  every destructive or money action asks for a **reason** (≥ 10 chars) that lands in the audit row.
- **Theme:** **dark default** like Ever Now: an absent choice is dark and the OS setting is not consulted; light only by the toggle, stored per user
  (same tokens as the portal); system font stack; density "compact" (13 px tables, 32 px rows) is the
  admin default.

---

## 4. Route map

Columns: **Scope** = page gate (actions may need more). Every list has empty/loading/error states per
§3; every detail page has an **History** tab (audit rows for that target, `platform.audit.read` not required
for a target's own history if the viewer holds the page scope).

### 4.1 Desk

| Route | Scope | Content |
|---|---|---|
| `/` | any grant | tiles linking to work: provider applications to review, catalogue entries awaiting moderation, unassigned leads, trial applications waiting for a provider's decision longer than its SLA, "List on Ever Now" push and price-mirror errors, usage reports not acknowledged by Ever Now, Ever Now refund and dispute holds, reconciliation mismatches, failed/parked jobs, sync errors, instances `failed` / machines `unhealthy` (Ever One), machines waiting for a verified export before destroy, open incidents, engagements with < 20 % hours, provider usage invoices (`CMU-`) overdue, payouts awaiting approval or failed, providers with an unverified payout account, translations outdated. Each tile hidden if the scope is missing |
| `/2fa` | any session | enrol/present/recovery codes (Ever Now) |
| `/me` | any session | own sessions, factor status, recovery codes remaining, regenerate codes (step-up) |

### 4.2 Catalogue — agents

| Route | Scope | Purpose / data / actions |
|---|---|---|
| `/catalog/agents` | any grant (read), `platform.catalog.write` (create on a provider's request) | table: provider, avatar, name, slug, title, tier, price (Ever Now mirror), **Operated / Automated**, featured, **moderation** state, publication per channel (provider site feed / Ever Now / Ever Works chips with sync status), default release, live instances, certified operators count, teams it belongs to, translation completeness. Filters: provider, tier, moderation, channel status, featured, has issues. **New agent** (provider required) |
| `/catalog/agents/new` | `platform.catalog.write` | create form (§6.1 required fields, provider first) → draft owned by that provider |
| `/catalog/agents/:slug` | any grant / `platform.catalog.write` | tabs below (the provider portal shows the same tabs for its own agents, §4A.2) |

Agent detail tabs:

| Tab | Content and actions |
|---|---|
| **Profile** | §6.1 fields; localized fields with the locale switcher (§5.5); Save draft (`platform.catalog.write` in admin, `provider.catalog.write` in the portal) |
| **Avatar** | upload light + dark robot avatars (PNG/WebP ≥ 512×512, square) or **Generate** (deterministic generator seeded by slug) → preview at 64/96 px on both rings and themes; `platform.catalog.write` / `provider.catalog.write` |
| **Releases** | list from the Agent Registry (`agent_releases`, registered by the provider's repo CI or portal): version, git tag/sha, registered at, eval status (passed/failed + run link), state `registered → evaluated → approved → default → deprecated → withdrawn`, instances on it, public changelog (Markdown, English; editable summary for listings). Provider actions (portal): approve (after evals pass), **Set default**, deprecate, **Kill switch**. Staff: **Kill switch** (`platform.catalog.moderate`, step-up, reason) for security incidents — withdraws the release everywhere: the worker pauses every instance on it into needs-a-look and blocks new provisioning on it (architecture §8 "per agent profile kill switch"). Manifest (`agent.toml`) shown read-only; runtime/models/budget fields are internal and never exported to public APIs |
| **Pricing** (read-only) | the profile's price per **operated agent-hour** (or agent-hour when automated), block discounts, min block and trial slot as **mirrored from Ever Now** (`ever_now_price_mirror`, with "price on Ever Now · read <time>"), with **Edit in Ever Now** (the seller console) — in the portal also the **List on Ever Now** wizard (§4A.2), which proposes them on the provider's behalf; tier (from the platform tiers) and trial eligibility (**every tier and teams**) are Ever Ops facts. There is no price field anywhere in Ever Ops: one price master, so one price everywhere |
| **Mode** | **Operated** (managed: a certified operator drives and reviews; needs-a-look items) or **Automated** (unmanaged: no operator; gated actions follow the gate mode the buyer chose — `buyer_approves` by default; production deploys always need the client's explicit approval). Switching is a provider action (§4A.2) with an explicit acceptance; staff see the mode, who accepted and when |
| **Operators** | certified operators (the provider's people) with certification evidence; certification is a provider action (§4A.3); staff override only in incidents (§4.10); mismatch banner if the release manifest's `[operators].certified` differs from the registry (registry wins) |
| **Moderation** | state (`pending / approved / changes_requested / hidden`), the diff against the last approved revision, history of decisions; actions (`platform.catalog.moderate`): **Approve**, **Request changes** (note to the provider), **Hide** (reason; unpublishes everywhere) |
| **Publication** | per channel: `off / draft / published` — provider site feed (featured flag + order; providers that integrate directly only), Ever Now (**List on Ever Now**: **Operated** / **Automated** badge; the first push creates **this profile's own Ever Now account + handle** in the provider's seller workspace through Ever Now's listing API — status `requested → creating → active` or `error` with **Retry**; a self-hosted instance uses its own workspace credentials), Ever Works (requires listing id); each shows sync status (§4.8) with **Push now** (`platform.sync.run`). Publishing is a provider action subject to moderation; staff see it read-only. Unpublishing an agent with live instances is allowed (it only hides listings) and says so |
| **Teams** | teams this agent is a member of (role, team-only flag) |
| **Instances** | read-only list of instances of this agent (links to provisioning) |
| **History** | audit rows |

### 4.3 Catalogue — humans, teams, categories, technologies

| Route | Scope | Purpose |
|---|---|---|
| `/catalog/humans` | any grant | table: provider, photo, name, title, kind (employee/contractor), active, rates (mirror), Upwork/Ever Now links, operator yes/no, teams, moderation, order |
| `/catalog/humans/new`, `/catalog/humans/:slug` | `platform.catalog.write` | tabs: **Profile** (§6.2), **Rates** (read-only: the human-role rates as mirrored from the provider's Ever Now listing or recorded for reference), **Links** (Upwork URL, Ever Now URL — "coming soon" state allowed, LinkedIn/GitHub social links), **Teams** (memberships and roles), **Moderation**, **Publication** (provider feed on/off, order), **History**. *(Case studies live in the agency's CMS, which references people by their Ever Ops slug.)* |
| `/catalog/teams` | any grant (read), `platform.catalog.write` (create/edit on a provider's request) | table: provider, team name + slug, lead, members (avatar stack: humans / operated / automated agents), **billing mode** + rate (team rate per team-hour, or "per member" — both mirrored from the Ever Now listing), concurrency + live engagements, next free slot (lead and operators), moderation, publication per channel (feed / Ever Now Team profile / Ever Works), composition check status. Filters: provider, moderation, check failing |
| `/catalog/teams/new`, `/catalog/teams/:slug` | `platform.catalog.write` / `platform.catalog.moderate` | tabs: **Profile** (§6.15), **Members** (§6.15 member editor: kind, ref, role, instances, Operated/Automated, operator, mirrored member rate, hours share, team-only; replacement history), **Pricing** (read-only mirror of the Ever Now listing: **billing mode** `per_member` "Billed per member" / `team_rate` "Billed as a team", with the one-sentence explanation previewed as buyers see it; team rate (any value, **no floor**), member rates, block discounts; **Edit in Ever Now**), **Check** (composition guard results: lead, members, releases, operator certifications of operated agents, automated members' acceptance, mirrored rates for the mode, human capacity vs concurrency), **Moderation**, **Publication** (per channel; teams appear on the provider's site feed, as an Ever Now **Team** profile `now.ever.co/@<slug>` through List on Ever Now, and as one Ever Works entry), **Engagements** (live and past team engagements), **History** |
| `/catalog/categories` | `platform.catalog.write` | platform-wide catalogue categories (agent/human/team facets). *(Project tags and project categories — legacy `tag`, `project-category` — belong to the website content.)* |
| `/catalog/technologies` | `platform.catalog.write` | tech categories (legacy `tech-category`: title, description, techId, iconLabel, iconLink) and technologies (legacy `techno`: title, description, iconLabel, iconLink, icon); 68 + 4 imported rows; drag-order within category; shared by every provider (providers propose additions through support) |

### 4.4 Sales — leads, trials, engagements, clients

| Route | Scope | Purpose / actions |
|---|---|---|
| `/leads` | `platform.engagements.write` | all providers' leads that reached Ever Ops (agency-site hand-offs and trial leads, Ever Ops direct trial requests, Ever Now purchases, Ever Works enablements) plus **unassigned** Ever Ops direct leads. *(An agency's general contact-form and hire-us inquiries stay in its own CRM.)* Columns: provider (or "unassigned"), source, source site, company, contact, received, status `new → contacted → call_booked → plan_sent → won \| lost`, owner. Actions: **assign to a provider** (moves it to that provider's desk), assign owner, change status (lost needs reason), add note, **Create engagement** (prefilled) |
| `/trials` | `platform.engagements.write` | **trial-approval queue across providers** (application → approval → $9 non-refundable verification fee paid on **Ever Now's trial slot** and passed to the provider → grant → start at the next free operator slot): provider, path (`ever_now` / `direct`), status (`submitted / approved / rejected`), fee (Ever Now path: paid at), proposed and booked start, grant state, valid until (30 days from the scheduled start), company, domain, agent or team, description excerpt, risk flags (free-mail, repeat company), age vs provider SLA. Normally decided by the provider (§4A.4); Ever Now-path rows are read-only here (the decision is relayed to Ever Now or taken in Ever Now's console); on direct-path rows staff act when the provider asks or the SLA is breached: **Approve** (scope, operator for operated agents, max minutes) / **Reject** (customer-visible reason), extend expiry. No grant and no provisioning exist before Ever Now's `time.slot_won` with `sale_type = trial` (Ever Now path; a declined application — `trial.declined` — is never charged) or the provider's grant (direct path, no money) |
| `/engagements` | `platform.engagements.write` (read also via `platform.clients.read`) | table: name, customer org, **provider**, **kind** (agent / team / human), **team** (+ mirrored team billing mode), channel (`ever_now` / `ever_works` / `direct`), state, gate mode, retention days, booked start, hours this week/cap, hours balance, account lead (provider member), lead operator |
| `/engagements/new` | `platform.engagements.write` | form §6.3 (provider required; team optional) |
| `/engagements/:id` | `platform.engagements.write` | tabs: **Overview** (fields §6.3; **Send plan** → creates a `plan` approval (7-day expiry) for the customer and moves `draft → proposed`), **Team** (team engagements: the team, members, instances per agent member, readiness and kickoff brief; solo: humans with rate + contract kind/URL, agents as planned instances: agent, release, rate; operators), **Prices** (read-only: the Ever Now price per member or team as mirrored at each purchase; private offers and discounts are Ever Now's), **Hours & pools** (consumption chart — team engagements show billed team-hours and member evidence — entitlement pools by source (`ever_now_slot`, `trial`, `staff_credit`, `everworks_postpaid`, `direct`) with the Ever Now slot link (`slot_id`) and its mirrored `expires_at`, money-back window of the first block, **Grant minutes** → §4.6 staff credit form prefilled, `platform.billing.adjust`), **Gate** (read-only — the customer owns it: gate mode (`buyer_approves` default / `provider_decides` / `no_gate`), the accepted waiver version and date, the provider's trusted kinds, deploy environments and the production-deploy consent), **Caps** (engagement and per-instance weekly caps; staff may set a *hard* cap the customer cannot raise), **Approvals** (read-only list of customer approvals), **Suspension** (`platform.engagements.suspend`: suspend with customer-visible reason + internal reason → all instances `suspended`; resume; **End engagement** → `archiving`: workspace export → verify → destroy, the export kept for the engagement's `retention_days` (7–180, default 30) — on the provider's end request or by staff decision), **Usage** (daily usage reports sent to Ever Now with their ack state, weekly usage statements; refunds and disputes link to Ever Now), **Time logs** (human engagements and per-member teams' humans: logs, buyer approvals, disputes), **History** |
| `/clients` | `platform.clients.read` | customer orgs: name, country, created, members, providers they work with, engagements, hours balance per provider, flags (Ever Now payment hold, MFA required, deletion scheduled, trial used, `pending_claim`) |
| `/clients/:org` | `platform.clients.read` | tabs: **Profile** (edit with `platform.clients.write`, reason "verified request #"), **Members** (roles; role change/ownership transfer with `platform.clients.write` + reason), **Engagements** (all providers), **Connections** (tool, status, installed by/at, routes per provider — never tokens), **Usage statements** (per provider; receipts and invoices are Ever Now's), **Legal acceptances** (doc, version, user, time), **Trial grants** (per provider), **Doors** (hand-off and activation tokens: kind, provider, issued, redeemed by/at — hashes only), **Requests** (support requests: staff change, memory export, platform, other — routed to provider or Ever Ops, status, assignee, reply), **Exports**, **Deletion** (scheduled date, preconditions; **Process deletion** after the window, `platform.clients.write`, two-person §9), **Client audit** (the org's customer-visible audit, `platform.audit.read`), **Support view** |
| `/clients/:org/view/*` | `platform.clients.support_view` | **impersonate-read**, §4.4.1 |

#### 4.4.1 Support view (impersonate-read)

1. Staff clicks **Open support view** → dialog: reason (required), ticket/request reference
   (required), duration (15 / 30 / 60 min, default 30), optional "as user" (a member, to see their
   role's view; default owner view) → step-up → `POST /v1/staff/support-views {org_id, as_user_id?,
   reason, reference, minutes}` → `{view_id, expires_at}`.
2. The API writes a staff audit row **and** a customer-visible audit row ("Ever Ops support viewed
   your workspace — ref #123", customer app spec §6.11); no customer session is minted.
3. Admin renders `/clients/:org/view/{dashboard,engagements/:id,engagements/:id/team,agents,agents/:id/diary,approvals,connections,hours,members,audit}`
   with the **same page components as the customer app** (the `portal-views` route group of `apps/web`, imported by
   `apps/admin` through the pnpm workspace — a route group, not a package; `readOnly` prop) fed by `GET /v1/staff/support-views/:view_id/client/<same path as
   the client API>` which returns **client DTOs** (the denylist of customer app spec §12.2 applies).
4. A fixed banner shows "Support view of Acme — read-only — ends in 22 min — Exit"; every control that
   would mutate is absent (not just disabled); expiry → redirect to `/clients/:org`.
5. No client notification beyond the audit row.

### 4.5 Provisioning health (through Ever One)

Ever Ops asks Ever One for machines (api-spec §8A); these screens show Ever Ops's view of that
contract and let staff act through it. Machines, images and runtimes themselves are operated in Ever
One's own tooling.

| Route | Scope | Purpose |
|---|---|---|
| `/provisioning` | `platform.provisioning.run` (read with any of `platform.provisioning.run`, `platform.console.operate`) | instances table: id, **provider**, agent + release, Operated/Automated, team (if a team member), customer org/engagement, state, backend (`kubernetes`/`hetzner`/`proxmox`/`other_cloud`/`ever_node`, per the tenant's Ever One target policy), isolation (`sandbox` = gVisor pod, the default / `vm` = KubeVirt or a VM target), region, size, Ever One machine id, operator, created, last heartbeat (stale > 3 min = warning), health (CPU/mem/disk from the runtime heartbeat), est. cost/day (Ever One cost report), flags (kill-switched release, cap reached, provider suspended). Filters: provider, state, backend, agent, org, health. Bulk select for pause/resume (max 20) |
| `/provisioning/platform` | `platform.provisioning.run` | **Ever One health as Ever Ops sees it**: Provisioner and Inference API reachability and latency, machine-event stream lag (last `seq` applied), capacity per region × pool × size (Provisioner capacity query), warm-pool size, machines `unhealthy`/`failed` in the last 24 h, jobs waiting on Ever One, cost-report freshness; links to Ever One's own dashboards |
| `/provisioning/new` | `platform.provisioning.run` | wizard: engagement → agent (or a team member slot) → release (default preselected; withdrawn/deprecated not selectable) → target (only the backends the tenant's **Ever One target policy** allows — e.g. "our own Kubernetes", "EU Hetzner only", "trials on Proxmox"; no fixed backend per trial or paid engagement) → isolation (the tenant policy's default `sandbox`; `vm` where the policy requires it) → region (EU default) → size (from agent manifest default; override list) → operator (a certified operator of the engagement's provider; none for an automated agent) → review → **Provision** (enqueues `instance.provision` → Provisioner `POST /machines`) |
| `/provisioning/:instance` | `platform.provisioning.run` | header (state, provider, agent, release, org, operator, uptime); **Timeline** of state changes and provisioning steps (reserve id → Ever One machine requested → `machine.ready` → enroll → clone release → smoke eval → inference registration → attach workspace → bind connectors → assign operator → ready) with durations and errors; **Machine** (Ever One machine id, backend ids, IP (Tailscale), size, disk, image version, region — staff only); **Health** (last 24 h sparkline CPU/mem/disk, heartbeat); **Jobs** (worker jobs for this instance); **Logs** (link to Grafana/Loki pre-filtered by `instance_id`, opens new tab; never inline secrets); **Actions**: pause, resume, snapshot, resize (stop → resize → start; confirm), upgrade release (choose release; rollback = previous release, button shown after an upgrade), retry failed provisioning step, **Destroy** (`platform.provisioning.destroy`, §9: **export → verify → destroy** — the worker exports the workspace to object storage, verifies the export, then asks Ever One to destroy the machine; the export is kept for the engagement's `retention_days` and the audit row records all three steps; refused without a verified export); link "Open in console" (`ops-admin.ever.co/console/instances/:id`, staff incident access) |
| `/provisioning/images` | `platform.provisioning.run` | Ever One base images (`ever-agent-base-YYYY.MM`): version, instances on it, status (current/previous/retired) as reported by the Provisioner; read-only |

State-change actions go through jobs: the button posts, the row shows the transitional state, the
SSE topic `staff:provisioning` updates it. Every action asks for a reason when the instance belongs to
a customer (shown in the customer audit as "Paused by Ever Ops" without the internal reason, and in the
provider's audit with the reason).

### 4.6 Usage, pools and payouts (no commerce)

Ever Ops sells nothing: buyers pay **Ever Now** (5 % + 10 %, once), Ever Now pays Ever Ops as seller of record for Ever Ops
profiles (a self-hosted instance: its workspace owner), Ever Ops deducts Ever One usage at cost and pays the
provider. These screens follow that money as the billing spec books it (`metering-billing-spec.md`); none of
them prices, charges, invoices a buyer or refunds.

| Route | Scope | Purpose |
|---|---|---|
| `/billing` | `platform.billing.read` | overview: minutes reported to Ever Now this week/month by provider and channel (operated agent, automated agent, team, human), usage reports pending acknowledgement, Ever Now payouts received vs expected, Ever Works settlements, Ever One usage passed through at cost, provider payable / holdback / receivable, reconciliation status of the last 7 days, Gauzy sync status (direct engagements of providers that use it), webhook lag (Ever Now, Stripe Connect) |
| `/billing/pools`, `/billing/pools/:id` | `platform.billing.read` | **entitlement pools** across orgs: org, **provider**, engagement (or team), kind (`ever_now_slot`, `trial`, `staff_credit`, `everworks_postpaid`, `direct`), minutes granted / used / remaining, mirrored price per hour at purchase, Ever Now slot reference (`slot_id`), `expires_at` as Ever Now set it (mirrored; trials: 30 days from the scheduled start), money-back until (first block only), status (`pending / active / refunding / disputed / exhausted / expired / refunded / revoked / closed`); detail: consumptions per day, related ledger entries (`pool_ref`) and webhooks |
| `/billing/usage-reports` | `platform.billing.read` (resend: `platform.billing.adjust`) | daily **usage reports** sent to Ever Now (`POST /v1/seller-workspace/usage-reports`) per engagement and billing day: version (provisional / final / adjustment), minutes and previous minutes, member lines (`per_member` teams), pools drawn from, delivery state and Ever Now acknowledgement; **Resend** (idempotent) |
| `/billing/usage-statements` | `platform.billing.read` | weekly **usage statements** per org and provider (what customers see on their Hours page; informational, never an invoice) |
| `/billing/adjustments/new` | `platform.billing.adjust` | **staff minute credit or metered-minute correction**: org, **provider**, engagement, minutes (6-minute multiples, 6–12,000), kind (`minutes_credit` → a `staff_credit` pool, value 0 / `minutes_debit` / `meter_delta` → a new day version sent to Ever Now as an **adjustment usage report**; any money effect follows from Ever Now), **borne by** (`provider` / `platform` — e.g. an Ever One incident), reason code (`goodwill`, `incident_credit`, `trial_extension`, `correction`, `prepaid_import`, `ever_works_entitlement`), reason text (≥ 10 chars, internal), customer-visible note (optional, shown in the customer's audit and hours page), expiry. No conversion between prices (prices are Ever Now's). Two-person over thresholds (§9) |
| `/billing/clawbacks/new` | `platform.billing.refund` | **fallback only**: record an Ever Now refund, revocation or dispute outcome that neither the webhooks (`money.refund_settled`, `escrow.resolved`) nor the nightly sweep delivered: pool, kind (`refund / revoke / clawback`), minutes, Ever Now reference → the matching `ever.refund` / `purchase.revoke` / `ever.clawback` + `provider.clawback` entries; money-back (unused hours of the first block, 30 days) is requested and executed **in Ever Now** |
| `/billing/ever-now-payouts` | `platform.billing.read` | **Ever Now payout imports** (`ever_now_payout_import` + lines per `slot_id` — usage, trial fees, adjustments, refund clawbacks) from Ever Now's outbound `payout.paid` (one per settlement transfer; Ever Now settles each accepted usage report), matched to pools and to the payout statements they fund |
| `/billing/stripe-events` | `platform.billing.read` (replay: `platform.billing.adjust`) | Stripe **Connect** webhook log (provider payout accounts and transfers only — buyers pay in Ever Now): event id, type, received, processed state (`processed / skipped_duplicate / failed / pending`), error, related object links; **Replay** (idempotent by event id) |
| `/billing/ledger` | `platform.billing.read` | ledger browser (Ever Now `ledger` adapted): accounts (Ever Now clearing, Ever Works clearing, per provider payable / holdback / receivable, Ever One usage, payout clearing, trial fees pass-through), entries with postings (balanced) and `pool_ref`, filters (provider, org, engagement, pool, account, date, reference), entry detail with source (meter rollup, team rollup, Ever Now webhook or payout import, staff adjustment id, payout). **No edits**; corrections only through `/billing/adjustments/new` |
| `/billing/reconciliation` | `platform.billing.read` (resolve: `platform.billing.adjust`) | nightly job `reconcile.nightly` (R1–R12, metering-billing spec §6.7): usage reports vs Ever Now acknowledgements; Ever Now payout imports vs pools; Ever Works settlements vs ledger; payout statements vs Connect transfers; ledger balance. Rows: date, source, provider, expected, actual, difference, status `matched / mismatch / resolved`; resolve with note (and optional adjustment) |
| `/billing/gauzy-sync` | `platform.billing.read` (retry: `platform.sync.run`) | Gauzy sync from Ever Ops — **off by default (`gauzy.sync`)**: by default only Ever Now's connector writes to Gauzy; when enabled, direct engagements only: per day × instance: minutes exported, Gauzy time-log ids, status, error; **Retry** day/instance; agent-instance ↔ Gauzy employee mapping table |
| `/billing/payouts` | `platform.billing.read` (actions: `platform.payouts.run`) | **payout statements** per provider and period (per the payout cadence — a config constant, default monthly on the 15th, staff-editable with audit): opening payable, gross value at the price paid by channel (Ever Now payouts received for this provider's profiles — Ever Ops is seller of record —; Ever Works settlements), Ever Now's 10 % seller fee as a pass-through line, **$9 trial verification fees in full** (no platform fees), **Ever One usage at cost**, holdback withheld / released, clawbacks, receivables netted, net, payout account (Connect / bank, status), state `draft → approved → processing → paid \| failed \| held`; **Prepare** (period), **Approve** (step-up; two-person over threshold, §9), **Hold** / **Release** (reason, provider-visible), statement preview exactly as the provider will see it; **every provider is paid the same way, Sample Agency included**; self-hosted (`statements_only`): `informational` |
| `/billing/provider-usage-invoices` | `platform.billing.read` (issue, mark paid: `platform.billing.adjust`; write off: two-person) | at-cost **Ever One usage invoices** (`CMU-`, net 15) for providers whose balance stayed negative 60 days (typically direct-only providers) or at exit — cost recovery, not buyer commerce |
| `/billing/usage-charges` | `platform.billing.read` | Ever One usage passed through at cost per provider and instance (kinds `machine`, `storage`, `egress`, `inference` — only Ever One's signed `CostStatement` lines are booked; `ai_credits` is not a kind) with the `CostStatement` reference; netted in payout statements |

### 4.7 Website content — not in Ever Ops (note) · catalogue translations, media, legal versions

Ever Ops admin has **no site content routes** (case studies, testimonials, logos, jobs, applications,
packages, team stats, footer products, navigation, redirects, the site media library and the site
translation matrix). That content belongs to each agency's own site and CMS, and its editors are the
agency's people, not Ever Ops staff. What remains here, for Ever Ops entities only:

| Route | Scope | Purpose |
|---|---|---|
| `/catalog/translations` | `platform.catalog.write` | translation status matrix for catalogue entities (people, agents, teams, providers, categories, technologies) × 13 locales (§5.5; behind `catalog.translations`, off by default — English-first); bulk "machine-translate missing" per locale; providers do the same for their own entities in the portal |
| `/catalog/media` | `platform.catalog.write` | catalogue media library across providers (§5.6): avatars, photos, team art, provider logos, technology icons |
| `/legal` | `platform.legal.publish` | Ever Ops legal versions (§6.14) — operations terms only (purchase, payment, refund and fee terms are Ever Now's): platform terms, customer terms, DPA, subprocessors, provider agreement, trial terms (approval, scope, scheduling; the $9 fee itself is charged under Ever Now's terms), operated-agents addendum (`operated_agents_addendum`, covering automated agents too), the gate waivers (`gate_waiver_provider_decides`, `gate_waiver_no_gate`) and the no-gate production-deploy consent (`deploy_consent`); the Apache-2.0 licence of the code is not a legal version here |

### 4.8 Catalogue sync ("List on Ever Now", Ever Works) and listing feeds

| Route | Scope | Purpose |
|---|---|---|
| `/sync` | any grant (read), `platform.sync.run` (actions) | per provider × entity (agents, humans, **teams**) × channel (`ever`, `everworks`): external id/slug, **Ever Now link** (one account + handle per listed profile in the provider's seller workspace, status and last error), last pushed revision vs current published revision, last price-mirror pull, status `in_sync / pending / error / disabled`, last attempt, last error (provider message), attempts. "List on Ever Now" pushes carry the account + handle, kind, badges (Operated / Automated / Team / Human), the member list (teams), the link back to the Ever Ops agent/team, the payout destination and — only when the provider proposed them — price, block discounts, billing mode, member rates and availability; Ever Now's console stays the master and Ever Ops mirrors the result back (`listing.updated`, nightly pull). **Sample Agency's catalogue reaches Ever Now only this way**. Filters: provider, status, channel, kind. Actions: **Push now** (enqueue `ever_now.listing_push` / `catalog.sync_everworks` for that entity), **Pull prices** (`ever_now.listing_pull`), **Retry all errors**, **View payload** (JSON of what we send, diff vs last pushed), disable sync per entity × channel (reason) |
| `/sync/ever-now-links` | any grant (read), `platform.sync.run` (retry, rotate key) | every Ever Now link: provider, seller workspace (hosted, or a self-hosted instance's own), profile, handle, kind, badges, payee (`ever_ops` / `workspace_owner`), status, webhook registered, last push, last price mirror, last error; **Retry** creation, **Rotate workspace key** (step-up); an account is never deleted (paused or closed) |
| `/sync/feeds` | any grant | listing feeds per provider that integrates directly (api-spec §4.4; empty for Sample Agency): current ETag, last change, fetches/day and 304 ratio per site origin, provider webhook deliveries (`catalog.changed`) with failures |
| `/sync/inbound` | `platform.sync.run` | inbound webhooks (Ever Now's event names: `time.slot_won` (`sale_type`) / `time.slot_started` / `time.slot_ended` / `time.slot_cancelled` / `feedback.revealed` / `trial.applied` / `trial.approved` / `trial.declined` / `trial.expired` / `money.refund_started` / `money.refund_settled` / `money.refund_failed` / `escrow.disputed` / `escrow.resolved` / `payout.paid` / `listing.updated`, Ever Works enable/disable/rename/instructions, Stripe Connect, tools) and Ever One machine events: received, source, type, provider, signature valid, processed state, resulting engagement/instance, error; **Replay** (idempotent) |

### 4.9 Audit

| Route | Scope | Purpose |
|---|---|---|
| `/audit` | `platform.audit.read` | staff audit browser: time range, actor, scope, action, target type/id, provider, outcome (`allowed / denied`), request id. Row → detail with **before/after diff** (JSON diff viewer, secrets shown as `«redacted»`), reason, IP, user agent, session id, origin. Export CSV (≤ 100,000 rows). Saved filters. A **Customer audit** tab searches `audit_events` across orgs; a **Provider audit** tab searches provider-visible events across providers |

### 4.10 Operators (cross-provider view)

Operators are provider staff, certified and assigned by their provider in the portal (§4A.3). Staff see
all of them for capacity and incident response.

| Route | Scope | Purpose |
|---|---|---|
| `/operators` | any grant (read), `platform.operators.manage` | table: operator (person + provider), certified agents count, active instances, teams led, load ratio vs target (Engineer/Senior 4–8, Lead ≤ 3; architecture §6), review latency p50 (from console data), availability (timezone, business hours, on leave), status |
| `/operators/:id` | `platform.operators.manage` | **Certifications** (read; **override** certify/decertify only in an incident or on the provider's written request — reason, audited to the provider), **Assignments**: instances and engagements, **incident reassign** (to certified operators of the same provider only), **Capacity** and **Slots** (read: the operator's slot calendar and bookings, which set when operated agents and teams start), **History** |

### 4.11 Reports

All `platform.reports.read`; every report has a date range, grouping (incl. **provider**), a table +
chart, CSV export, and a "definitions" panel. Data comes from rollup tables refreshed hourly by the
worker (`reports.rollup`).

| Route | Report | Definition |
|---|---|---|
| `/reports/margin` | Margin per operated agent-hour | Ever Now payout received per billable hour (at the price paid, after Ever Now's fees) − (LLM spend + machine cost + operator share) per billable hour; by provider, tier, agent, release, customer, week; operator share = the provider's loaded operator cost ÷ instances supervised; machine and LLM cost from Ever One's cost and usage reports |
| `/reports/tokens` | Tokens per working hour | tokens (input fresh / cache read / cache write / output) and model spend per working hour, by provider, agent release and model route; budget breaches count (hourly token budget, `metering-billing-spec.md`) |
| `/reports/trials` | Trial conversion | funnel applied → approved → **verification fee paid on Ever Now** → scheduled (next free operator slot) → started → delivered → block bought on Ever Now within 30 days; median days per step incl. wait for a slot; by provider, path (Ever Now / direct), source site and agent |
| `/reports/receivables` | Provider receivables | Ever One usage at cost not yet netted, clawback remainders and `CMU-` usage invoices, aged 0–30 / 31–60 / 61–90 / 90+ by provider |
| `/reports/operators` | Operator load | instances per operator, review latency, SLA breaches by tier, per provider |
| `/reports/providers` | Providers | per provider: Ever Now payouts received, hours (agent, team, human), customers, engagements, trials and trial fees passed through, Ever One usage at cost, payouts, holdback, moderation turnaround, SLA breaches |
| `/reports/teams` | Teams | per team and **billing mode**: engagements, team-hours reported vs summed member minutes (evidence ratio, `team_rate`), member-hours reported per member (`per_member`), operated vs automated member minutes, utilisation of concurrency, wait for the next free slot, member replacements |

### 4.12 Settings, flags, staff

| Route | Scope | Purpose |
|---|---|---|
| `/settings/tiers` | `platform.settings.write` | platform tiers (`engineer`, `senior`, `lead` — specialists sit at a tier): label, trial eligible (every tier), default token budget per hour (internal), operator ratio target, default machine size. **Prices live in Ever Now** (each provider's listings; Sample Agency's listing values: agents Engineer $19, Senior $29, Lead $39 per operated agent-hour (specialists at their tier, default Senior $29); humans Engineer $29, Senior $39, Lead $49 (three tiers, no Junior/Middle), Design $49, PM $39, QA $19); this page shows the mirrored prices read-only per provider with their read time |
| `/settings/slas` | `platform.settings.write` | default SLA rows per tier (onboarding §7: chat ack, operator review window, operator response), default business-hours timezone, holiday calendar; providers may tighten (never loosen) them for their own catalogue |
| `/settings/moderation` | `platform.settings.write` | what needs moderation (first publication, title change, team composition change, a switch to Automated — **prices are never moderated in Ever Ops**, they are Ever Now's), auto-approve for `kind = internal` providers, turnaround target |
| `/settings/general` | `platform.settings.write` | default retention days (30; each customer chooses 7–180 per engagement), billing increment (read-only, from config: 6 minutes, nearest, per instance per day), required legal documents per flow (signup, activation, trial, provider onboarding, gate waivers, no-gate deploy consent), free-mail domain list, weekly-cap week start (Monday), **applicant-PII anonymisation** (in place, 12 months after an application closes or on request; applies to provider applications here — an agency's job applicants are anonymised by the same rule in its own CMS), slot booking horizon, approval expiry (24 h for gated actions, 7 days for plans — the one state machine), human time-log auto-approval (72 h), payout cadence and holdback — **one config for every provider, Sample Agency included, staff-editable with an audit row** (default monthly on the 15th, holdback 10 % for 60 days). Prices, block sizes, discounts, the trial slot's $9 fee, refund windows and fees are Ever Now's and have no setting here; forms use honeypot + rate limits + e-mail verification, no captcha |
| `/settings/flags` | `platform.flags.write` | feature flags: key (`area.name`), description, owner, type (boolean), per-env value (dev/stage/prod), rules (org allowlist, **provider allowlist**, percentage by stable hash of org id), expiry date (warn when past); changes audited; prod changes need step-up. Known flags: `auth.magic_link`, `auth.staff_magic_link`, `connector.jira`, `connector.github_issues`, `trial.self_serve`, `portal.api_keys`, `providers.external_onboarding` (**on** in every environment; kept as a kill switch), `engagements.self_serve_hire`, `embed.enabled`, `ever_now.link` (on a self-hosted instance only with its own seller-workspace credentials), `payouts.stripe_connect`, `everworks.door`, `gauzy.sync` (the self-host-relevant flags of api-spec §0.7) |
| `/staff` | `platform.scope.grant` | staff accounts: name, e-mail, identity linked, factor status, grants, last sign-in, sessions, provider memberships (if any, §1.3); **Invite staff** (e-mail, preset or scopes, reason); **Grant / Revoke** scope (reason; self-grant of `platform.scope.grant` impossible; `platform.scope.grant` to others = two-person); **Reset factor** (forces re-enrolment; kills sessions; step-up) |
| `/staff/:id` | `platform.scope.grant` | detail with grant history |

### 4.13 System: jobs, realtime, import

| Route | Scope | Purpose |
|---|---|---|
| `/system/jobs` | `platform.queue.manage` (read: any of `platform.queue.manage`, `platform.billing.read`) | worker queue dashboard over the Postgres `ops_job` table: counts by kind × state (`due`, `running`, `completed` last 24 h, `parked`), oldest due age, throughput/min, outbox lag (oldest undispatched outbox row), jobs waiting on Ever One, SSE hub connections. Table of jobs: id, kind, provider, state, attempts, last error (truncated), due at, claimed by, created by (effect source). Filters: kind, provider, state, age |
| `/system/jobs/:id` | `platform.queue.manage` | payload (secrets redacted), attempt history with errors, related target links; actions: **Retry now** (parked → due), **Reschedule** (new due time), **Cancel** (due → cancelled; never deletes; money kinds `ledger.apply`, `billing.*` (incl. `billing.day_close`, which sends the usage reports), `payouts.run`, `payout.transfer`, `receivables.provider_statement` require step-up + reason) |
| `/import` | `platform.import.run` | legacy catalogue import runs per provider (§7.2) |
| `/import/:run` | `platform.import.run` | run detail + **parity report** (§7.3) |

### 4.14 Reserved

`/console/*` — operator console for staff incident access (separate spec; providers' operators use
`ops-app.ever.co/console`; staff use `ops-admin.ever.co/console` with `platform.console.operate`).
`/[...notfound]` — real 404.

### 4.15 Providers (onboarding, profile, suspension)

| Route | Scope | Purpose |
|---|---|---|
| `/providers` | `platform.providers.read` | table: provider, kind (agency/internal), **integrates via** (Ever Now only / direct / both), self-hosted (an instance that lists on Ever Now through its own credentials; informational), status (`applied → onboarding → active ⇄ suspended → offboarded`), owner, members, catalogue counts (agents/humans/teams, published/pending), live engagements, customers, Ever Now payouts received 30 days, Ever Now seller workspace and links (active/error), payout account status, agreement version accepted, moderation queue. Filters: status, kind |
| `/providers/applications` | `platform.providers.write` | provider applications — **their own table `provider_applications`** (not a lead or a provider row; anonymised after 12 months) — (public form `POST /v1/public/provider-applications`, **open by default**; the flag is a kill switch only): agency, website, contact, team size, what they want to list (agents / humans / teams), how they integrate (Ever Now only / direct / both); **Invite to onboard** (creates the provider in `onboarding` and the owner invitation) / **Decline** (reason). Target turnaround 2 business days |
| `/providers/new` | `platform.providers.write` | manual creation (slug, display name, legal name, country, website, kind, owner e-mail) |
| `/providers/:slug` | `platform.providers.read` / `.write` | tabs: **Profile** (§6.16; edit on the provider's request), **Members** (roles, factor status; **Reset factor** on the owner's request), **Onboarding checklist** (agreement accepted, payout account verified (every provider, Sample Agency included), ≥ 1 certified operator **or** only automated agents with the acceptance recorded, ≥ 1 approved catalogue entry, and by integration: site origins registered + test hand-off received (direct) or the Ever Now seller workspace linked and the first listing pushed (Ever Now)) → **Activate** (step-up), **Catalogue** (links filtered to this provider; moderation queue), **Engagements** and **Customers**, **Leads & trials** (desk health: trial approvals waiting, SLA breaches, operator slots free in the next 14 days), **Payouts** (payout statements, holds), **Usage invoices** (`CMU-` at-cost Ever One usage invoices, if any), **Integrations** (Gauzy for direct engagements, the Ever Now seller workspace and per-profile links, Ever Works publisher id — status only), **API keys** (prefix, scopes, last used — revoke on request), **Suspension** (`platform.providers.write`, step-up: provider-visible reason + internal note; choose whether running engagements continue under staff control or move to `paused`; **Reinstate**; **Offboard** — two-person, only after every engagement ended and the final payout settled; nothing deleted), **Audit**, **History** |

### 4.16 Moderation

| Route | Scope | Purpose |
|---|---|---|
| `/moderation` | `platform.catalog.moderate` | queue of catalogue entries (agents, humans, teams, provider profiles) in `pending`: provider, kind, what changed (first publication or first "List on Ever Now", title, team composition, a switch to **Automated**), age vs turnaround target (prices, discounts and billing modes are not moderated here — they are Ever Now's); side-by-side diff with the last approved revision per locale, the public preview (feed preview token) and the composition check for teams; actions **Approve**, **Request changes** (note to the provider, shown in its portal), **Hide** (reason). Bulk approve for `kind = internal` post-hoc review lists |

### 4.17 Incidents

| Route | Scope | Purpose |
|---|---|---|
| `/incidents` | any grant (read), `platform.incidents.manage` | incidents: code, scope (`fleet / backend / region / machine / instance / inference_vendor / agency`), affected providers and customers, started/ended, billable flag, cause, status; **Declare** (scope, providers, billable, cause, customer-facing status text) → status banner in the customer app, provider webhook `incident.declared`, needs-a-look items; **Update** / **Close** (triggers re-rollup of affected billing days and adjustment usage reports to Ever Now; non-billable windows excluded from billable minutes per the billing spec) |
| `/incidents/:id` | `platform.incidents.manage` | timeline, affected instances (live state), minute credits issued (`staff_credit` pools, `borne_by = platform` for Ever One incidents), post-mortem link |

### 4.18 Legal versions

`/legal` (§4.7, §6.14): Ever Ops's own documents. The agency's site legal pages (sample-agency.example.com terms,
privacy, cookies) are the agency's.

---

## 4A. Provider portal (`ops-app.ever.co/provider/*`)

What a provider's own people see and do. A **role-scoped area of the `ops-app.ever.co` app**: same session as the customer area and the console, entered through the area switcher, gated by
a provider membership and a presented TOTP. It reuses the staff admin's editing components
(the `admin-views` route group — a route group, not a package: `EntityEditor`, `MediaPicker`, `RevisionDiff`, `LocaleSwitcher`, `DataTable`…)
and the editing model of §5, against `/v1/provider/{provider}/*` (api-spec §5A). A user with several
providers picks one (`/provider/:slug/…`; `/provider` redirects to the last used).

### 4A.1 Roles, scopes and sign-in

- Roles (`provider_members.role`, several per person allowed): `provider_owner`, `provider_admin`,
  `operator`, `provider_billing` → `provider.*` scopes by the fixed table of api-spec §1.3.2. The portal's
  `provider-authority.ts` mirrors it; disabled controls show a one-sentence `Reason`.
- Second factor: TOTP enrolled and presented on the session (`/provider/2fa`, same Ever Now `totp.rs` flow as
  staff §2.1 step 3) is **required for the `provider_owner`, `provider_admin` and `provider_billing` roles** (and for
  every Ever Ops staff member); for members whose only role is `operator` it follows the **provider's policy**
  (`providers.operator_totp = required | optional`, default `required`); provider window 12 h; step-up 5 min for the
  dangerous actions of §4A.7 (an operator without TOTP re-signs in instead). A magic-link session never satisfies it.
- Members & invitations (`/provider/:slug/members`, `provider.members.manage`): invite by e-mail with
  roles; remove (row kept); owners only by owners; at least one owner.

### 4A.2 Catalogue (its humans, agents, teams)

| Route | Scope | Purpose |
|---|---|---|
| `/provider/:slug` | any role | provider desk: its leads and **trial applications waiting for approval** (SLA clock), trials and hires booked in the next 7 days (slot calendar), buyer approvals its automated agents are waiting on, human time logs disputed, moderation results ("2 changes requested"), engagements needing attention, operators' load and free slots, payout statement status, "List on Ever Now" and price-mirror errors, release evals failing |
| `/provider/:slug/catalog/agents[/:agent]` | read: any role; write: `provider.catalog.write`; publish: `provider.catalog.publish` | the agent editor of §4.2 for its own agents: Profile, Avatar, Releases (approve, set default, deprecate, kill switch — `provider.releases.manage`), Pricing (read-only Ever Now mirror with **Edit in Ever Now** and **List on Ever Now**), **Mode** (see below), Operators (certify — `provider.operators.manage`), Moderation (read: state and staff notes), Publication (per channel, subject to moderation; the Ever Now channel is **List on Ever Now**, below, and shows the link's status), Teams, Instances, History |
| `/provider/:slug/catalog/agents/:agent` → **Mode** | `provider.catalog.write` (owner or admin; step-up) | the per-agent **managed toggle**, labelled **Operated** / **Automated**. Switching to **Automated** opens a dialog that states the consequences and needs an explicit checkbox: "No operator reviews this agent's work. Actions that can't be undone — deploy, delete, spend, messages to outsiders — follow the buyer's gate mode: by default they wait for the buyer's approval; production deploys always need the buyer's explicit approval. Buyers see the **Automated** badge everywhere. Your agency stays responsible for what the agent does." Switching to **Operated** asks for a certified default operator. Running instances keep their mode until their engagement renews; the change goes to moderation |
| `/provider/:slug/catalog/humans[/:person]` | as above | its people: Profile, Rates (read-only mirror), Links (Upwork link and the Ever Now human profile; "List on Ever Now" for a human is on by default, `sold_alone_in_ops = true`), Links, Teams, Publication, History |
| `/provider/:slug/catalog/teams[/:team]` | as above | **team CRUD**: Profile, Members (editor: add a human or an agent of this provider, role, instances, **Operated / Automated per agent** (same consequences dialog as above), **operator** per operated agent (any certified operator — one human may drive many agents), mirrored **member rate** (used when billed per member), hours share, team-only; replacing a member on a live team proposes a `team.member_change` to each affected customer and pushes the new member list to Ever Now), **Pricing** (read-only mirror of the Ever Now listing — billing mode: **"Billed per member"** — "You pay each member's own hourly rate, only for the minutes that member actually works. Idle members cost nothing." — or **"Billed as a team"** — "One team rate per hour. An hour counts whenever at least one team member is working." — with a live preview of the badge and sentence as buyers see them; team rate any value, **no floor**; set in Ever Now or proposed in **List on Ever Now**), concurrency (default 1, may be raised), Check (composition guard), Moderation, **Publication** (provider site feed, Ever Now Team profile with its own account through List on Ever Now, Ever Works entry), Engagements, History |
| `/provider/:slug/catalog/prices` | any role | **read-only** mirror of every Ever Now listing of this provider: price, block discounts, billing mode and member rates (teams), trial slot, with the read time and **Edit in Ever Now** (seller console); **Pull now** refreshes the mirror (`provider.catalog.write`) |
| `/provider/:slug/ever-now` | `provider.catalog.publish` (workspace link and key rotation: `provider_owner`) | **"List on Ever Now"** wizard (api-spec §5A.2a): **1** link the provider's Ever Now **seller workspace** (API key → OpenBao, never shown again; self-hosted: the instance's own credentials, payee = the workspace owner) → **2** pick a profile (agent, team, or a human sold alone) → **3** account + handle (= slug, shared namespace), kind, badges (Operated / Automated / Team / Human, set automatically), member list (teams), link back to the Ever Ops profile, payout destination → **4** optional **commercial proposal on the provider's behalf**: price, block discounts, billing mode + team and member rates (teams, no floor), trial slot (≤ 4 h, the $9 fee), availability from the slot calendar → **5** review (diff vs the live listing) → **Push** (job `ever_now.listing_push`, step-up when a proposal is included) → status `requested → creating → active` or `error` with **Retry**. After the push Ever Now's console is the master; Ever Ops mirrors prices back (`listing.updated`, nightly pull) and keeps pushing operational facts (availability, next free slot, concurrency, badges) on every change |
| `/provider/:slug/catalog/availability` | `provider.catalog.write` | availability rules, capacity, pause per agent/human/team; derived from the operator and lead **slot calendars** (§4A.3) and pushed to Ever Now as availability and next slot |
| `/provider/:slug/catalog/translations`, `/media` | `provider.catalog.write` | its translation matrix and media library (§5.5, §5.6) |
| `/provider/:slug/site` | `provider.settings.write` | **hidden for providers with `integrates_via = ever_now_only` (Sample Agency)** — they see "Your site links to Ever Now; manage your Ever Now profiles under List on Ever Now". For providers that integrate directly (hosted or self-hosted Ever Ops): **listing integration** for its own website: feed URL and sample (`/v1/public/providers/:slug/catalog`), registered site origins, hand-off key (rotate, step-up), signed-link builder ("Try with Ever Ops" / "Hire with Ever Ops" for an agent or team), embed snippet for listed profiles (it points at Ever Now's public embed API — prices and live availability come from Ever Now, never from Ever Ops — with live preview), outbound webhook endpoints (`catalog.changed`, `lead.created`, …) with delivery log, preview-token settings (its preview pane frames its own site) |

### 4A.3 Releases, operators, console

| Route | Scope | Purpose |
|---|---|---|
| `/provider/:slug/releases` | `provider.releases.manage` | releases across its agents: registered by repo CI (`ops_prov_` key) or uploaded; eval runs; approve / set default / deprecate / kill |
| `/provider/:slug/operators[/:person]` | read: any; write: `provider.operators.manage` | its operators: certifications (certify with evidence: eval run id, supervised engagement id; decertify — with live assignments: reassign first or "keep until reassigned"), assignments (reassign to its certified operators), capacity (max instances, leave calendar, timezone, business hours = SLA basis), load |
| `/provider/:slug/slots` | own slots: `provider.console.operate`; anyone's: `provider.operators.manage` | **slot calendar** of its operators and leads (console spec §8.4): open / blocked slots, bookings of trials and hires (`held → confirmed → started`), reschedule with a reason (the customer is notified); operated agents and teams start at the next free slot, automated agents at once; every change re-pushes availability and next slot to Ever Now |
| `/console` (link) | `provider.console.operate` | the operator console (separate spec) for its customers' instances and team views |

### 4A.4 Engagements, leads, trials (its customers)

| Route | Scope | Purpose |
|---|---|---|
| `/provider/:slug/leads` | `provider.engagements.write` | its leads (agency-site hand-offs and trial leads, Ever Now buyers, Ever Works enablements, Ever Ops direct leads assigned to it): status, owner, notes, **Create engagement**, **Send plan**; **Add a trial request** (`POST /leads/manual`) for Ever Now-only providers whose listing has no trial slot |
| `/provider/:slug/trials` | `provider.engagements.write` | **trial-approval queue**: applications (Ever Now path: from `trial.applied`, every tier and teams; direct path: the provider's own door) with company, description, repo URLs, risk flags and the proposed start (next free operator slot); **Approve** (scope, agent, certified operator for operated agents, max minutes ≤ 240) — Ever Now path: the decision is relayed to Ever Now (or taken in Ever Now's console), which charges the buyer the $9 non-refundable verification fee for the provider and sends `time.slot_won` with `sale_type = trial` (a decline, `trial.declined`, is never charged); direct path: grant at once, no money in Ever Ops — / **Reject** (customer-visible reason); tabs Waiting · Approved, fee unpaid · Scheduled · Started · Rejected. Provisioning is timed to the booked slot and starts only after the grant; the trial is valid 30 days from the scheduled start |
| `/provider/:slug/time` | `provider.console.operate` (own) / `provider.engagements.write` (all) | **human time logs**: a timer and a manual entry per engagement (human engagements, per-member teams' humans, extra human hours), list by week with buyer approval status (Pending · Approved · Disputed · Billed); disputes with the buyer's reason and a reply box |
| `/provider/:slug/engagements[/:id]` | read: `provider.engagements.read`; write: `provider.engagements.write` | its engagements with each customer (provider DTO; Ever Ops holds no buyer payment data): Overview (channel, booked start, retention days), Team (team engagements: members, readiness, kickoff brief — written in the console), Hours & balance (agent, team-hour and human; mirrored Ever Now purchases), Usage reports (sent to Ever Now, ack state), **Gate** (the customer's gate mode, waiver version and date, deploy consent — read-only; **Propose trusted kinds** for `provider_decides` (agent-repo §3.5 classes R / G only — never `deploy.*` or `pr.merge`), which the customer must accept), Approvals (read), Diary (read), Daily reports, **Send plan**, **Propose caps**, **Team assignment**, **Request end** (Ever Ops staff end it) |

### 4A.5 Payouts and reports

| Route | Scope | Purpose |
|---|---|---|
| `/provider/:slug/payouts[/:id]` | `provider.payouts.read` | balance (payable now, holdback, receivable, next payout date per the configured cadence — default the 15th, monthly), **payout statements** (api-spec §5A.6): opening payable, gross value at the price paid by channel (Ever Now payouts that Ever Now paid to Ever Ops for its profiles; Ever Works settlements), Ever Now's 10 % seller fee as a pass-through line, **trial verification fees in full** ($9 per paid trial, no platform fees), **Ever One usage at cost** per instance, holdback, clawbacks, receivables netted, net; sections per Ever Now order, trials, direct engagements (hours only), engagement / team (**per member** for "Billed per member" teams) / agent / human; PDF and CSV; what each channel paid (`/statements`); a self-hosted instance whose workspace owner Ever Now pays directly sees `informational` statements |
| `/provider/:slug/usage-invoices[/:id]` | `provider.payouts.read` | at-cost **Ever One usage invoices** (`CMU-`, net 15) — only when its balance stayed negative 60 days (typically a direct-only provider) or at exit; cost recovery, not buyer commerce |
| `/provider/:slug/payout-account` | `provider.payouts.manage` | Stripe Connect Express onboarding link (step-up) or bank details (write-only); status (`pending / verified / restricted`) and what is missing |
| `/provider/:slug/reports` | `provider.payouts.read` / `provider.engagements.read` | its margin (its operator cost rates, its share of machine/inference cost as passed through), hours by agent/team, trial conversion by door and source site, operator load |

### 4A.6 Settings and audit

`/provider/:slug/settings` (`provider.settings.write`): display name, tagline/about (English; other locales behind `catalog.translations`), logo
light/dark, website URL, support and billing e-mails, SLA tightening, API keys (`ops_prov_`, scopes ⊆ api-spec
§1.3 rules, raw key once), agreement (version accepted; material updates block the portal until the
owner accepts). `/provider/:slug/audit` (`provider.audit.read`): its audit trail including every Ever Ops
staff action on its objects (moderation, overrides, incident actions, support views of its customers).

### 4A.7 Dangerous actions (provider portal)

Step-up (TOTP ≤ 5 min) for: release kill switch, a "List on Ever Now" push that carries a commercial
proposal (price, discounts, billing mode, member rates, trial slot), hand-off key rotation, payout account
change, decertifying an operator with live assignments, removing a member, replacing a member of a live
team, **switching an agent or team member to Automated** (with the consequences checkbox), proposing
trusted kinds for `provider_decides`, linking or rotating the Ever Now seller-workspace key. No two-person
rule inside a provider.

---

## 5. Editing model for catalogue entities (staff admin and provider portal)

Applies to people, agents, teams, provider profiles, platform facets and Ever Ops legal versions, in both
the staff admin and the provider portal (§4A). *(Website content entities follow the agency's own CMS.)* On top of publication, catalogue entities have **moderation**: a
provider's publish of a first version or a material change sets `moderation = pending` and becomes
visible outside the provider only when Ever Ops staff approve (§4.16; internal providers auto-approved,
`/settings/moderation`).

### 5.1 Revisions and states

- Each editable entity row has `id`, `slug?`, `published_rev?`, `draft_rev?`, `publish_at?`,
  `unpublished_at?`, `legacy_id?`, `legacy_hidden` (bool), `needs_fixes` (bool), timestamps. Every
  save writes an immutable `entity_revisions(entity_type, entity_id, rev, data jsonb, i18n jsonb,
  author, created_at, note)` row.
- Derived **state**: `draft` (never published) · `published` · `changes_pending` (draft newer than
  published) · `scheduled` (`publish_at` set) · `unpublished`; shown with the **moderation** chip
  (`pending` / `approved` / `changes requested` / `hidden`).
- Actions: **Save draft** (write scope) · **Publish now** / **Schedule** (date-time picker in the
  editor's timezone, stored UTC, ≥ 5 min ahead) / **Cancel schedule** / **Unpublish** (publish scope)
  · **Discard draft** · **Revert to revision N** (creates a new draft from N) · **Compare** any two
  revisions (field-level diff, per locale). Nothing is ever hard-deleted: "Archive" = unpublish +
  hide from default lists (filter "Archived" shows them).
- Concurrency: saves send `If-Match: <draft_rev or published_rev>`; `409 stale` → diff dialog.
- **Scheduled publish:** the worker job `catalog.publish_scheduled` runs at `publish_at` (due-dated
  job, no cron library — Ever Now rule) and performs the same transaction as Publish now.

### 5.2 Publish pipeline (target: visible on the provider's site ≤ 60 s)

Publish transaction (after moderation approval where required): set `published_rev`, clear
`draft_rev`/`publish_at`, write audit, emit outbox event `catalog.published {provider, entity_type, id,
locales}`. Worker: bumps the provider's **listing-feed ETag** (api-spec §4.4) and delivers the provider
webhook `catalog.changed {kinds, slugs[]}` so a **directly integrating** agency's site revalidates its own
pages (e.g. `/agents`, `/agents/<slug>`, featured strip, teams pages, `llms.txt`); **for Sample Agency
(`integrates_via = ever_now_only`) only the Ever Now sync matters** — sample-agency.example.com re-renders from Ever
Now's embed API, not from this feed; enqueues `ever_now.listing_push` ("List on Ever Now",
operational facts only unless the provider included a commercial proposal) / `catalog.sync_everworks` for the
published channels. The editor shows "Publishing… → Live in the feed
(8 s) · site notified" via SSE (`provider:{p}:catalog` in the portal, `staff:moderation` in admin), or
the job error. Whether the agency site actually re-rendered is the site's responsibility (its own cache).

### 5.3 Preview on the provider's site

**Preview** button → `POST /v1/provider/{p}/catalog/preview-tokens` (portal) or the staff equivalent
`{entity_type, slug, rev, locale}` → `{token, feed_url}`. Token = HMAC-SHA256 over
`{entity_type, id, rev, locale, provider, exp}` with `EVER_OPS_PREVIEW_KEY`, TTL 30 min. A directly integrating site
that implements preview opens e.g. `https://agency.example/de/agents/<slug>?preview=<token>` (sample-agency.example.com
does not: it integrates with Ever Now only; Sample Agency previews in the portal's built-in card preview), fetches that
revision from `GET /v1/public/providers/{slug}/catalog/{kind}/{entity_slug}?preview=<token>` (`no-store`), renders it
only for that entity (everything else stays published), sets `X-Robots-Tag: noindex`, `Cache-Control: no-store`, and
shows a fixed "Preview — draft revision 14, not published" banner. Opens in a new tab or in the right-side preview pane
(iframe; CSP `frame-src` = the provider's registered site origins, §2.5; the site allows framing **only** for preview
responses via `frame-ancestors https://ops-app.ever.co https://ops-admin.ever.co`). Sites without preview get the
built-in Ever Ops card preview (the same `AgentCard` / `TeamCard` the feed serves).

### 5.4 Validation principle (zero loss)

- Fields marked **L** in §6 can also come from an import (data-model §10); **N** marks rules for fields that
  exist only here.
- Rows imported from a provider's CMS (`legacy_id` set) that violate
  an **N** rule are imported anyway with `needs_fixes = true`; **N** violations on them are warnings
  (publishable), on new rows they are errors. **L** violations are errors for everyone.
- Server is authoritative: `422` with `errors[{field, locale?, code, message}]`; the form mirrors the
  rules client-side from a shared JSON schema per entity (`packages/contracts/catalog/*.schema.json`,
  generated from the Rust types).

### 5.5 Entity i18n (13 locales — gated: `catalog.translations`, off by default; English-first)

- Each entity type declares which fields are **localized** (e.g. a person's
  `name` is, a team's `slug` is not). Non-localized fields are edited once.
- Editor **locale switcher**: 13 locales with a status dot each (English is the source); RTL locales
  render inputs with `dir="rtl"`. A side column shows the English value of each field for reference.
- Per entity × locale **translation status**: `missing` · `machine` (filled by the model gateway,
  unreviewed) · `draft` · `reviewed` · `outdated` (English source hash changed after the translation
  was saved; computed per field and rolled up).
- Actions per locale: **Copy from English**, **Machine-translate missing fields** (worker job via the
  Ever One inference gateway under an Ever Ops platform budget; marks `machine` and adds the locale to
  `machine_translated`), **Mark reviewed**, **Hide locale** (removes it from
  `published_locales`; the feed then serves English for the whole entity in that locale).
- **Fallback rule** (listing feed): a missing localized field falls back to English per field
  (`fallback_fields` in the response); a hidden locale falls back entirely; English must be complete to
  publish.
- Publishing publishes all locales of the revision together.
- `/catalog/translations` (staff) and `/provider/:slug/catalog/translations` (portal): matrix entity type
  × locale with counts per status, filter to a list of entities, bulk "machine-translate missing" per
  locale (`platform.catalog.write` / `provider.catalog.write`).

### 5.6 Media handling

- Upload via the admin or portal server → API `POST /v1/provider/{p}/media` (portal) or the staff
  equivalent (multipart, streamed to MinIO under `providers/<slug>/…`; the API sniffs content, never
  trusts the extension; SHA-256 dedupe returns the existing asset of the same provider).
- Limits: raster images (PNG, JPEG, WebP, AVIF) ≤ **10 MB**, ≤ 8,000 px per side; SVG ≤ **512 KB**,
  sanitized with an allowlist (no `script`, `foreignObject`, event attributes, external `href`), allowed
  only for provider logos and technology icons; no PDFs (résumés belong to the site's careers flow); no video.
- Variants: worker `media.variants` produces widths 64/128/256/512/1024/1600/2048 (never upscaled) in
  AVIF + WebP + original format; the public site builds `srcset` from the variant list. Original kept.
- **Light/dark pairs:** an asset may link a `dark_media_id` (data model); provider logos, agent
  avatars and team art **require** a dark variant or the explicit "same in dark mode" checkbox
  (`same_in_dark`).
- Metadata: alt text per locale (English required; decorative checkbox otherwise), focal point (for
  crops), dominant colour (computed), credit/licence note, `legacy_path` for imported files (the agency
  site may keep serving its own copy at that path).
- `/catalog/media` (staff) and `/provider/:slug/catalog/media` (portal): grid/table, filters (provider,
  type, used/unused, missing alt, missing dark), usage list ("used by: agent jolt-crane, team
  jigsaw-squad"), replace file (keeps id and references; new variants), archive (only if unused). Assets are
  never deleted from MinIO by the UI.

---

## 6. Entity forms and rules

Legend: **L** = required/limit inherited from the legacy Strapi schema, **N** = new rule, *(loc)* =
localized field.

### 6.1 Agent profile (`agent_profiles`; `agent.toml`)

| Field | Rule |
|---|---|
| provider | **N** required, fixed after creation (moving an agent between providers is out of scope) |
| slug | **N** required, `^[a-z0-9]+(-[a-z0-9]+)*$`, 3–60, globally unique (shared with Ever Now handles); changing a published slug emits `catalog.slug_changed` (the agency site creates its redirect) and renames the Ever Now handle through sync |
| name | **N** required, 2 words recommended, ≤ 60, unique |
| title *(loc)* | **L** (as `employee.description`) required, ≤ 255; **N** must start with "Virtual" in English |
| tech list *(loc)* | **L** (as `otherDescription`) ≤ 255 |
| short bio *(loc)* | **N** required in English, ≤ 240 |
| good at *(loc)* | **N** exactly 3 bullets, each ≤ 80 |
| tier | **N** required, from Settings tiers |
| price, block discounts, min block | read-only mirror of the Ever Now listing (`ever_now_price_mirror`); proposed through List on Ever Now, edited in Ever Now |
| trial eligible / trial hours | **N** Ever Ops facts: eligible on **every tier**; `trial_minutes` integer 0–240, pushed as the Ever Now trial slot's size |
| avatar light + dark | **N** required to publish |
| operators (certified) | **N** ≥ 1 certified operator to publish an **Operated** agent; none for an Automated one |
| public + GitHub URL | **N** URL only when `public = true`, must match `https://github.com/<provider github_org>/agent-<slug>` (Sample Agency: `ever-works`) |
| mode | **N** `managed` (UI: **Operated**) default; `false` (UI: **Automated**) needs the provider's recorded acceptance and drops the operator requirement |
| Ever Now publication | **N** "List on Ever Now" creates (once) this profile's own Ever Now account + handle in the provider's seller workspace; the Operated / Automated badge is set by the push, never by hand |
| Ever Works listing id | **N** optional; required to publish on the Ever Works channel |
| team-only | **N** set per team membership (§6.15); an agent that is team-only in every team is not listed alone |
| featured + order | **N** |
| region default, connectors allowed, default release | **N** internal; from manifest, editable defaults |
| internal-only (never in public/client DTOs) | runtime, models routing, token budget, machine size, policy — read-only from the release manifest |

### 6.2 Human profile (`people`; legacy `employee`)

| Field | Rule |
|---|---|
| provider | **N** required, fixed after creation |
| sold alone (`sold_alone_in_ops`) | **N** default **on** — the person gets an Ever Now human profile through List on Ever Now, and Ever Ops operates the human engagements bought there; off = the human appears only inside teams or on direct human engagements with time logs |
| name *(loc)* | **L** required, ≤ 255 |
| first name / last name *(loc)* | **L** ≤ 150 each |
| title (description) *(loc)* | **L** required, ≤ 255 |
| tech list (otherDescription) *(loc)* | **L** ≤ 255 |
| kind | **L** (from `isContractor`, required) `employee` / `contractor` |
| active | **L** required boolean |
| position | legacy enum kept as a read-only "legacy position"; new free-text title used instead |
| bio *(loc)* | legacy `blocks` converted to Markdown by the importer; raw blocks kept in `legacy_blocks` |
| photo | image; **N** alt text required |
| social links | repeatable `{name, link (URL), iconLabel, iconLink}` |
| country, start date | optional |
| rates | read-only mirror (the Ever Now listing, or a rate recorded for reference) |
| Upwork URL, Ever Now URL | **N** URL; Ever Now may be "coming soon" |
| is operator | derived: a live `operator` provider membership + ≥ 1 certification |
| case-study relations | *in the agency site (its case studies reference people by Ever Ops slug)* |
| order | integer (legacy display order = createdAt asc, imported as explicit order) |

### 6.3 Engagement (`engagements`)

Customer org (required), **provider** (required; exactly one), **team** (optional; a team of that
provider — sets the members, the mirrored team rate and one team pool), name (2–80), channel (`ever_now /
ever_works / direct`; `direct_source` = provider site, Upwork or offline), entitlement pools (read-only, by
source: `ever_now_slot`, `trial`, `staff_credit`, `everworks_postpaid`, `direct` — a direct engagement carries
hours only, no money), **gate mode** (`buyer_approves` default / `provider_decides` / `no_gate`, set by the
customer with the matching waiver; read-only for staff and provider), production-deploy approval
(per request, or the separate no-gate standing consent), **retention days** (7–180, default 30, set by
the customer), booked start (the next free operator slot, or at activation for automated agents),
planned end (optional), account lead (a member of the provider, required), lead operator (a certified operator of the
provider for every planned agent; for a team, the team lead), SLA tier, default weekly cap, plan document
(Markdown, customer-visible), internal notes (never customer-visible; provider-visible unless marked
"Ever Ops only"), external refs (Ever Now order id / buyer handle, Ever Works workspace id, Upwork contract
URL), kind (`agent / team / human`), team billing mode (mirrored from the Ever Now listing at
purchase). Ever Ops records no fee on an engagement (fees are Ever Now's). States: `draft →
proposed → active ⇄ paused → ended`; `suspended` via `platform.engagements.suspend`.

### 6.4–6.13 Website content entities — not in Ever Ops (note)

Numbers 6.4–6.13 are reserved. **Agency website content** — case studies (every legacy `ever-project`
template section), testimonials, company logos (incl. the "unconfirmed logo cannot be placed" rule), job
postings, the applications pipeline, packages, team stats, footer products, navigation links and
redirects — is not in Ever Ops: the agency's own CMS owns those forms, their legacy rules (**L**/**N**)
and their validation. Two links remain with Ever Ops:

- **Packages / Hire Us prices** on an agency site come from Ever Now's public embed API (the listing
  feed carries them only as `MirroredPrice`, api-spec §4.4), so the agency never retypes a price.
- **Slug changes** of Ever Ops people, agents and teams emit `catalog.slug_changed` in the feed and the
  provider webhook, so the agency site creates its own redirect (it owns its redirects table).

### 6.14 Legal versions (`legal_versions`)

Ever Ops's own documents only (the agency's site terms are the agency's; purchase, payment, refund and fee
terms are Ever Now's). `kind` (`platform_terms`, `customer_terms`, `privacy`, `dpa`, `subprocessors`,
`cookie`, `trial_terms`, `operated_agents_addendum`, `provider_agreement`, `gate_waiver_provider_decides`,
`gate_waiver_no_gate`, `deploy_consent`), `version` (semver), `effective_at`, `package_ref` (legal package version + path;
the text is never typed here), `material` (bool: triggers re-acceptance — customers at onboarding S2,
customer app spec §4; providers at portal sign-in for `provider_agreement` / `platform_terms`),
`summary_of_changes` (Markdown, shown to customers/providers), state per §5.1. Publishing a material
version: `platform.legal.publish` + step-up; the customer app blocks owners at S2 and the portal blocks
provider owners until accepted. A material new version of a gate waiver or of the deploy consent asks the
owners of every engagement using it to accept again; until they do, the engagement falls back to
`buyer_approves` and the standing consent pauses.

### 6.15 Team (`teams`, `team_members`; teams-spec §1)

| Field | Rule |
|---|---|
| provider | **N** required, fixed |
| slug | **N** required, same pattern as agents, globally unique (Ever Now `now.ever.co/@<slug>`) |
| name *(loc for tagline/description only)* | **N** required, ≤ 60 |
| tagline, description, what we do *(loc)* | **N** tagline ≤ 120 required; description Markdown ≤ 2,000 |
| lead | **N** required: a human member with role `lead`, accountable for the team's output; **not** required to be certified for every agent (each operated agent has its own operator) |
| members | **N** each `{kind: human\|agent, ref, role: lead\|engineer\|qa\|pm\|design\|specialist, instances (agents, ≥ 1), managed (agents: Operated / Automated), operator (operated agents: a certified operator of the provider; one human may drive many agents), hourly rate (mirrored from Ever Now, used for "Billed per member"), hours_share % (humans, optional), team_only}`; all of the same provider; exactly one human lead; mixed teams in any combination (humans, operated agents, automated agents); each agent member has an `available` current release; automated members need the provider's acceptance |
| pricing | read-only mirror of the Ever Now listing: **billing mode** `per_member` ("Billed per member") or `team_rate` ("Billed as a team"), each with its fixed one-sentence explanation shown on every surface; team rate (any value, **no floor**) for `team_rate`, member rates for `per_member`; block discounts and min block; all proposed through List on Ever Now and edited in Ever Now. **N** `trial_minutes` (≤ 240, the team pool; teams can be tried like agents — "Book a scoping call" is an extra option, never a substitute) is an Ever Ops fact pushed as the trial slot |
| concurrency | **N** ≥ 1 (default 1); human members' calendar capacity must cover concurrency × expected hours (warning) |
| availability | the lead's and the operators' **slot calendars**: a team starts at the next slot where all are free; pause |
| media | team art light/dark (or "same in dark") |
| publication | per channel: provider site feed (direct integrators), Ever Now Team profile (own Ever Now account + handle through List on Ever Now; Team badge + Operated / Automated / Human member badges + billing-mode badge), Ever Works entry |
| member replacement | on a published team with live engagements: proposes `team.member_change` to each affected customer; the change applies per engagement when approved (or at the stated date for release upgrades); history kept |

### 6.16 Provider profile (`providers`)

| Field | Rule |
|---|---|
| slug | **N** required, `^[a-z0-9][a-z0-9-]{1,62}$`, unique; fixed after activation |
| display name, legal name, country, VAT id | **N** required (VAT id where applicable) |
| kind | `agency` / `internal` (staff only) |
| website URL, site origins | **N** website required; origins (https only) for hand-off referrer checks and preview framing — empty for Ever Now-only providers |
| integrates via | **N** `ever_now_only` / `direct_only` / `ever_now_and_direct` (Sample Agency: `ever_now_only`) — hides or shows the listing/hand-off tooling |
| tagline, about *(loc)* | **N** tagline required, ≤ 120 |
| logo light + dark | **N** required to activate |
| support e-mail, billing e-mail | **N** required |
| GitHub org (agent repos) | **N** required before the first agent release |
| Ever Now seller workspace, Ever Works publisher id | Ever Now: the provider's **seller workspace**, linked once (API key in OpenBao; self-hosted: the instance's own credentials, payee = the workspace owner), holding **one account + handle per listed profile**, created by List on Ever Now — no provider-level handle is needed; Ever Works publisher id optional, required to publish there |
| integrations | Gauzy (tenant/org) — Ever Ops → Gauzy is an **option, off by default** (`gauzy.sync`; by default Ever Now's Gauzy connector feeds Gauzy); staff-enabled, direct engagements only |
| seller of record | `ever_ops` toward Ever Now for Ever Ops profiles; a self-hosted instance: its workspace owner. Ever Ops issues no buyer invoices; the only invoices it issues are at-cost `CMU-` usage invoices to providers |
| fees | none in Ever Ops: Ever Now's fees apply once on Ever Now sales, the same for every provider |
| agreement | version accepted, by whom, when — required to activate |

---

## 7. Bulk tools

### 7.1 CSV import/export (catalogue: people, agents, teams)

*(These tools serve catalogue entities, for staff on a provider's request and for providers in their
portal.)*

- **Export:** current filter → CSV (UTF-8, RFC 4180, header row, one column per field; localized
  fields as `field.<locale>` columns; media as `media_id` + `url`; always a `provider` column).
- **Import:** upload CSV (≤ 5 MB, ≤ 5,000 rows) → **dry run** (always first): row-level validation
  per §6 with the result table (row, key, action `create / update / unchanged / error`, messages) →
  **Apply** (only if zero errors, or "apply valid rows only" ticked) → creates **drafts** (never
  publishes; moderation still applies) → result report downloadable as CSV.
- Keys: people, agents and teams by `slug`; price columns are export-only (the Ever Now mirror, with
  `price_read_at`) and ignored on import — prices are Ever Now's. Rows of another provider are refused
  (`provider_mismatch`). Images by `media_id` or by `image_url` (fetched by the
  worker from an allowlist of hosts: the Ever Ops media host and the provider's registered site origins) —
  never from arbitrary URLs.
- Column spec for agents: `slug, name, tier, title.<locale>…, bio.<locale>…, good_at.<locale>…,
  tech_list, featured, listed, trial_hours, default_operator_slug, avatar_media_id|avatar_url,
  avatar_dark_media_id|avatar_dark_url` (+ export-only `price_usd, price_read_at`). Teams: `slug, name,
  lead_slug, concurrency, members (semicolon list kind:slug:role:instances)` (+ export-only `billing_mode,
  team_rate_usd, price_read_at`).

### 7.2 Legacy catalogue import runs (`/import`)

Not built.

- **New run** form: **provider**, source = upload a Strapi DTS export zip (≤ 500 MB,
  to the private bucket) or a server path known to the worker; target env shown in red for prod; mode
  **Dry run** (default) or **Apply**; options: locales (default all 13), "re-import rows already
  imported" (default skip unchanged by content hash).
- Runs the job `catalog.import_legacy` (same code as `ever-ops-admin import-legacy-catalog`, data-model §10):
  **only catalogue types** (employees → people, tech categories, technologies, the files they use);
  every other type in the export is listed as `skipped: site content` (the site's own importer handles
  it). Idempotent by `legacy_strapi_document_id` (Strapi `documentId` + locale). Never deletes or
  overwrites a row edited in admin or the portal after its import (conflicts listed instead).
- **Run detail:** status, duration, counts per entity type × locale (`created / updated / unchanged /
  conflict / error / skipped`), assets copied, warnings (`needs_fixes` rows), full log (download).
- Apply to prod requires step-up and a successful dry run of the same source within 24 h.

### 7.3 Parity report (`/import/:run` → Parity tab)

Not built.

After an apply (or on demand **Run parity**), job `catalog.parity` compares the provider's people and technology chips
as imported into the catalogue (rendered through the listing-feed shapes, api-spec §4.4) with the export's own rows, per locale: names, titles, photos, chips, order. Screen:
- Summary per locale — entities compared, passing, missing text items, missing images, allow-listed
  differences; overall gate status (English 100 %, others ≥ 95 %).
- Table per entity × locale: status (`pass / fail / allowlisted`), counts, link to a **diff view** (two
  columns, missing items highlighted, each with "Add to allow-list" (reason, link to the page or
  spec that intends the change) — `platform.import.run`).
- Export CSV; history of parity runs with trend. *(Render parity of the agency's site
  is the site's own job, outside Ever Ops.)*

---

## 8. Realtime and jobs visibility

- SSE on the admin origin `GET /rt/sse?topics=` (proxied, cookie → header), staff topics authorized
  by scope: `staff:jobs` (`platform.queue.manage`), `staff:provisioning` (`platform.provisioning.run`),
  `staff:sync` (`platform.sync.run`), `staff:billing` (`platform.billing.read`), `staff:moderation`
  (`platform.catalog.moderate`), `staff:imports` (`platform.import.run`), `staff:leads`
  (`platform.engagements.write`), `staff:providers` (`platform.providers.read`), `staff:incidents`
  (`platform.incidents.manage`). The provider
  portal subscribes on `ops-app.ever.co` to `provider:{p}:catalog`, `provider:{p}:engagements`,
  `provider:{p}:leads`, `provider:{p}:payouts` by its scopes. Frame format, heartbeat, replay and the "as
  of" stale labelling are identical to the customer app (customer app spec §9).
- Lists update rows in place (no reordering under the pointer; new rows appear behind a "3 new —
  show" pill).
- `/system/jobs` shows live counters; parked jobs raise a desk tile and (via notify) an alert to
  `#ops` when a money kind parks (incl. `payout.transfer`) or when jobs waiting on Ever One exceed
  the lag threshold.
- Failed-job retry semantics: **Retry now** sets the job due with attempts kept; handlers stay
  idempotent (Ever Now: handler effects + completion in one transaction).

---

## 9. Dangerous actions matrix

Staff admin (provider-portal dangerous actions: §4A.7).

| Action | Scope | Confirmation | Two-person (second staff with the same scope confirms within 24 h) |
|---|---|---|---|
| Destroy machine | `platform.provisioning.destroy` | type the instance id; runs **export → verify → destroy** only: a verified workspace export (kept for the engagement's `retention_days`, 7–180) is required, refused otherwise; reason | **yes** when inside the retention window or the customer has not been offboarded |
| Kill-switch a release (cross-provider) | `platform.catalog.moderate` | type the release `slug@version`; lists affected instances and providers | no |
| Hide a published catalogue entry | `platform.catalog.moderate` | reason (provider-visible) | no |
| End engagement | `platform.engagements.suspend` | type the engagement name | no |
| Staff minute credit / minute correction | `platform.billing.adjust` | reason code + text; borne by provider or platform; the adjustment usage report to Ever Now previewed | **yes** above 10 h or $500 at the mirrored price |
| Clawback fallback (an Ever Now refund or dispute outcome missing from the webhooks) | `platform.billing.refund` | Ever Now reference and minutes shown; reason | **yes** above $500 |
| Write off a provider usage invoice (`CMU-`) | `platform.billing.adjust` | invoice and balance shown; reason | **yes** |
| Approve a payout | `platform.payouts.run` | statement preview; payout account verified | **yes** above $10,000 per provider per run |
| Hold / release a payout | `platform.payouts.run` | reason (provider-visible) | no |
| Cancel a money job | `platform.queue.manage` | reason | no |
| Process org deletion | `platform.clients.write` | type the org name; preconditions all green | **yes** |
| Suspend a provider | `platform.providers.write` | type the provider slug; provider-visible reason; choose engagements continue/pause | **yes** when it has live engagements |
| Offboard a provider | `platform.providers.write` | all engagements ended, final payout settled | **yes** |
| Grant `platform.scope.grant` | `platform.scope.grant` | reason | **yes** |
| Change payout defaults (cadence, holdback), the default retention or the anonymisation window | `platform.settings.write` | preview of affected providers or customers; reason | no |
| Flip a prod flag | `platform.flags.write` | reason | no |
| Declare a non-billable fleet-wide incident | `platform.incidents.manage` | scope and window shown; reason | no |
| Apply legacy import to prod | `platform.import.run` | dry run < 24 h; type `prod` | no |
| Publish a material legal version | `platform.legal.publish` | summary required | no |
| Open support view | `platform.clients.support_view` | reason + reference | no |

Prices and fees are not editable anywhere in Ever Ops (they are Ever Now's); a "List on Ever Now" push with
a commercial proposal is a provider step-up action (§4A.7). All of them require step-up (§2.4). Two-person requests appear on the desk of eligible staff and
in `/staff/pending-actions` (any grant; actionable only with the same scope); the requester cannot
confirm their own request; expiry 24 h; both identities land in the audit row.

---

## 10. Staff and provider API contracts consumed (`/v1/staff/*`, `/v1/provider/*`)

Conventions as the customer app (problem+json, cursors, ETag, `Idempotency-Key` on money and
provisioning POSTs, `If-Match` on entity writes). Every staff route: `require_scope(<platform scope>)`;
every provider route: membership + `require_provider_scope(<provider scope>)`; denials audited. DTOs are
staff or provider types (staff may include machine/model data; provider never includes customer payment
data or another provider's data); none are reused by `/v1/client/*`. Full contract: [`api-spec.md`](api-spec.md)
§5A (provider) and §6 (staff).

| Area | Endpoints (scope) |
|---|---|
| Auth | staff: `POST auth/oidc/exchange`, `POST auth/login` + `POST auth/verify` (break-glass), `POST auth/logout`, `GET me`, `GET/DELETE me/sessions[/:id]`, `POST 2fa/{enrol,confirm,present,recovery,recovery-codes}` (any session); provider: `POST /v1/provider/2fa/*`, `GET /v1/provider/me` |
| Staff | `GET staff`, `POST staff/invitations`, `POST staff/:id/grants {scope, reason}`, `DELETE staff/:id/grants/:scope`, `POST staff/:id/factor-reset`, `GET/POST pending-actions[/:id/confirm]` (`platform.scope.grant` / per action) |
| Providers | `GET providers[/:slug]`, `GET providers/:slug/{members,catalog,engagements,payout-statements,ever-now-links,ever-now-workspace,agreement,audit}`, `GET provider-applications[/:id]`, `POST providers`, `POST providers/:slug/{activate,suspend,reinstate,offboard}`, `POST providers/:slug/members/:user/factor-reset` (`platform.providers.*`) |
| Catalogue (staff) | `GET catalog/{agents,humans,teams}`, `GET catalog/moderation`, `POST catalog/:kind/:slug/moderation`, `GET/PATCH catalog/:kind/:slug`, `POST catalog/releases/:id/kill`, `GET/POST/PATCH catalog/{categories,technologies,tech-categories}[/:id]`, `GET/POST catalog/translations`, `teams/*` (`platform.catalog.*`) |
| Catalogue (provider) | `catalog/agents[/:slug]`, `POST catalog/agents/:slug/managed`, `catalog/ever-now-links[/:id/retry]`, `GET/PUT ever-now/workspace`, `POST ever-now/workspace/rotate-key`, `GET/POST ever-now/listings/:kind/:slug[/pull]`, `catalog/humans[/:slug]`, `catalog/teams[/:slug]`, `PUT catalog/teams/:slug/members`, `GET catalog/teams/:slug/check`, `POST catalog/:kind/:slug/{publish,unpublish}?channel=`, `GET catalog/:kind/:slug/prices` (read-only mirror), `GET/PUT catalog/availability/:kind/:slug`, `POST catalog/preview-tokens`, `media[/:id]`, `GET catalog/sync`, `releases[/:id/{approve,set-default,deprecate,kill}]`, `operators[/:person]/{certifications,capacity,availability,slots}`, `GET slots`, `GET slots/next`, `GET/PATCH slot-bookings[/:id]`, `POST assignments` (`provider.catalog.*`, `provider.releases.manage`, `provider.operators.manage`, `provider.console.operate`) |
| Sales | staff: `GET/PATCH leads[/:id]`, `GET trials`, `POST trials/:id/{approve,reject,assign}` (trial applications), `GET/POST/PATCH engagements[/:id]`, `POST engagements/:id/{send-plan,suspend,resume,end}`, `PUT engagements/:id/{team,caps}`, `GET engagements/:id/gate` (`platform.engagements.*`); provider: `leads` (+ `leads/manual`), `trials` (+ `/:id/{approve,reject,assign}`), `engagements[/:id]` (+ `/team`, `/hours`, `/balance`, `/usage-reports`, `/schedule`, `/gate`, `/approvals`, `/diary`, `/daily-reports`, `/time-logs`), `time-logs/timer/{start,stop}`, `POST engagements/:id/{send-plan,end-request}`, `PUT engagements/:id/{team,caps,trusted-actions}` (`provider.engagements.*`) |
| Customers | `GET clients[/:org]`, `GET clients/:org/{members,connections,legal,requests,exports,audit,engagements}`, `PATCH clients/:org`, `PATCH clients/:org/members/:user`, `POST clients/:org/deletion/process`, `POST support-views`, `GET support-views/:id/client/*`, `DELETE support-views/:id` (`platform.clients.*`, `platform.audit.read`) |
| Provisioning | `GET instances`, `GET instances/:id`, `POST instances` (provision), `POST instances/:id/{pause,resume,snapshot,resize,upgrade,retry-step,rotate-secrets,destroy}`, `GET platform/health`, `GET base-images` (`platform.provisioning.*`) |
| Operators | `GET operators[/:id]`, `POST/DELETE operators/:id/certifications[/:agent]` (override), `POST assignments` (incident) (`platform.operators.manage`) |
| Incidents | `GET/POST/PATCH incidents[/:id]`, `POST incidents/:id/close` (`platform.incidents.manage`) |
| Usage, pools & payouts | staff: `GET billing/{overview,pools,usage-reports,usage-statements,ever-now-payouts,settlements,provider-usage-invoices,ledger/accounts,ledger/entries,reconciliation,gauzy-sync,stripe-events,usage-charges}`, `POST billing/adjustments`, `POST billing/clawbacks`, `POST billing/provider-usage-invoices[/:id/{mark-paid,write-off}]`, `POST billing/usage-reports/:id/resend`, `POST billing/stripe-events/:id/replay`, `POST billing/reconciliation/:run`, `POST billing/gauzy-sync/retry`, `GET payouts[/:id]`, `POST payouts/prepare`, `POST payouts/:id/{approve,hold,release}`, `GET payout-accounts` (`platform.billing.*`, `platform.payouts.run`, `platform.sync.run`); provider: `payout-statements[/:id]` (alias `payouts`), `usage-invoices[/:id]`, `balance`, `payout-accounts`, `statements`, `usage-charges`, `reports/*` (`provider.payouts.*`). Retired → `410 endpoint_moved`: `billing/{invoices,blocks,refunds,weekly-invoices,fees}`, `fee-rules`, `engagements/:id/rates`, `catalog/:kind/:slug/rate-cards` |
| Legal | `GET/POST/PATCH legal/versions[/:id]`, `POST legal/versions/:id/publish` (`platform.legal.publish`) |
| Sync | `GET sync/status`, `POST sync/push {entity_type, id, channel}`, `POST sync/retry-errors`, `GET sync/payload/:entity/:channel`, `GET sync/inbound`, `POST sync/inbound/:id/replay` (`platform.sync.run`) |
| Reports | `GET reports/{margin,tokens,trials,operators,providers,teams,receivables}?from&to&group&provider` (+ `.csv`) (`platform.reports.read`) |
| Settings / flags | `GET/PUT settings/{tiers,slas,general,moderation}`, `GET/POST/PATCH flags[/:key]` (`platform.settings.write`, `platform.flags.write`); provider: `profile`, `handoff-key/rotate`, `members`, `invitations`, `api-keys`, `webhook-endpoints`, `legal/*` (`provider.settings.write`, `provider.members.manage`) |
| System | `GET system/jobs`, `GET system/jobs/:id`, `POST system/jobs/:id/{retry,reschedule,cancel}`, `GET system/stats` (`platform.queue.manage`) |
| Import | `POST imports {provider, source, mode, options}`, `GET imports[/:id]`, `POST imports/:id/parity`, `GET imports/:id/parity`, `POST parity/allowlist` (`platform.import.run`) |
| Audit | staff: `GET audit?…`, `GET audit/:id`, `GET audit.csv`, `GET client-audit?org&…`, `GET provider-audit?provider&…` (`platform.audit.read`); provider: `audit`, `audit.csv` (`provider.audit.read`) |
| Realtime | `GET /rt/sse?topics=staff:*` (admin), `provider:{p}:*` (portal) |

*(There are no Content, Applications or site Media groups: website content is the agency's.)*

Error codes the admin and portal map (beyond the customer app's): `403 not_staff`, `403
not_provider_member`, `403 factor_not_enrolled`, `403 factor_not_presented`, `403 factor_stale`, `403
scope_missing {scope}`, `403 provider_suspended`, `409 stale {current_rev}`, `409 two_person_required
{pending_action_id}`, `409 precondition_failed {checks[]}` (incl. a machine destroy without a verified
export), `409 moderation_pending`, `409
team_incomplete {checks[]}`, `409 unmanaged_not_accepted`, `409 ever_now_link_pending`, `409 slug_taken`,
`404 feature_disabled` (self-hosted), `410 endpoint_moved`
(retired commerce routes, with the Ever Now location), `422 provider_mismatch`, `422 validation`, `423 locked`
(TOTP lockout), `503 upstream_unavailable` (Ever Now listing API; the job retries).

---

## 11. Security and audit

- **Every write is audited** in the same transaction: `staff_audit(id UUIDv7, at, actor_account_id,
  actor_email, session_id, scope, action, target_type, target_id, outcome, before jsonb, after jsonb,
  reason, reference, request_id, ip, user_agent, origin, pending_action_id?, second_actor_id?)`.
  `before/after` are the entity's API representation with secret fields replaced by `«redacted»`
  (field allowlist per type). Reads of sensitive data (support view, ledger export, payout statement
  export, audit export) are audited too.
- The audit table is **append-only**: the app DB role has `INSERT, SELECT` only; no UPDATE/DELETE
  grants; a nightly job checks the UUIDv7 time order for gaps and alerts.
- Customer-visible counterparts (`audit_events` with `org_id`) are written for staff actions that affect
  a customer (pause/resume, suspension, credits with customer note, support views, deletion processing,
  member changes) with a neutral customer-facing summary; **provider-visible** counterparts
  (`audit_events` with `provider_id`) for every staff action on a provider's objects (moderation,
  overrides, incident actions, payouts, suspensions, edits on its request).
- Provider-portal writes are audited the same way (`actor_kind = provider_member`, scope =
  `provider.*`), visible to that provider and to Ever Ops staff.
- **Isolation between providers:** the portal's queries are scoped by `provider_id` from the membership
  (RLS as second line, data-model §3.4); a provider never sees another provider's catalogue drafts,
  engagements, customers, operators, payouts or audit; staff screens that span providers always show the
  provider column.
- **Secrets never cross the admin or the portal:** customer tool tokens, OpenBao paths' values, TOTP
  seeds, session tokens, Stripe Connect secrets, Ever Now seller-workspace API keys and webhook secrets,
  provider hand-off keys (shown once at rotation), bank details —
  none are readable through any staff or provider endpoint; the UI shows "configured / not configured" only.
- Rate limits: staff login 10/min/IP; TOTP 5 failures → 15-min lock; mutations 300/min/session; CSV
  exports 20/h/account; support views 10/day/account; provider portal mutations 300/min/session; "List on
  Ever Now" pushes 60/h/provider. Public forms (provider applications) use a honeypot, per-IP and
  per-account limits and e-mail verification — no third-party captcha.
- Self-hosted GlitchTip error reporting (DSN optional for self-hosters) with PII scrubbing; server logs exclude request bodies on `/v1/staff/*` and
  `/v1/provider/*` except an allowlist of non-sensitive fields.
- Dependency rule: admin and portal ship no analytics and no third-party runtime code beyond the kit.

---

## 12. UI kit usage, accessibility, performance, i18n

- Components from `@ever-ops/ui` (ui-kit spec; Ever Now design system) plus admin
  composites in the `admin-views` route group (a route group, not a package — used by `apps/admin` and the `/provider/*` area of `apps/web`):
  `Gate`, `Reason`, `ReadFailure`, `StepUpDialog`, `ConfirmDialog` (type-to-confirm), `ReasonField`,
  `EntityEditor` (sections, locale switcher, revision bar, publish controls), `LocaleSwitcher`,
  `TranslationStatusDot`, `RevisionDiff` / `JsonDiff`, `MediaPicker` (library + upload, light/dark
  pair), `RelationPicker` (Combobox over an entity type), `RepeatableField` (add/reorder/remove rows
  with keyboard support), `MarkdownField` (textarea + preview, sanitized), `JsonField` (validated
  JSON, monospace), `KanbanBoard` (keyboard-movable cards: focus a card, Space to pick up, arrows,
  Space to drop), `DataTable`, `FilterBar`, `StatTile`, `Sparkline`, `EnvBadge`, `SessionClock`,
  `PendingActionCard`, `SyncStatusChip`, `InstanceStateBadge` (staff variant shows internal states),
  `ProviderChip`, `ModerationChip`, `ModerationDiff`, `TeamMemberEditor`, `TeamCheckList`,
  `PayoutStatement`, `EmbedSnippetBuilder`, `HandoffLinkBuilder`, `AgentModeToggle` (Operated / Automated
  with the consequences dialog), `BillingModeBadge` (badge + sentence preview, read-only), `PriceMirror`
  (read-only price with read time and "Edit in Ever Now"), `ListOnEverNowWizard`, `EverNowLinkStatus`,
  `SlotCalendar`, `TrialApprovalQueue`, `TimeLogTable`, `UsageReportTable`, `PoolTable`. the `portal-views` route group of `apps/web` (shared with the
  customer app) for the support view and the provider portal's engagement pages.
- **A11y:** WCAG 2.2 AA in both themes (dark is the default); axe zero serious/critical in e2e; keyboard-complete
  (including drag-and-drop alternatives); focus to H1 on navigation; live regions for job/publish
  status (polite, rate-limited).
- **Performance:** admin is not public-facing; targets: SSR TTFB ≤ 400 ms p75, route JS ≤ 60 KB gz per
  chunk (editor chunk ≤ 150 KB), tables of 100 rows render ≤ 100 ms, list API p95 ≤ 300 ms.
- **i18n:** admin and portal UI English only, strings under `admin.*` / `m.provider.*`; the catalogue
  *content* is multilingual (§5.5); dates shown in the user's timezone with UTC on hover.

---

## 13. Test plan

### 13.1 Unit (vitest)

`authority.test.ts` (order of refusals mirrors the API; every sentence; `navFor` filters on grant
only); `provider-authority.test.ts` (role → scope table of api-spec §1.3.2; membership refusal first);
`origin-guard.test.ts` (Ever Now cases + `same-site` refusal); `entity-schema.test.ts` (every §6
L/N rule, legacy-vs-new severity; team rules of §6.15; provider rules of §6.16);
`team-check.test.ts` (composition guard: operated ⇒ certified operator, automated ⇒ acceptance, mirrored rates for the billing mode, **no floor**); `minutes-credit.test.ts` (6-minute multiples, same
provider only, no price conversion); `price-mirror.test.ts` (read-only display, read time, stale marker, no
editable price input anywhere); `csv.test.ts` (round trip, localized columns, dry-run classification, provider
mismatch); `translation-status.test.ts` (outdated detection by source hash); `handoff-link.test.ts`
(signed link builder matches the server's HMAC); SSR tests proving real 403/404/401 codes and
`X-Robots-Tag` on every response.

### 13.2 API (Rust, real Postgres)

`staff_routes_scoped.rs` enumerates the staff router and asserts each route refuses a session
without its `platform.*` scope with 403 **and** writes a denial audit row; `provider_routes_scoped.rs`
does the same for the provider router per role, plus a member of another provider (404);
`staff_audit_same_tx.rs` (an action whose audit insert fails rolls back); `two_person.rs`;
`support_view_dto.rs` (support-view responses pass the client denylist); `provider_dto.rs` (provider
responses pass the provider denylist); `catalog_publish.rs` (publish with moderation emits the outbox
event, bumps the feed ETag, delivers the provider webhook; scheduled publish fires once);
`import_idempotent.rs` (running the same export twice yields `unchanged` only; admin-edited rows produce
`conflict`, not overwrite; site types `skipped`); `kill_switch.rs` (instances paused, provisioning
blocked); `payouts.rs` (Ever Now payouts imported as gross, Ever Now's 10 % seller fee as a pass-through line, $9 trial fees in full, Ever One usage at cost, holdback, Connect fake, clawback, `CMU-` invoice after 60 days negative; Sample Agency paid like any provider); `no_commerce.rs` (no staff or provider route creates or edits a price, discount, fee, buyer invoice or refund; the retired routes answer `410 endpoint_moved`); `trial_applications.rs` (Ever Now path: `trial.applied` → approve → relayed → `trial.approved` → `time.slot_won` with `sale_type = trial` → grant booked at the next free operator slot; direct path: grant at once, no money; no grant without either); `ever_now_links.rs` (List on Ever Now: one account + handle per profile in the workspace, retries, never twice; `listing.updated` refreshes the price mirror); `machine_destroy.rs` (export → verify → destroy; refused without a verified export); `provider_suspend.rs` (listings
hidden, portal read-only, engagements per the chosen mode).

### 13.3 E2E (Playwright, `apps/admin/e2e/`)

Stack as the customer app (fake OIDC issuers, a Stripe Connect fake for payouts only, connector fakes,
fake Ever One, fake Ever Now incl. a seller workspace and its listing and usage-report APIs, two seeded
providers, frozen clock). Staff scenarios run on `ops-admin`, provider
scenarios (A34+) on `ops-app.ever.co/provider`.

| # | Scenario |
|---|---|
| A1 | Sign-in (e-mail link or an issuer of the admin origin) of a non-staff identity → real 403 `not_staff`, no cookie; a provider member is pointed to the portal |
| A2 | Staff sign-in → TOTP enrol (QR, recovery codes) → desk shows only granted sections |
| A3 | Granted scope without presented factor → pages 403 naming "present your second factor" |
| A4 | Session clock; 12 h expiry → redirect to login; idle 2 h → same |
| A5 | Break-glass e-mail link (flag on) → TOTP → works; alert + audit row written |
| A6 | Cross-site POST refused by the origin guard |
| A7 | Provider creates an agent in the portal → profile, avatar generate (light/dark), certify its operator, publish → moderation `pending` → staff approve in `/moderation` → in the provider's feed and on the seeded agency site ≤ 60 s; **List on Ever Now** with a price proposal → fake workspace account created → the price comes back as a read-only mirror |
| A8 | Publish blocked without dark avatar / without certified operator (reasons shown) |
| A9 | Release kill switch (provider and staff) → instances on it paused, provisioning wizard hides the release |
| A10 | Edit an agent across tabs, save draft, preview on the provider's site (token, banner, noindex) and in the built-in card preview, schedule publish → fires at time |
| A11 | Concurrent edit → `409 stale` diff dialog |
| A12 | Revert to an old revision creates a draft; compare shows field diff per locale |
| A13 | Translation: machine-translate missing (fake inference gateway) → `machine`; edit English → other locales `outdated` |
| A14 | Hide a published entry in moderation → removed from the feed, Ever Now sync unpublishes |
| A15 | CSV agents: dry run shows errors and a row of another provider (`provider_mismatch`); apply valid rows creates drafts only |
| A16 | Agent slug change → `catalog.slug_changed` in the feed and the provider webhook |
| A17 | Ever Ops legal version publish (material) → customer owners blocked at S2, provider owners blocked in the portal until accepted |
| A18 | Incident declared (non-billable, agency scope) → customer banner, provider webhook, billing re-rollup on close |
| A19 | Engagement create (provider + team) → send plan → customer sees a `plan` approval (customer-app fixture) → active |
| A20 | Prices are read-only everywhere: agent and team Pricing tabs show the Ever Now mirror with its read time and **Edit in Ever Now**; a fake `listing.updated` refreshes it; `PUT engagements/:id/rates` and `POST catalog/:kind/:slug/rate-cards` answer `410` |
| A21 | Staff minute credit above threshold → pending action → second staff confirms → the minutes appear in the customer app's Hours under the right provider; a `meter_delta` correction sends an adjustment usage report to the fake Ever Now |
| A22 | Ever Now money-back (fake `money.refund_started` → `money.refund_settled` with `slot_id`) → refunded minutes leave the mirrored pool, clawback against the provider's payable; the clawback fallback form records a missed outcome once (idempotent); ledger balanced |
| A23 | Webhook replay is idempotent (Ever Now `time.slot_won`: no double pool; Stripe Connect `transfer.created`: no double transfer) |
| A24 | Provision wizard (isolation `sandbox` default, `vm` by policy) → SSE timeline → ready; pause/resume; destroy runs export → verify → destroy, is refused without a verified export, and within retention requires two-person |
| A25 | Support view: reason + reference + step-up → read-only portal pages, no mutation controls, client audit row present, expiry ends it |
| A26 | Sync push error → retry → in_sync; payload diff view |
| A27 | Parked job → retry → completes; cancel money job requires step-up |
| A28 | Legacy import dry run → apply → counts; re-run → unchanged; parity report with an allow-listed diff |
| A29 | Flags: prod flip needs step-up; portal reads the new value |
| A30 | Staff: grant/revoke scopes; self-grant of `platform.scope.grant` impossible; `platform.scope.grant` to another needs two-person |
| A31 | Audit browser shows before/after diff with redacted secrets; CSV export |
| A32 | Reports render with seeded rollups; CSV matches table |
| A33 | Every page passes axe in dark (the default on first visit) and light |
| A34 | Provider onboarding: application → invite → owner signs in on `ops-app.ever.co`, enrols TOTP, accepts the provider agreement, verifies a payout account (Connect fake), registers site origins → staff checklist green → Activate |
| A35 | Provider portal isolation: a member of provider A cannot open any id of provider B (404) in catalogue, engagements, payouts, audit |
| A36 | Provider roles: operator sees console and engagements read-only, not catalogue edit or payouts; billing role sees payouts only; admin cannot remove an owner |
| A37 | Team CRUD in the portal: members of another provider refused; check fails for an operated agent without a certified operator and for an automated member without acceptance; any team rate accepted in the List on Ever Now proposal (no floor); publish → moderation → Ever Now Team profile pushed to the fake workspace with its own account; billing mode and rates come back as a read-only mirror and both modes show their badge and sentence |
| A38 | Team member replacement on a live team → `team.member_change` approval in the customer app → applied; hour pool unchanged |
| A39 | Listing integration page (demo provider that integrates directly): signed hand-off link and embed snippet built in the portal work (link verifies against the API; the embed renders the fake Ever Now embed's price); for Sample Agency (`ever_now_only`) the page is hidden and `POST /leads` answers 403 |
| A40 | Lead hand-off: the seeded agency site posts a lead with an `ops_prov_` key → appears on the provider desk; the buyer applies for a trial → provider approves in the trial queue → grant (direct path, no money in Ever Ops) → booked at the next free operator slot → provisioning timed to that slot; an Ever Now-path trial (fake `trial.applied` → approve relayed → `time.slot_won` with `sale_type = trial`) ends the same way |
| A41 | Payout run: prepare → statement preview (Ever Now payouts imported as gross, Ever Now's 10 % seller fee as a pass-through line, $9 trial fees in full, Ever One usage at cost) → approve (two-person over threshold) → Connect transfer (fake) → provider sees it paid; Sample Agency paid the same way |
| A42 | Refund after payout → clawback reduces the next payout; ledger balanced per provider |
| A43 | Provider suspension: listings hidden, portal read-only, engagements continue under staff control (or paused); reinstate restores |
| A44 | Provisioning health page reflects a fake Ever One outage (lag, jobs waiting) and recovers; no state lost |
| A45 | Ever Now `time.slot_won` for a team appears in `/sync/inbound`, creates one engagement, and provisions all agent members |
| A46 | Moderation queue: changes requested → provider edits → re-submitted → approved; internal provider auto-approved and listed for post-hoc review |
| A47 | Legacy catalogue import for `sample-agency`: dry run → apply → people/technologies counts; site types listed as `skipped: site content`; listing parity report |
| A48 | Staff member who is also a provider member: acting on that provider's objects asks for a conflict reason |
| A49 | Managed toggle: switching an agent to Automated without the checkbox is refused; with it → moderation → Ever Now badge becomes Automated; its gated actions appear as buyer approvals, never in the console queue |
| A50 | List on Ever Now: three profiles → three accounts + handles in the fake seller workspace, one forced error → Retry → active; `/sync/ever-now-links` shows all; a self-hosted run with its own workspace credentials shows payee `workspace_owner` |
| A51 | No commerce: no admin or portal page edits a price, discount, fee or refund; `/billing/{fees,invoices,blocks,refunds}` answer `410` and are absent from the nav; payout statements carry Ever Now's fees only as pass-through lines |
| A52 | Human time logs (direct, Upwork-contract engagement): provider logs with the timer → buyer approves (customer-app fixture) → the hours appear in the weekly usage statement; a dispute shows on the provider desk |
| A53 | Provider application from the public form (honeypot, e-mail verification, no captcha) → staff invite → onboarding checklist → activate, with the flag on in prod config |
| A54 | Slot calendar: an operator blocks a slot → the agent's next slot on the fake Ever Now listing moves; a trial of an operated agent books the next free slot, a team trial the next slot where the lead and all operators are free, an automated agent's starts at activation; a reschedule notifies the customer |
| A55 | Applicant-PII anonymisation: a provider application closed 12 months ago (frozen clock) is anonymised in place by the retention job; the row and its stage history stay |

### 13.4 Visual regression

`toHaveScreenshot` in **dark (the default) and light** at 1440×900 (admin and portal are desktop-first; one
1024×768 run for the sidebar collapse) for: desk, providers list + provider detail, moderation diff, agents
list, agent detail (each tab), team detail (members, check), engagement detail (solo and team, Gate tab),
provisioning list + platform health + instance detail, incidents, usage & pools overview + ledger, payout
statements, minute-credit form, sync + feeds, jobs, import parity, audit detail diff, staff, 403 page,
support-view banner; provider portal: desk, catalogue team editor, List on Ever Now wizard, slot calendar,
listing integration page, payout statements.
Frozen clock, seeded data, committed baselines.

---

## 14. Acceptance criteria

1. Staff admin runs as its own image on its own origin (`ops-admin.ever.co`); every response carries
   `X-Robots-Tag: noindex, nofollow`; cross-site state changes are refused; cookies are
   `__Host-ops_admin`, HttpOnly, Secure, SameSite=Strict. The provider portal runs on `ops-app.ever.co` under
   `/provider/*` with the same headers.
2. Only identities with a live `platform.*` grant get a staff session; nothing works until TOTP is
   enrolled and presented; sessions end at 12 h absolute / 2 h idle; dangerous actions require a fresh
   TOTP. Provider members need a membership and — for owner / admin / billing roles always, for operators per the provider's policy — a presented TOTP for every portal action.
3. The `platform.*` vocabulary of §1.1 and the `provider.*` vocabulary of api-spec §1.3.2 are closed and
   identical in Rust and the two authority modules; every staff and provider route is scope-checked
   (router-enumerating tests green) and every denial and write is audited in the same transaction with
   before/after, visible to the affected provider and customer.
4. A provider can create and publish an agent, a human and a **team**; after moderation the provider's
   site shows the change within 60 s, **List on Ever Now** pushes it to the provider's Ever Now seller
   workspace (prices only as the provider's proposal; Ever Now's console stays the master and Ever Ops mirrors
   the prices back read-only) and Ever Works receives it on the next sync; release kill switch stops a
   release everywhere.
5. Sample Agency's legacy catalogue (employees → humans/agents, tech categories, technologies, photos) is
   imported as its catalogue with the legacy required fields enforced and no field dropped; the website
   content types are reported as skipped (site-owned).
6. Draft → preview on the provider's site → publish/schedule/unpublish works for every catalogue entity
   (with moderation); revisions are kept and comparable; nothing is hard-deleted.
7. 13-locale editing with English fallback, translation status (incl. `outdated`) and the
   translations matrix work, in admin and in the portal.
8. Media uploads respect limits, produce variants, enforce light/dark pairs for provider logos, avatars
   and team art, and keep legacy paths recorded.
9. Providers are onboarded, activated, suspended, reinstated and offboarded with the checklist and
   confirmations of §4.15 and §9; a suspended provider's listings disappear and its portal is read-only.
10. CSV dry-run/apply works for catalogue entities (provider-scoped); legacy import is idempotent and the
    listing parity report shows per-entity × locale results with allow-listing.
11. Engagements (create with provider and team, caps, plan, suspend, end; gate mode and retention shown
    read-only), staff minute credits (borne by provider or platform), the clawback fallback, webhook replay,
    reconciliation (R1–R12), usage reports to Ever Now, per-provider Gauzy sync status, **payout statements**
    (prepare, approve, hold, transfer) and `CMU-` usage invoices are operable, with two-person rules above
    thresholds; nothing in admin or the portal prices, sells, invoices a buyer or refunds.
12. Provisioning through Ever One: provision/pause/resume/snapshot/resize/upgrade/destroy with the
    confirmations of §9 (isolation `sandbox` by default, `vm` by policy; destroy only as export → verify →
    destroy); machine health, platform health and a logs link per instance.
13. Support view is read-only, time-boxed, reason-bound and appears in the customer's audit trail.
14. Sync status per provider × entity × channel with retry; listing feeds health; inbound webhook log
    (Ever Now, Ever Works, Stripe Connect, Ever One) with replay.
15. Worker queue dashboard shows live counts; parked jobs can be retried; money-job cancellation is
    guarded.
16. Reports (margin, tokens, trials, operators, providers, teams, receivables) render with definitions and CSV export.
17. Incidents can be declared and closed, notifying providers and customers and re-rolling billing.
18. Website content is nowhere editable in Ever Ops; the notes point to the agency's CMS.
19. Unit, API, e2e A1–A55 and visual baselines in both themes (dark default) are green in CI.
20. External providers can apply, onboard, list on Ever Now and get paid; Ever Ops has no
    fee of its own and Ever Now's fees apply the same to every provider; trial applications are
    approved in the queue and granted only after Ever Now's paid trial slot (Ever Now path) or the
    provider's grant (direct path), and start at the next free operator slot.
21. Operator and lead slot calendars drive availability on Ever Now; retention days (7–180, default 30) and
    the applicant-PII anonymisation (12 months) are enforced by the retention jobs; GlitchTip receives
    errors with PII scrubbed.
