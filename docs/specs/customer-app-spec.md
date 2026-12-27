# `ops-app.ever.co` — Ever Ops customer app, build specification

Build-level specification for the customer area of `apps/web` in `ever-co/ops` (architecture §12 P1/P2): SolidStart 2
on the Ever Now design system (architecture §13), hosts `ops-app.ever.co` / `ops-app-stage.ever.co` /
`ops-app-dev.ever.co`, API reached same-origin (`/v1` proxy → internal `ever-ops-api`). The same app hosts the
**provider portal** (`/provider/*`, specified in [`admin-spec.md`](admin-spec.md) §4A) and the **operator console**
(`/console/*`, [`operator-console-spec.md`](operator-console-spec.md)); one session, areas behind roles. Buyers pay
on **Ever Now**; this app shows the hours balance mirrored from their Ever Now purchases and never takes a payment.
An implementing agent should be able to build from this file plus the documents it cites without asking questions;
anything not decided here is an assumption (§0). The Ever Ops staff app is specified in
[`admin-spec.md`](admin-spec.md). Sibling specs: [`ui-kit-spec.md`](ui-kit-spec.md) (components),
[`observability-spec.md`](observability-spec.md) (GlitchTip, metrics), [`deployment-spec.md`](deployment-spec.md)
(hosts, images, gates), [`api-spec.md`](api-spec.md) (the contract), [`teams-spec.md`](teams-spec.md) (teams).

**Read first:** [`../README.md`](../README.md),
[`../onboarding.md`](../onboarding.md), [`../architecture.md`](../architecture.md) §4.4/§6/§7/§8/§9/§11–§13,
[`metering-billing-spec.md`](metering-billing-spec.md), Ever Now's teams-and-managed-agents design doc §3. Ever Ops
uses the Ever Now design system shared with Ever Now, **dark by default**.

> **What is built.** The customer screens of `apps/web` are the sign-in page `/` (an e-mail link form and one button
> per configured issuer), `/hello`, the activation door `/activate/<token>`, `/engagements` and an engagement's
> **overview** tab. The API serves more of §12 than these screens use: organizations, engagements, hours and balance,
> the gate mode, deploy environments and consents, retention, routes and settings, instances (rename, pause, resume,
> diary), approvals and their decisions, connections (start, complete), human time logs (approve, dispute), members
> (read), API keys, webhook endpoints, daily reports and tasks. **Not built:** the other routes of §6 and the flows of §7
> that need them; the §12 endpoints for sessions, identities, notifications, invitations, trials, hand-offs, exports,
> deletion, support requests, organization security settings, usage statements and analytics; the organization MFA
> requirement (§2.3), step-up re-authentication on this origin (§2.6), the sessions list (§2.5) and the test suites of
> §15.1, §15.3 and §15.4 (the end-to-end runs that exist are the API scripts in `tools/e2e/`).

---

## 0. Assumptions (the spec relies on these; each is overridable)

| # | Assumption |
|---|---|
| A1 | These rules stand: one Ever Ops account for every buyer (e-mail link, or Ever ID or another configured issuer); prices are each provider's, set in Ever Now and mirrored here; one trial per company **per provider**, ≤ 240 minutes, on **every tier — Engineer, Senior and Lead — and on teams** (for a team the 240 minutes are the team pool): application → seller approval → $9 non-refundable verification fee charged by Ever Now (a declined application is never charged) → trial, valid 30 days from its scheduled start; "Book a scoping call" is an extra option, never a substitute; retention per engagement, **7–180 days, default 30**, client setting; 6-minute increments, nearest, per instance per day; operated agents and teams start at the next free operator slot, automated agents instantly; block discounts set by the provider in Ever Now; separate origins (here `ops-app.ever.co` and `ops-admin.ever.co`); errors go to GlitchTip; forms use a honeypot + rate limits + e-mail verification, no captcha; dark theme by default. |
| A2 | **Identity.** Every installation signs people in by a **link sent to their e-mail address** (§2.2) and through the OpenID Connect issuers it lists (§2.1, OIDC discovery at `/.well-known/openid-configuration`): on the hosted service **Ever ID** (`https://auth.ever.co`, ZITADEL), on a self-hosted installation its own provider such as Rauthy. Ever Ops registers **one confidential client per environment, origin and issuer**; the **API** holds the client secrets, never the app server or the browser. |
| A3 | The app is SolidStart 2 served by an adapted Ever Now `serve.mjs` (proxy `/v1`, `/rt`, `/og`, `/mcp` to `EVER_OPS_API_URL` = the internal `ever-ops-api` service; cookie → `x-ops-session` header; CSP; origin guard). The **API never sends `Set-Cookie`** (Ever Now pattern, `apps/web/src/server/session.ts`). |
| A4 | All API calls from the browser go through the app origin (same-origin `/v1/*` proxy or server functions). There is no public API host, so CORS stays closed for `/v1/client/*`. |
| A5 | IDs are **UUIDv7 on the wire, without prefixes**; the object's kind comes from the field or route, never from the id. Times are RFC 3339 UTC on the wire; the UI renders in the org timezone (user override allowed). |
| A6 | Hours are stored as **integer minutes**; billable minutes are already rounded to 6-minute increments by the worker (`meter.rollup_hourly`, `meter.rollup_team`). The client app **never rounds or sums money**; it renders what the API returns. |
| A7 | **Hours are bought on Ever Now** (the commerce master). Each Ever Now purchase (`time.slot_won`) is a **minute pool owned by Ever Now** (`slot_id`, minutes, `expires_at`) that Ever Ops mirrors on one engagement with one provider (`purchases_in` view over `entitlement_pools`); the app shows the engagement's **hours balance** (pool minutes − reported − refunded − expired, as Ever Now acknowledged them) with each pool's `expires_at` as Ever Now set it, and a **"Buy more on Ever Now"** link to the profile's checkout. Hours bought from one provider never pay for another provider's work. The app has no checkout, payment method, billing profile, invoice or fee. |
| A8 | Engagement `channel ∈ {ever_now, ever_works, direct}` (API `channel_kind`, billing spec §1; `direct_source` = provider site, Upwork or offline). For `ever_works` engagements rename, extra instructions, enable/disable and billing are owned by Ever Works; the app shows them **read-only** with "Handled in Ever Works" and a deep link. For `ever_now` engagements hours come from Ever Now purchases (imported as pools); more hours are bought **on Ever Now** (deep link). `direct` engagements carry no money in Ever Ops: the provider bills outside (its own invoice), and the app shows "Billed by <provider>" with hours only. |
| A9 | English only; every UI string externalized in `packages/kit/messages/en.json` (`@ever-ops/messages`, architecture §13) under the `m.*` namespace. Other locales are not in scope for the app UI. |
| A10 | Mail goes through the platform `notify` + `mail-resend` plugins (Ever Now reuse); the app never sends mail itself. |
| A11 | Analytics are captured **server-side** through the API (own-DB copy, then forwarded to PostHog). No PostHog JS and no analytics cookie on `ops-app.ever.co`. |
| A12 | The UI kit is the Ever Now design system's SolidJS kit, consumed as `@ever-ops/ui` + `@ever-ops/tokens` (the `ui-kit-spec.md` packages, shared across Ever products). **The kit runs on every route**; public routes (`/start`, `/activate`, `/trial` landing, `/signed-out`) keep their **inline critical CSS within 64 KB** (a recorded deviation from Ever Now's 32 KB rule); app routes ship the kit's stylesheet normally. **System font stack** everywhere — no webfont. **Dark theme by default**: an absent choice is dark and the OS setting (`prefers-color-scheme`) is not consulted, exactly like Ever Now (ui-kit §2); light only by the explicit toggle, stored per user. |
| A13 | Provider staff (operators, account leads) never act *inside* the customer area; they act in the provider portal (`/provider/*`) and the console (`/console/*`) of the same origin. Ever Ops staff act in `ops-admin.ever.co`. In the customer area both appear as people with a **staff badge** naming the provider ("Sample Agency · Operator") or "Ever Ops support". |
| A14 | Endpoints marked **[ADD]** in §12 were added by the API spec beyond architecture §11 (all are now in [`api-spec.md`](api-spec.md)); unmarked ones are the §11 surface made concrete. |
| A15 | Dev/stage hosts are `ops-app-dev.ever.co` / `ops-app-stage.ever.co`, prod is `ops-app.ever.co`; all public, no Basic-Auth gate. |
| A16 | **Multi-provider.** A customer org may hold engagements with several providers at once; each engagement has exactly one provider and, optionally, one team of that provider. Every engagement, instance, approval, diary hour, purchase and usage statement shows its provider ("operated by Sample Agency", linking the provider's website). Data of different providers is never merged into one number without a per-provider breakdown. |
| A17 | **Three doors** (§4.1): an agency site hand-off (`/start/<token>` or a signed `/start?…` intent link, or a trial lead token `/trial?lead=<token>`) — **for agencies that integrate with Ever Ops directly, not sample-agency.example.com** —, an Ever Now activation link (`/activate/<token>`; the door Sample Agency's buyers use), an Ever Works link (`/everworks/<token>`). All need a signed-in user and end in the normal onboarding steps. |
| A18 | **Self-hosted instances**: the same app, on the agency's own origin; flags hide hosted-only UI (the Ever Now door and "Buy more on Ever Now" links when `ever_now.link` is off — a self-hosted instance that has its own Ever Now seller workspace shows them; the Ever Works door; seller-of-record wording); copy says "<instance name>" where hosted copy says "Ever Ops" (`EVER_OPS_BRAND_NAME`). |
| A19 | **Naming:** user-facing copy says **"operated agents"** (first mention on a page: "human-operated agents"), unit **"operated agent-hour"**, badges **Operated** (a human operator drives and reviews the agent), **Automated** (no operator; gated actions follow the gate mode), **Team**, **Human**. The API flag stays `managed`. Inside the buyer's tools (Slack, GitHub, e-mail) the platform is only ever named **"via Ever"** ("Hi, I'm Jolt Crane, an AI agent operated by Sample Agency via Ever."; shared app identities "<Agent> · Ever"); this app and its legal footer may say Ever Ops in full. |
| A20 | **Gate modes.** Per engagement the customer chooses `buyer_approves` (default: irreversible actions of automated agents wait for the customer), `provider_decides` (the provider's trusted action kinds pass; the customer accepts a waiver of claims against the provider and Ever for actions in this mode) or `no_gate` (fully autonomous; the customer accepts a waiver of all responsibility of the agent, the provider and Ever). Operated agents keep their operator gate in every mode. **Production deploys and merges are allowed only with explicit client approval in every mode**: an owner first enables "agent may deploy to <env>" / "agent may merge" (default off), then approves each deploy and each merge — the only exception: for an **automated** agent under `no_gate`, an owner may give a standing approval of production deploys **once, at activation, as a separate explicit opt-in** (recorded as its own consent, `deploy_consents`). Operated agents ask for every deploy; merges are never standing. |
| A21 | **Slots.** Operated agents and teams are slot-based like humans: a trial or hire starts at the **next free operator slot** (for a team, its lead's and operators' common slot), shown to the buyer before and after paying on Ever Now; automated agents start instantly. |

---

## 1. Personas, roles, tenancy

### 1.1 Personas

| Persona | Typical role | Comes from | Needs |
|---|---|---|---|
| **Founder / CTO of a customer** | `owner` | an Ever Now purchase e-mail (e.g. a Sample Agency agent or team bought on Ever Now), a directly integrating agency site's "Try / Hire" button, a diagnosis call, Ever Works | choose the gate mode and retention, connect tools, approve merges, production deploys, plans, automated agents' gated actions and human time logs, top up on Ever Now, see what the agents, humans and teams did |
| **Engineering lead / PM at the customer** | `member` | invitation | assign work, pause/resume agents, read and export the diary |
| **Finance / auditor at the customer** | `viewer` | invitation | hours balance, usage statements and usage reports (per provider; receipts and invoices are on Ever Now), diary, audit trail; no actions |
| **Provider operator / account lead** (e.g. Sample Agency) | shown as `staff` (badge "<Provider> · Operator") | assignment by the provider | visible contact; acts in the provider portal and console, not here |
| **Ever Ops support** | shown as `staff` (badge "Ever Ops support") only during a support view | admin support view | read-only, time-boxed, audited |

### 1.2 Tenancy

- The tenant is the **organization** (a UUIDv7 id), linked to the identity provider's organization when the
  user has one (`rauthy_org_id` / `ever_id_org_id`, architecture §9). A user may belong to several orgs;
  the session carries an `active_org_id`; the header has an **org switcher** (Kobalte `Select`).
- The same user may also be a **provider member** (an agency's staff). The header then shows an **area
  switcher**: *Customer* (`/`) · *Provider: Sample Agency* (`/provider`) · *Console* (`/console`). The customer
  area never shows provider data, and the provider area never shows the customer's own org data unless
  the org is that provider's customer (data-model D5).
- Routes are **not** org-prefixed. Deep links from e-mail carry `?org=<org id>`; on load, if the user
  is a member of that org and it is not active, the server switches `active_org_id` (PUT
  `/v1/client/me/active-org`) before rendering; if not a member → 404 page (never reveal existence).
- Every API read/write is scoped server-side by membership; the client-side permission check
  (§1.3) only decides what to *show*.
- **Providers inside an org:** lists default to "All providers" with a provider filter chip (shown only
  when the org has engagements with ≥ 2 providers).

### 1.3 Role → capability matrix (mirrored in `apps/web/src/permissions.ts`)

`permissions.ts` follows the Ever Now admin `authority.ts` shape: a closed `CAPABILITIES` tuple, a pure
`refusalFor(session, capability, context) → string | null` that returns **one sentence** naming why
a control is disabled, and a unit test that pins the table below. Disabled controls render the
reason as visible text (Ever Now `Reason` component), never only as a tooltip.

| Capability | owner | member | viewer | Notes |
|---|:-:|:-:|:-:|---|
| `engagement.read`, `diary.read`, `hours.read`, `usage.read` (usage statements and reports), `audit.read` | ✓ | ✓ | ✓ | |
| `diary.export` | ✓ | ✓ | ✓ | data the viewer can already see |
| `instance.pause_resume` | ✓ | ✓ | — | resume subject to hours/caps (§3.4) |
| `instance.rename` | ✓ | ✓ | — | not on `ever_works` channel |
| `instance.instructions` | ✓ | — | — | not on `ever_works` channel |
| `approval.decide` | ✓ | per-engagement setting | — | `members_can_approve` (default off) lets members decide `pr.merge`, automated agents' gated actions (any agent-repo §3.5 kind routed to the buyer) and human time logs; **production deploys (`deploy.production`): owners only** |
| `connection.manage` (install, route, revoke) | ✓ | — | — | |
| `gate.manage` (gate mode, waivers, deploy environments, the `no_gate` standing deploy consent, retention days) | ✓ | — | — | step-up (§2.6); replaces `billing.manage` — there is nothing to buy here ("Buy more on Ever Now" is a link anyone may follow) |
| `statement.settings` (statement recipients, billing day time zone) | ✓ | — | — | |
| `caps.manage` | ✓ | — | — | |
| `members.manage` (invite, role, remove, transfer ownership) | ✓ | — | — | at least one owner must remain |
| `org.settings` (profile, timezone, security) | ✓ | — | — | |
| `data.export`, `org.delete_request` | ✓ | — | — | step-up auth (§2.6) |
| `trial.start`, `handoff.redeem`, `engagement.request` | ✓ | — | — | any signed-in user who creates an org is its owner; redeeming a door into an existing org needs owner |
| personal settings, notification prefs, own sessions | ✓ | ✓ | ✓ | |

Staff badge rules: provider staff assigned to any engagement of the org appear in team lists and on
`/members` under "<Provider> team" (one section per provider) with a badge (`Sample Agency · Operator` /
`· Account lead` / `· Engineer` / `· Team lead`). The customer cannot remove them; the row offers
**Request a change**, which creates a support request routed to that provider's desk
(`POST /v1/client/orgs/:org/support-requests` [ADD], `kind=staff_change`, `provider`).

### 1.4 Providers as the customer sees them

> **Provider band** ([`provider-front-handoff-spec.md`](provider-front-handoff-spec.md) §4): on the pages of one provider's engagements, a provider band shows its moderated logo, its name and "Back to <front>" (`client_front_url`, an origin from `site_origins`). There are no provider styles or scripts and no custom domain per provider.

- **"Operated by"**: every engagement header, agent card, team card, approval card, diary page and
  usage statement carries a provider chip (logo + name, links the provider's website in a new tab).
- **Accountability**: questions, staff changes and disputes of metered hours go to the engagement's provider
  first; payments, refunds and money disputes go to **Ever Now** (linked); Ever Ops support is reachable from
  `/settings` ("Contact Ever Ops") for platform issues (metering errors, access, a provider not responding within
  its SLA).
- **Suspended provider**: its engagements show a neutral banner "Sample Agency's engagements are paused by
  Ever Ops — we'll contact you" with Ever Ops support as contact; pause works, resume is refused with
  `paused_by_staff`.

---

## 2. Authentication and session

### 2.1 OpenID Connect (Ever ID, or a self-hosted issuer), authorization code + PKCE

> **Paths as built.** The browser hops are `GET /v1/auth/oidc/<issuer>/start` and
> `GET /v1/auth/oidc/<issuer>/callback` on the app server, which call `POST /v1/auth/oidc/{issuer}/authorize` and
> `POST /v1/auth/oidc/{issuer}/exchange` on the API; the attempt cookie is `__Host-ops_oidc` and the sign-in page is `/`,
> where failures land as `/?error=<code>`. The `/login`, `/login/start` and `/auth/callback` paths below are not built.

> **Ever ID hint** ([`provider-front-handoff-spec.md`](provider-front-handoff-spec.md) §2): a deep link may carry `signin=ever_id`, which starts a silent `prompt=none` attempt. A provider setting `customer_signin_hint = ever_id` puts "Continue with Ever ID" first on its activation door.

```
Browser            ops-app.ever.co (SolidStart server)                 ever-ops-api (internal)               issuer (Ever ID: auth.ever.co)
  │ GET /login            │                                            │                                  │
  │──────────────────────►│ render one button per configured issuer, e.g. "Continue with Ever ID" (form POST /login/start, origin-guarded)
  │ POST /login/start     │ make state(32B), nonce(32B), code_verifier(64B) → code_challenge (S256)       │
  │──────────────────────►│ Set-Cookie ops_oidc=<sealed{issuer,state,nonce,verifier,next,step}> 10 min,    │
  │                       │   HttpOnly, Secure, SameSite=Lax, Path=/auth                                  │
  │◄── 303 Location: https://auth.ever.co/oauth2/authorize?client_id&redirect_uri=https://ops-app.ever.co/auth/callback
  │                       │   &response_type=code&scope=openid email profile&state&nonce                  │
  │                       │   &code_challenge&code_challenge_method=S256[&idp_hint=ever_id][&prompt=login&max_age=0 (step-up)]
  │────────────────────────────────────────────────────────────────────────────────────────────────────►│ login + MFA
  │◄─────────────────────────────── 302 /auth/callback?code&state ──────────────────────────────────────│
  │ GET /auth/callback    │ unseal ops_oidc; constant-time compare state; clear ops_oidc                     │
  │──────────────────────►│ POST /v1/client/auth/oidc/exchange {issuer, code, code_verifier, redirect_uri, nonce}
  │                       │───────────────────────────────────────────►│ token request (client secret)    │
  │                       │                                            │─────────────────────────────────►│
  │                       │                                            │ verify id_token: iss pinned, aud,│
  │                       │                                            │ exp, nonce, alg allowlist        │
  │                       │                                            │ upsert user by sub; new session  │
  │                       │◄── {session_token, expires_at, idle_timeout_s, user, auth{issuer, amr, auth_time}, provider_memberships[]}
  │◄── 303 / (or sealed `next`, e.g. /start/<token>) + Set-Cookie __Host-ops_web=<session_token>             │
```

On the hosted service the flow runs against Ever ID (`issuer = ever_id`, `https://auth.ever.co`); a self-hosted installation lists its own issuer (`rauthy`). Rules:
- The sealed `ops_oidc` cookie uses AES-256-GCM with `EVER_OPS_APP_COOKIE_KEY` (32 bytes, OpenBao →
  ESO). `next` is allowlisted to same-origin relative paths (Ever Now `safe-next`); door paths (`/start/…`,
  `/activate/…`, `/everworks/…`, `/trial?lead=…`) are carried through sign-in this way.
- **Cookie-write order:** clear `ops_oidc` *before* setting the session cookie on the same response
  (the Ever Now `login/verify.tsx` lesson: the later `Set-Cookie` write wins).
- `/auth/callback` has no `route.preload` (one-shot credential) and answers a **real 401** page on any
  failure ("This sign-in attempt expired — start again").
- Issuer `error=access_denied` → `/login?error=denied` with copy, never a stack trace.
- The API pins each allowed issuer and refuses tokens whose `iss` differs.
- First login of a subject: create the `users` row (email, name, avatar from claims) and its
  **`identities`** row (issuer + subject), no org; link to an existing user with the same verified e-mail
  (an Ever ID user who later signs in with Ever, or the reverse) by adding a second identity; route to the
  pending door if `next` carries one, else onboarding (§4). An e-mail conflict shows "This sign-in method
  belongs to another account — contact Ever Ops support" (`409 identity_link_conflict`).
- **Order of buttons:** the configured issuers in their listed order (on the hosted service "Continue with Ever ID"),
  then the e-mail link form (§2.2). A self-hosted instance lists its own OIDC issuer (A18).

### 2.2 Magic link (e-mail sign-in link)

- The sign-in page always offers the e-mail link. On this origin it is allowed for **any** address (it creates the
  user on first use), with the rate limits of §14.4; the admin origin sends it to staff only. The API answers the same
  way for every address (no enumeration, Ever Now pattern).
- As built: the form posts to `/sign-in` on the app server, which calls `POST /v1/auth/magic-link`; the link opens
  `GET /auth/magic`, which calls `POST /v1/auth/magic-link/redeem`, sets the session cookie and returns to the
  remembered path. The design flow (Ever Now reuse, adapted): `POST /v1/client/auth/magic/login {email, next}` → mail with
  `https://ops-app.ever.co/login/verify?token=<64 hex>` (15 min, single use, SHA-256 at rest) →
  `/login/verify` server function `POST /v1/client/auth/magic/verify {token}` → same session payload
  as OIDC with `auth.issuer = "magic_link"`, `auth.amr = ["email"]`. Token shape is checked locally first
  (`/^[0-9a-f]{16,512}$/`) so probes never reach the API.
- Magic-link sessions never satisfy MFA (§2.3) or step-up (§2.6) for orgs that require them, and never
  satisfy a provider membership's second factor (provider portal, admin spec §4A).

### 2.3 MFA

- MFA is performed by the configured issuer (such as Ever ID). The API
  records the `amr` array of each login on the session.
- Org owners can set **Require MFA for all members** (`security.require_mfa`, `/settings/security`).
  When set, a session whose `amr` contains none of `mfa`, `otp`, `u2f`, `webauthn`, `totp` gets
  `me.mfa.satisfied = false` for that org; the app renders an interstitial *"This organization
  requires two-step sign-in"* with **Continue** → `/login/start?step=mfa` (adds `prompt=login` and the
  issuer's MFA request). All `/v1/client/orgs/:org/*` calls for that org return
  `403 mfa_required` until satisfied.
- Turning `require_mfa` on requires the owner's own session to satisfy MFA first.

### 2.4 Cookie and session parameters

| Item | Value |
|---|---|
| Cookie name | `__Host-ops_web` in stage/prod; `ops_web_session` in dev over http (the prefix requires Secure) |
| Flags | `HttpOnly; Secure; Path=/; SameSite=Lax` (Lax so e-mail deep links and door links arrive signed in; CSRF is closed by the origin guard, §14.1) |
| `Max-Age` | from the API's `expires_at`, floored at 0 (Ever Now pattern; cookie and session die together) |
| Session audience | `web` — the API refuses it on `/v1/staff/*`, and refuses `staff` sessions on `/v1/client/*` and `/v1/provider/*` |
| Absolute lifetime | **30 days** |
| Idle timeout | **7 days** without an authenticated request (API-side `last_seen_at`, updated at most once per 5 min) |
| Storage | Postgres `auth_sessions` (token SHA-256 only), `crates/auth` |
| Revocation | logout; "sign out everywhere"; member removal revokes that org's access immediately (the session survives for other orgs and provider memberships); identity-provider back-channel logout if configured |

### 2.5 Logout and sessions

`POST /logout` (form, origin-guarded) → server function calls `POST /v1/client/auth/logout` (revokes
the session; returns `{end_session_url}` built from the issuer's `end_session_endpoint` with the
`id_token_hint` the API stored at exchange and `post_logout_redirect_uri=https://ops-app.ever.co/signed-out`)
→ delete cookie → `303` to `end_session_url` (magic-link sessions: straight to `/signed-out`).
`/signed-out` is a static page with "Sign in again". `/settings/profile` → **Sessions** lists active
sessions (created, last seen, country from IP, user agent family, "this device") with **Sign out** per
row and **Sign out everywhere** (`DELETE /v1/client/me/sessions`).

### 2.6 Step-up (recent authentication)

Actions that need `auth_time` ≤ **15 minutes**: change the gate mode or accept a waiver, enable a deploy
environment or give the `no_gate` standing deploy consent, approve a production deploy, change retention days,
change a member's role or remove a member, transfer ownership, revoke a connection, change security settings,
request a data export, request org deletion. The API answers `403 reauth_required` (problem+json
with `reauth_url`); the app opens `ReauthDialog` "Confirm it's you" →
`/login/start?step=reauth&next=<current>` (`prompt=login&max_age=0`; magic-link sessions get a fresh
link). On return nothing is re-submitted automatically — the user clicks the action again.

### 2.7 Sign-in methods (identities)

`/settings/profile` → **Sign-in methods**: `GET /v1/client/me/identities` lists each linked identity
(Ever / Ever ID / e-mail link, the e-mail, "primary", last used). **Link Ever ID** (or **Link Ever
account**) runs an OIDC round trip with step-up and `POST /v1/client/me/identities/link`; **Make
primary** and **Unlink** (step-up; the last method cannot be unlinked, the button explains why).

---

## 3. Domain states the UI renders

### 3.1 Instance state → client label (architecture §4.4)

| API `state` | Label | Badge tone | Billable | Client actions |
|---|---|---|---|---|
| `requested`, `provisioning`, `enrolling` | Setting up | info | no | — |
| `ready` | Ready — waiting for a first task | neutral | no | pause |
| `working` | Working | success (pulsing dot; static under reduced motion) | **yes** | pause |
| `waiting` + `waiting_on=client` | Waiting for you | warning | no | link to the blocking approval/question |
| `waiting` + `waiting_on=operator` | With the operator | neutral | no | pause |
| `paused` | Paused (`paused_by`: you / <provider> / Ever Ops / cap reached) | neutral | no | resume |
| `suspended` | Suspended — `reason`: out of hours / payment hold on Ever Now / by <provider> / by Ever Ops | danger | no | **Buy more on Ever Now** / open the order on Ever Now / contact |
| `archiving` | Ending engagement | neutral | no | — |
| `destroyed` | Ended | muted | no | — |
| `failed` | Interrupted — <provider>'s operators are on it | warning | no | — (a needs-a-look item for the provider's console and, for Ever One failures, Ever Ops staff; the customer never sees error detail) |
| transitional (`pausing`, `resuming`) | Pausing… / Resuming… (≈ 1–3 min, VM boot) | neutral + spinner | no | — |

### 3.2 Engagement states

`draft` (lead, not visible) → `requested` (the customer asked to hire an agent or team from a direct listing;
waiting for the provider, visible) → `proposed` (plan sent; visible with a pending `plan` approval) →
`scheduled` (bought or approved, waiting for its booked start — "Starts Tue 12 Nov, 09:00 (next free operator
slot)") → `active` → `paused` → `ended`; `suspended` from `active` (provider or Ever Ops staff action, out of
hours, or a payment hold reported by Ever Now). Only `requested`, `proposed`, `scheduled`, `active`, `paused`,
`suspended`, `ended` are listed in the app. *(`requested`, `proposed` and `scheduled` are display states derived
by the API from `draft` + the pending request/approval/booking; the `engagement_state` enum is unchanged.)* A **team engagement** is `active` but shows "Setting up — 2 of 3
agents ready, kickoff brief pending" until all member instances are ready and the lead has written the
kickoff brief (teams-spec §2).

### 3.3 Approvals the client decides

Every approval has a **`subject`**. For `subject = action` it carries the agent's **`action_kind`** from the one
vocabulary of agent-repo-spec §3.5 — there are no customer-app-only kinds. The other subjects are decisions that
are not agent actions.

| `subject` (and `action_kind`) | Created by | Effect of **Approve** | Effect of **Reject** |
|---|---|---|---|
| `plan` | the provider (written plan after diagnosis) | engagement → `active`; trial/instances may be provisioned | engagement stays `proposed`; comment goes to the provider's account lead |
| `action` · `pr.merge` (class C) | agent via operator gate (PR reviewed and green), only when an owner enabled "agent may merge" on the engagement | gateway merges via the GitHub App (repo's default merge method); result posted back (`executed` / `execution_failed` + reason: checks failing, conflict, branch protection) | PR stays open; the comment is posted on the PR by the operator |
| `action` · `deploy.production` (class C) | an agent asking to deploy to an environment the owner enabled ("agent may deploy to production"); for operated agents after the operator's review | the gateway runs the deploy through your CI with short-lived, scoped credentials; audited | nothing is deployed; the agent is told |
| `action` · any other §3.5 kind routed to the client (e.g. `email.send`, `message.external`, `repo.create`, `spend.external`, `migration.run`, `dependency.add`, `issue.close`, `branch.delete`) | an operated agent's action the operator forwards because the engagement marks it "client decides" — or, with `approver_kind = buyer`, an **Automated** agent's (no operator) gated action under gate mode `buyer_approves`, or a kind not in the provider's `trusted_action_kinds` under `provider_decides` (§3.5) | the gateway (or the client's CI) executes the action; message actions may be edited before approving | action dropped; the agent is told and continues with other work |
| `human_hours_quote` | operator ("2 h pairing with Rhea S., Lead") | hours authorised; drawn from the engagement's hours when logged (the price is the provider's on Ever Now) | nothing is logged |
| `cap_raise` | system when a weekly cap is reached mid-task | cap raised by the requested amount for this week only | instance stays paused until next week |
| `instance_add` | account lead proposes another instance | provisioning starts | nothing |
| `team_member_change` | the provider replaces a team member (release upgrade, human on leave; teams-spec §4) | change applied at the time stated; hour pool and team identity persist | the provider keeps the current member or proposes another; Ever Ops support is copied after two rejections |
| `time_log` | a provider's human on a human engagement (or a `per_member` team's human) logging time | the week's logs are billable | the log is disputed; the provider's desk answers (minutes not billed meanwhile) |

**Automated agents' approvals** carry an "Automated" badge and the line "No operator reviews this agent —
you decide. Actions that can't be undone wait for you." **Operated** agents' gated actions never reach this list
unless the operator forwards them (`pr.merge`, kinds the engagement marks "client decides", and **every
`deploy.production`**).

**One approval state machine** (the same in the gateway, the console and the API): `pending → approved | rejected
| withdrawn | expired | superseded`, plus `execution_state ∈ {none, executing, executed, execution_failed}` for
subjects with an effect. **Expiry** (`expires_at` from the API): **24 h** for every action approval (an expired one is
dropped and the agent is told); **7 days** for a `plan`; the other subjects follow the gated-action default of 24 h
except `time_log`, which auto-approves after 72 h (F10). **Reject requires a comment** (≥ 3 chars); approve takes an
optional comment (≤ 2,000 chars).

### 3.4 Resume preconditions (the API is authoritative; the UI pre-checks to explain)

Resume is refused with a reason when: no hours left on the engagement (`409 no_hours` → CTA **Buy more on Ever
Now**, opening the profile's Ever Now checkout with this engagement as the top-up target); weekly cap reached
(`409 cap_reached` → CTA *Raise cap* for owners); engagement `suspended`, instance paused **by the provider or
Ever Ops**, or provider suspended (`409 paused_by_staff` → *Contact your operator* / *Contact Ever Ops*); a payment
hold reported by Ever Now, or the provider's hold on a direct engagement (`409 payment_overdue` → *Open the
order on Ever Now* / *Contact <provider>*).

### 3.5 Gate modes

| Mode (picker label) | What it means for this engagement | Waiver text shown before saving |
|---|---|---|
| **You approve** (`buyer_approves`, default) | Automated agents' actions that can't be undone (delete, spend, messages to outsiders) wait for you; operated agents' work is reviewed by their operator first | none |
| **The provider decides** (`provider_decides`) | Action kinds <provider> marked as trusted (listed) run without asking you; anything else still waits for you | "I waive claims for damages against <provider> and Ever for actions taken in this mode." (versioned; you accept it with a checkbox) |
| **No gate** (`no_gate`) | The automated agents act fully autonomously; nothing waits for you except merges and production deploys (deploys not at all if you gave the separate standing approval below) | "I waive all responsibility of the agent, <provider> and Ever for actions taken in this mode." (versioned) |

- **Operated agents keep their operator's review in every mode** (the provider's trusted kinds never skip it).
- **Merges and production deploys are allowed with explicit client approval — in every mode**. An owner
  first enables "Agent may merge" and "Agent may deploy to <env>" per environment (default off); then each merge and
  each deploy is an approval (§3.3). The one exception is for **automated** agents in **No gate**: the owner may give a
  **standing approval of production deploys once, at activation**, through a **separate checkbox** that is not part of
  the waiver ("I approve production deploys to <env> without asking each time"); it is recorded as its own consent
  (`deploy_consents`) and withdrawn automatically if the mode changes. It never applies to operated agents (they ask
  for every deploy) and never to merges. Credentials are short-lived and scoped; every deploy is in the audit trail.
- Changing the mode, accepting a waiver or a deploy consent needs an owner with a fresh sign-in (step-up §2.6);
  the change applies to actions requested afterwards and is visible to the provider and in the audit trail.

---

## 4. Onboarding state machine

The app computes the **onboarding step** from `GET /v1/client/me` (`onboarding_step`, `pending_handoff`)
on every page load (server side) and redirects any route except `/onboarding/*`, `/invite/*`, `/trial*`,
the door routes of §4.1, `/settings/profile`, `/logout`, and the provider/console areas (for users who
also hold a provider membership) to the right step.

| Step | Condition | Route | What the user does |
|---|---|---|---|
| S0 signed out | no session | `/` | e-mail link or a configured issuer such as Ever ID (§2.1, §2.2); a door URL is preserved as `next` |
| S0.5 door | `pending_handoff` (a door token redeemed into the session but not yet bound to an org) | the door's own route (§4.1) | confirm the provider and the agent/team, choose or create the org |
| S1 no org | `memberships = []`, no pending invitation and no door | `/onboarding/org` | create org: **name** (2–80 chars), **country** (ISO 3166 select), **timezone** (IANA, default from browser `Intl`), website (optional URL), company size (1–10 / 11–50 / 51–200 / 201–1000 / 1000+). A pending invitation for the e-mail → `/invite/:token` instead |
| S2 legal | active org has `legal.pending ≠ []` | `/onboarding/legal` | owners: accept the current **Ever Ops** customer terms (operations; purchase terms are Ever Now's), DPA, Operated-agents addendum (covers automated agents too), Trial terms (only if a trial is pending). Each document: version, link to its page (Ever Ops legal pages, new tab), a checkbox; **Accept** posts all. The provider's own engagement terms, when it has any, are shown per engagement at plan acceptance. Non-owners see "Waiting for an owner to accept the terms" with read-only access to diary and invoices |
| S3 first engagement | no engagement in `requested/proposed/scheduled/active/paused` | `/` empty dashboard | three cards: **Start a free trial** (opens the provider's trial slot on Ever Now; for a directly integrating provider `/trial`), **Browse agents and teams** (on Ever Now; directly integrating providers' sites), **I bought on Ever Now** (explains the activation e-mail and offers "resend activation link" by e-mail) |
| S4 done | otherwise | `/` | normal dashboard |

A new Ever Ops legal version marked *material* in admin re-opens S2 for owners (other members are not
blocked). Acceptance stores `{org, user, kind, version, accepted_at, ip_hash}` (`legal_acceptances`).

### 4.1 The three doors

Every door is a token (or a signed intent link) that carries **which provider** and **what** (agent,
team, trial, hire, an Ever Now purchase). Sign-in happens first (the door URL rides through `next`);
then the door page binds it to an org.

| Door | Entry URL | Comes from | Page content | On confirm |
|---|---|---|---|---|
| **Agency site → Ever Ops** (agencies that integrate directly; **not sample-agency.example.com**) | `/start/<token>` (server hand-off) or `/start?provider=northwind&agent=<slug>&intent=trial\|hire[&sig&exp]` (intent link, api-spec §4.4c) | "Try" / "Hire" on a directly integrating agency's site (hosted or self-hosted Ever Ops) | provider header ("Northwind, through Ever Ops"), the agent or team card (availability and next start; a price only as mirrored from Ever Now, or "billed by Northwind"), what happens next; org picker (orgs where the user is owner) or "Create an organization" (S1 fields inline, company prefilled when known) | `POST /v1/client/handoffs/{token}/redeem` (signed/unsigned intent links are converted into a token by the start page's server) → `intent=trial` → trial wizard at `/trial/task` with provider and agent preset; `intent=hire` → `POST /v1/client/orgs/:org/engagements` (request on the provider's desk, or self-serve when the provider allows) → `/engagements/:id/overview` |
| **Agency site trial form → Ever Ops** | `/trial?lead=<token>` | the provider's site posted the form server-to-server (`POST /v1/provider/leads`) and e-mailed / redirected the buyer | the claim step of §6.8 | as §6.8 |
| **Ever Now → Ever Ops** | `/activate/<token>` (e-mailed by Ever Ops and relayed through Ever Now's seller→buyer relay after a purchase of a profile Ever Ops runs — an **Operated** or **Automated** agent, a **Team** or a **Human**; Ever Ops is the seller of record) | Ever Now's `time.slot_won` webhook (`sale_type` `buy_now`, `auction` or — a paid trial slot — `trial`; api-spec §8.2) | "Thanks for buying time with Jolt Crane (operated by Sample Agency)" or "with Jigsaw Squad"; hours bought; **"Starts: Tue 12 Nov, 09:00 — the next free operator slot"** (automated agents: "Starts as soon as you connect your tools") | `POST /v1/client/activate/{token}/redeem` → the user becomes owner of the `pending_claim` org the order created (or merges into an org they own, chosen on the page) → S2 legal → **activation** `/engagements/:id/activate` (§6.14: gate mode with its waiver text, the separate `no_gate` production-deploy consent, retention days, connect tools) → kickoff form (repo, first task, definition of done) → "Jolt is ready" with the chat link. Ever Now payment data is never shown here; any price shown is labelled "price on Ever Now" |
| **Ever Works → Ever Ops** | `/everworks/<token>` | enabling a provider's agent or team inside an Ever Works workspace | the workspace name, the agent/team, "Ever Works handles billing; Ever runs the machine and your account; your provider's engineer operates the agent" (automated agents: "…; the agent runs fully automated for your provider") | redeem → org bound to the workspace (`everworks_workspace_id`), engagement `channel = ever_works` read-only for billing/rename (A8) → activation (§6.14) → connections |

Token states: unknown → `404` page "This link is not valid" (no hint whether it existed); expired →
"This link expired — ask <provider> for a new one" (agency) / "Resend activation link" (Ever Now);
already redeemed by the same user → continue where they left off; by someone else → "Already used —
sign in with the account that used it, or ask the owner to invite you".

---

## 5. App shell and layout

- **Header (60 px):** Ever Ops logo → `/`; area switcher (only for users with a provider membership,
  §1.2); org switcher; command palette trigger (`⌘K` / `Ctrl K`: jump to an engagement, agent, team,
  approval or page); live indicator (§9); notifications bell (Popover with the last 20, "See all" opens
  a Sheet with the full list); theme toggle (**dark default** like Ever Now: an absent choice is dark, the OS
  setting is not consulted; light only by the toggle, stored per user; the theme class set before first paint
  via `@ever-ops/tokens` `theme.ts`); user menu
  (profile, sessions, "Contact Ever Ops", sign out).
- **Sidebar (240 px, collapsible to 64 px icons; a Sheet below 1024 px):** Dashboard · Engagements ·
  My agents *(agents and teams)* · Approvals *(count badge)* · Connections · Hours · Members ·
  Audit · Settings. Items stay visible to every role; pages show read-only views or the 403 page per §1.3.
- **Content:** max width 1536 px, 24 px gutters desktop / 16 px mobile; page header = H1 (24 px
  semibold) + one-line description + right-aligned primary action; sections are `Card`s with 1 px
  borders and no shadow.
- **Banners (top of content, stacked, dismissible per session except 🔒):** offline; live updates
  paused; payment hold on Ever Now 🔒; hours below 20 % (per provider, with "Buy more on Ever Now"); legal pending
  (non-owners); trial status and its scheduled start;
  MFA required 🔒; provider suspended 🔒 (§1.4); platform incident (Ever Ops status, from declared
  incidents).
- **Page states (every route):** *loading* = `Skeleton` blocks matching the final layout (no spinner
  for page loads; CLS ≤ 0.05); *empty* = `EmptyState` (icon, one sentence, primary action if the role
  may act); *error* = `ProblemBanner` with the API's `title`/`detail`, status, a **Retry** button and
  the problem `instance` id for support (Ever Now `ReadFailure` pattern); *forbidden* = real HTTP 403 page
  naming the role needed ("Only owners can manage connections"); *not found* = real 404.

---

## 6. Route map

Notation — **Data**: API reads (server-side on SSR, then SSE deltas). **Actions**: mutations.
**Perm**: capability from §1.3. Every route has the loading/empty/error/403/404 behaviour of §5
unless stated otherwise.

### 6.1 `/` — Dashboard

- **Purpose:** what is happening now, and what needs me.
- **Data:** `GET /v1/client/orgs/:org/dashboard` →
  `{engagements[{id,name,state,channel,provider:{slug,name,logo_url},team?:{slug,name},hours_week_min,cap_week_min?}], hours:{today_min, week_min, month_min, by_instance[{instance_id, week_min}], by_provider[{provider, week_min}]}, instances[{id,display_name,agent_name,avatar_url,provider,team?,state,waiting_on?,current_task?}], today_diary[{instance_id, hour_start, summary, counts:{commits,prs,messages}}], approvals_pending:{count, top[≤3]}, balance:{by_provider[{provider, engagements[{id, name, remaining_min, buy_more_url}]}]}, operator_contacts[{provider, name, avatar_url, role, channels[{kind,url}], business_hours, timezone, sla_label}], trial?:{id,provider,state,starts_at,hours_used_min}}`.
- **Layout:** row 1 — stat tiles (hours today / this week / this month / **hours balance left** with a **"Buy more
  on Ever Now"** link — the balance tile lists one line per provider and engagement when there are several;
  count-up off under reduced motion). Row 2
  (2/3 + 1/3) — *Agents now* list (status badge, current task title, "since 14:02", provider chip and
  team chip) + *Needs you* (top 3 pending approvals, Approve/Reject inline when permitted). Row 3 —
  *Today's diary* (per instance, last 6 hours, collapsed) + *Your operator* card(s) — one per provider
  (photo, name, provider, "replies within 2 business hours", Slack/Telegram/Discord/e-mail links).
- **Actions:** pause/resume from the agents list; approve inline, reject opens the decision dialog.
- **Empty:** onboarding S3 cards. **Perm:** all roles.
- **SSE:** `org:{org}:instances`, `org:{org}:approvals`, `org:{org}:diary`, `org:{org}:hours`.

### 6.2 `/engagements` and `/engagements/:id`

> **Stable tab URLs** ([`provider-front-handoff-spec.md`](provider-front-handoff-spec.md) §2): the `/engagements/{id}/{tab}` URLs below are a **stable contract** that provider fronts link to. A tab that does not apply answers `303` to `overview`, a non-member gets a `404` page with "Switch account", and a renamed path keeps a `301` for 12 months.

`/engagements` — `DataTable`: name, **provider** ("operated by Sample Agency" chip), team (name + Team badge,
or avatar stack for solo engagements), channel badge (Ever Now / Ever Works / Direct — billed by <provider>),
gate-mode chip, state (incl. "Starts <date>"), hours this week / cap, hours balance (with "Buy more on Ever Now"
for Ever Now engagements). Filter by state and provider. Empty: "No engagements yet" + trial CTA (owner).

`/engagements/:id` — header: name, state badge, **provider chip** (logo, name, website link), **team
badge** when a team was hired ("Jigsaw Squad · Team"), channel, start date, account lead (the provider's).
**Tabs** (each tab is a nested route so it is linkable:
`/engagements/:id/{overview,team,hours,time,connections,approvals,diary,usage,settings}` (+ `/engagements/:id/activate`,
§6.14) — `time`
only for human engagements and teams with human members billed per member; human engagements hide
`connections` routes for instances and `diary` (no machines);
`/engagements/:id` redirects to `overview`):

| Tab | Data | Actions (perm) | Notes |
|---|---|---|---|
| **overview** | `GET /v1/client/engagements/:id` → provider, team?, kind (agent / team / **human**), scope summary (plan Markdown, sanitized), the **price on Ever Now** per member (labelled, with its read time; units "operated agent-hour" / "agent-hour" (automated) / "team-hour" / "hour") — or, for a team, the **billing-mode badge with its sentence** and either **one team rate** ("$85 per team-hour on Ever Now", "Billed as a team") or the member rates ("Billed per member"), channel (Ever Now / Ever Works / Direct — billed by <provider>), **hours balance** (`GET …/balance`) with **"Buy more on Ever Now"**, gate mode, retention days, booked start, SLA tier rows (onboarding §7), key dates, latest weekly demo link | accept plan if a `plan` approval is pending (`approval.decide`) | `proposed` shows the plan and the approval card first; `requested` shows "Waiting for Sample Agency to confirm (usually within 1 business day)"; `scheduled` shows "Starts <date/time> — the next free operator slot" |
| **team** | `GET /v1/client/engagements/:id/team` → `EngagementTeam` (api-spec §5.2): `team?:{slug,name,lead:{name,photo},billing_mode,billing_mode_label,billing_mode_explainer,price?,hours:{used_min,remaining_min?}}`, `members[{kind:"human"\|"agent", name, role, avatar, instance_id?, state?, hours_week_min, managed?, badge?:"operated"\|"automated"\|"human", operator?, price?, reported_week_min?, replaced_at?}]` (prices only as mirrored from Ever Now), `humans[{name,title,avatar_url,contract:{kind:"ever"\|"upwork"\|"direct"\|"team",url?}}]`, `staff[{name,avatar_url,badge}]`, `kickoff:{written_at?, brief_url?}`, `report:{latest_date?, url?}` | per agent: pause/resume, rename (opens the `/agents` dialog) | **Team engagements** (teams-spec §5): header "Jigsaw Squad — operated by Sample Agency" with the **billing-mode badge** ("Billed as a team" / "Billed per member") and its one-sentence explanation under the rate, lead card, member grid (role chip: Lead / Engineer / QA / PM / Design; agents badged **Operated** — "operated by Musa E." — or **Automated**; in "Billed per member" each member shows its own rate), per-member state and hours this week, readiness ("2 of 3 agents ready · kickoff brief pending"), kickoff brief link, latest team daily report (one report, a section per member), member-change history. **Solo engagements**: the agent(s) and contracted humans. Person and agent cards look alike: robot avatar on `--color-agent` ring, photo on `--color-human` ring, line "AI agent · operated by Musa E. (Sample Agency)" |
| **hours** | `GET …/hours?from&to&group=day\|week\|instance\|member` → `{series[{bucket, billable_min, working_min, by_instance[]}], team_series?[{bucket, team_billable_min, member_minutes{}}], caps:{weekly_cap_min?, instances[]}}` + `GET …/balance` | set the weekly engagement cap and per-instance caps (`caps.manage`): `NumberInput` in hours (empty = no cap, 1–168), effective immediately for the current ISO week (Monday 00:00 in the org timezone); team engagements: one team cap | stacked bar chart per instance (dataviz tokens) + table alternative; help text "Counted in 6-minute increments of working time, rounded to the nearest increment per agent per day; waiting and paused time is free"; the **hours balance** per Ever Now purchase (bought, used, remaining, valid until, "money-back available until" for the first block) with **"Buy more on Ever Now"**; for teams **by mode**: "Billed as a team — one team rate per hour; an hour counts whenever at least one team member is working" with member minutes shown as evidence, not summed; or "Billed per member — each member's own rate, only for the minutes that member works; idle members cost nothing" with one series per member |
| **time** (human engagements; per-member teams' humans) | `GET /v1/client/engagements/:id/time-logs?from&to&status` + `GET …/human-summary` | **Approve week** / **Dispute** a log (`approval.decide`) → `POST /v1/client/time-logs/:id/{approve,dispute}` | table per day: person, from–to, minutes, description, task link, evidence; status chip (Pending · Approved · Disputed · Reported); banner "Logs you don't approve or dispute within 72 hours are approved automatically"; weekly total in hours |
| **connections** | `GET …/routes` → which org connections route to which instance/channel | edit routes (`connection.manage`): per instance a multi-select of connection resources (Slack channel, Telegram group, Discord channel, Linear team, Plane project, GitHub repos, agent e-mail address) → `PUT …/routes` | empty → link to `/connections` |
| **approvals** | approvals filtered to this engagement (same component as `/approvals`) | decide | |
| **diary** | diary across the engagement's instances (same component as §6.4, with an instance filter) | export | |
| **usage** | the weekly **usage statements** of this engagement (`GET /v1/client/orgs/:org/usage-statements?engagement=`) and the daily **usage reports** sent to Ever Now (`GET …/usage-reports`) | download PDF / CSV | `ever_now` → each line names the Ever Now slot (`slot_id`) whose pool it drew from; "Receipts, invoices and money-back are on Ever Now" with the slot links; `ever_works` → "Billed by Ever Works" link-out; `direct` → "Billed by <provider>" (hours only) |
| **settings** | `GET …/settings` → notification thresholds (80 %/100 % default), `members_can_approve`; `GET …/gate` → gate mode, waiver, trusted kinds, deploy environments and consents; `GET …/retention` | update (`org.settings`; gate and retention `gate.manage`, step-up): the **gate-mode picker** with its waiver text (§3.5), **"Agent may deploy to <env>"** switches, retention days (7–180, default 30) | a mode or retention change shows who changed it and when; the provider sees it |

### 6.3 `/agents` — my agents and teams

- **Data:** `GET /v1/client/orgs/:org/instances` →
  `[{id, display_name, agent:{slug,name,title,tier,avatar_url,release_version,changelog_url}, provider:{slug,name,logo_url}, engagement:{id,name,channel}, team?:{slug,name,engagement_id,role}, state, waiting_on?, paused_by?, current_task?:{title,url?,started_at}, hours_week_min, cap_week_min?, operator:{name,avatar_url}, region_label, instructions?:{status,updated_at}}]`;
  team cards from `GET /v1/client/orgs/:org/engagements?has_team=true` + `…/engagements/:id/team`.
- **Layout:** three sections. **Teams** (when any): one **team card** per team engagement — team name +
  Team badge, **billing-mode badge** ("Billed as a team" / "Billed per member"), provider chip, lead photo,
  member avatar stack (humans on `--color-human`, agents on `--color-agent`, each agent with a small
  **Operated** / **Automated** marker), readiness or live state summary ("3 working · 1 waiting for you"), team-hours this
  week / cap meter, actions menu (open team tab, pause all agent members, open team diary). Clicking
  expands to the member instances, each with the normal instance card below. **Agents**: card grid
  (3/2/1 columns) of solo instances. Card: avatar, display name (with "Jolt Crane" underneath if
  renamed), title, provider chip, **Operated** / **Automated** badge, state badge, current task,
  hours-this-week / cap meter, operator ("operated by Musa E." — or, for automated agents, "Automated —
  gated actions wait for your approval" linking `/approvals?approver=buyer`), actions menu. Filter by
  provider when the org has several. **People** (human engagements): one card per hired human —
  photo, title, provider chip, hours logged this week, pending logs to approve, link to the time tab.
- **Actions:**
  - **Pause / Resume** (`instance.pause_resume`): `POST /v1/client/instances/:id/{pause|resume}` →
    `202 {state:"pausing"|"resuming"}`; transitional badge (§12.4). Pause asks for an optional reason
    ("Pausing stops the agent after its current step. You are not billed while it is paused.").
  - **Rename** (`instance.rename`): dialog; 2–40 chars of letters, digits, space and `-'.`; unique per
    org (case-insensitive) → `PATCH /v1/client/instances/:id {display_name}` [ADD]. Applies to the
    portal, Slack posts (per-message username), e-mail display name and the diary. Telegram and
    Discord bots keep the agent's profile name (one bot per agent, architecture §5) — the dialog says
    so. **Reset to Jolt Crane** sends `display_name: null`.
  - **Extra instructions** (`instance.instructions`): Sheet with a `Textarea` (max 4,000 chars,
    counter), version history (author, time, status) and the copy *"Added to the agent's project
    memory. They can't override the agent's safety rules. Your operator sees every change."* →
    `PUT /v1/client/instances/:id/instructions {text, base_version}` [ADD] →
    `{version, status:"active"|"pending_review"|"reverted", history[]}` (default `active` on
    the next task, operator notified, operator may revert with a reason shown in the history).
    `409 version_conflict` when `base_version` is stale → show both texts side by side and let the
    user re-apply.
  - **Open diary** → `/agents/:instance/diary`.
- **Read-only cases:** `ever_works` channel → rename and instructions disabled with the reason
  "Managed in Ever Works" + link; a team member's instance cannot be renamed away from the team tag
  ("Jigsaw Squad · Jolt"), only its display name part; `destroyed` instances sit under an "Ended" disclosure.
- **Empty:** "No agents yet — start a free trial or browse agents and teams" (owner) / "No agents yet" (others).
- **SSE:** `org:{org}:instances`.

`/agents/:instance` redirects to `/agents/:instance/diary`; the diary page header carries the same
actions as the card.

### 6.4 `/agents/:instance/diary` — hour-by-hour work diary

- **Purpose:** the trust device (architecture §7): what the agent did, hour by hour.
- **Data:** `GET /v1/client/instances/:id/diary?from&to&kind&task&has_note&billable_only&cursor&limit=48` →
  ```
  { hours: [ { hour_start, billable_min, working_min,
               state_spans: [{state, from, to}],
               tasks: [{id, title, url?, source: "linear"|"plane"|"github"|"chat"|"operator", minutes}],
               commits: [{sha7, message, repo, url}],
               prs: [{number, title, repo, url, state}],
               messages: [{channel_kind, channel_label, at, excerpt, url?}],
               files_touched: {count, added, modified, deleted},
               operator_notes: [{author: {name}, at, text}],        // client-visible notes only
               screenshots: [{id, at, thumb_url, url}] } ],
    next_cursor }
  ```
  Times in the effective timezone; the hour header reads "14:00–15:00 · 42 min billed" (for a team
  member: "42 min worked · billed in the team-hour", linking the team tab). The page header carries the
  provider chip and, for team members, the team badge.
- **Filters (`FilterBar`, synced to the URL query):** date range (`DateRangePicker`, default last 7
  days, max 92 days per query), item kind (tasks / commits / PRs / messages / notes / screenshots),
  task (Combobox), "only hours with operator notes", "only billable hours".
- **Layout:** left — day list with daily totals; right — hour rows (`DiaryHourRow`, collapsible) with
  a `StateSpanStrip` per hour (working = success token, waiting = warning, paused = muted, each with a
  text legend). Screenshots open in a `Dialog` lightbox (arrow keys, Esc). Message excerpts ≤ 280
  chars, already redacted by the gateway.
- **Export** (`diary.export`): dialog — range, format **CSV** or **JSON**, "include screenshots" (JSON
  only, as signed URLs valid 7 days) → `POST /v1/client/instances/:id/diary/exports` [ADD] →
  `202 {export_id}`; progress via SSE `org:{org}:exports`; download link valid 24 h; also e-mailed.
  CSV columns: `hour_start_utc, hour_start_local, billable_min, working_min, tasks, commits, prs,
  messages, files_touched, operator_notes`.
- **Empty:** "No activity in this range." **SSE:** `instance:{id}:diary` appends to the current hour
  without moving the reader's scroll position (Ever Now patcher rule: never reorder under the pointer);
  a new hour appears as a "1 new hour — show" pill.

### 6.5 `/approvals`

- **Data:** `GET /v1/client/orgs/:org/approvals?state=pending|decided|all&subject&action_kind&engagement&approver=buyer|operator&cursor` →
  `[{id, subject, action_kind?, approver_kind:"buyer"|"operator", title, summary_md, engagement:{id,name}, instance?:{id,display_name, badge:"operated"|"automated"}, requested_by:{kind:"agent"|"operator"|"system", name}, created_at, expires_at, state, decided_by?, decided_at?, comment?, execution_state, execution_detail?, links[{label,url}], payload_preview}]`.
  `payload_preview` per subject / kind: `action` · `pr.merge` → `{repo, number, title, url, checks:{state, passed, failed}, diffstat:{files, additions, deletions}, reviewed_by_operator:{name, at}}`;
  `action` · `deploy.production` → `{env, ref, pr_url?, checks, reviewed_by_operator?:{name, at}, credentials:"short-lived, scoped"}`;
  `action` · any other §3.5 kind → `{summary, target, preview, risk_note, editable: boolean, gate_mode}`;
  `time_log` → `{person, week, minutes, logs_url}`; `human_hours_quote` → `{hours, person, purpose}`;
  `cap_raise` → `{current_cap_h, requested_h}`; `plan` → `{plan_url}`; `instance_add` → `{agent}`.
  Actions that passed without asking (a provider-trusted kind under `provider_decides`, or `no_gate`) are listed under
  Decided with "Ran without approval — <mode>" for the record.
- **Layout:** tabs Pending (default, count) / Decided; filter chips **Production deploys** and **From automated
  agents** (counts) — these first in Pending because no one else will decide them; list of `ApprovalCard`s; details
  open in a Sheet (deep link `/approvals?open=<approval id>`). A production deploy can be approved by owners only.
- **Actions** (`approval.decide`): **Approve** (optional comment) and **Reject** (comment required) →
  `POST /v1/client/approvals/:id/decision {decision, comment?}` with an `Idempotency-Key`. Not
  optimistic: spinner until the API answers; then the card moves to Decided and, for kinds with an
  effect, shows `execution_state` live via SSE. `409 already_decided` → refresh the card, toast
  "Already approved by Dana K. at 14:05". `410 expired` → card shows Expired.
- **Empty:** "Nothing waiting for you." **SSE:** `org:{org}:approvals`.

### 6.6 `/connections`

- **Data:** `GET /v1/client/orgs/:org/connections` →
  `[{id, provider, label, external:{workspace_name?, org_login?, team_name?, chat_title?}, status:"pending"|"active"|"degraded"|"revoked"|"error", status_detail?, scopes_summary, installed_by:{name}, installed_at, last_event_at?, routes_count}]`.
- **Layout:** provider sections in fixed order — GitHub, Slack, Telegram, Discord, Linear, Plane,
  Email; each shows **Connect** (none yet) or its connections with status. Jira and GitHub Issues
  appear as "Coming soon" behind flag `connector.jira` / `connector.github_issues`.
- **Install flows** (`connection.manage`; every start is an origin-guarded `POST` form answered with
  `303` to the provider; `state` is 32 random bytes bound server-side to `{org, user, provider,
  instance?, expires 10 min}` by the API):

| Provider | Start | Callback (app route) | Completion | Notes |
|---|---|---|---|---|
| **GitHub** (the agent's GitHub App per connector-gateway spec) | `POST /v1/client/orgs/:org/connections/github/start` → `{authorize_url}` = `https://github.com/apps/<app>/installations/new?state=…` | `/connections/callback/github?installation_id&setup_action&state` | `POST /v1/client/connections/github/complete {state, installation_id, setup_action}`; the API checks the installation with the App JWT and that the installing GitHub user can see it (user-to-server OAuth check) | then `RepoPicker` lists the installation's repositories; selected repos become routable. `setup_action=request` → `pending` "Waiting for a GitHub org admin to approve" |
| **Slack** | `…/slack/start` → `https://slack.com/oauth/v2/authorize?client_id&scope=<bot scopes>&state&redirect_uri` | `/connections/callback/slack?code&state` | `…/slack/complete {state, code}` | then `ChannelPicker` (existing channel or "create #<provider>-agents", e.g. `#sample-agency-agents`; a team engagement suggests `#jigsaw-squad`); the provider's operator is invited by the provider |
| **Telegram** | `…/telegram/start {instance_id}` → `{deep_link:"https://t.me/<agent_bot>?startgroup=<code>", code, expires_at}` (no redirect) | none; SSE `org:{org}:connections` flips the dialog to `active` when the gateway receives the bot's `my_chat_member` update carrying `code` | — | `TelegramLinkDialog` shows the link + a QR code + "Add the bot to your group, then come back"; code valid 30 min; one bot per agent so the start names the instance |
| **Discord** | `…/discord/start` → `https://discord.com/oauth2/authorize?client_id&scope=bot%20applications.commands&permissions=<int>&state&redirect_uri&response_type=code` | `/connections/callback/discord?code&state&guild_id` | `…/discord/complete` | then pick a channel |
| **Linear** | `…/linear/start` → Linear OAuth with `actor=app` | `/connections/callback/linear?code&state` | `…/linear/complete` | then pick teams |
| **Plane** | Plane Cloud: OAuth like Linear. Self-hosted Plane: form with base URL + workspace slug + API token (`PasswordInput`, sent once, stored by the gateway in OpenBao, never returned) | `/connections/callback/plane` (cloud) | `…/plane/complete` or `POST /v1/client/orgs/:org/connections/plane/token` [ADD] | pick projects |
| **Email** | form: allowed sender domains (1–10) | — | `POST /v1/client/orgs/:org/connections/email` [ADD] → the API creates the agent address `<agent-slug>.<org-short>@ops-agents.ever.co` and mails a 6-digit code to the owner | code entry → `POST /v1/client/connections/:id/verify-email` [ADD]; `active` after verification |

- **Callback pages:** success → `303 /connections?connected=<provider>` + success toast; provider
  `error` or state mismatch/expiry → real 400 page "This connection attempt expired or was cancelled —
  try again"; nothing is stored.
- **Other actions:** **Choose resources** (`GET/PUT /v1/client/connections/:id/resources` [ADD]);
  **Test** (`POST /v1/client/connections/:id/test` → `{ok, detail}`, posts a harmless check where the
  provider allows); **Rename label** (`PATCH /v1/client/connections/:id {label}`, 1–60 chars);
  **Revoke** (step-up; `ConfirmDialog` listing the instances and channels that will stop working;
  type the provider name to confirm) → `DELETE /v1/client/connections/:id` → `202`. The gateway
  revokes provider tokens where the provider supports it (e.g. Slack `auth.revoke`); a GitHub App
  uninstall is the client's own action — the dialog links to the GitHub installation settings and the
  connection is marked revoked on our side. Revoked connections stay listed under "Revoked" (audit),
  never deleted.
- **Degraded/error:** the card shows `status_detail` in plain words ("Slack says the token was revoked
  — reconnect") and **Reconnect** (same start flow with `reconnect_id`).

### 6.7 `/hours` (`/billing` redirects here) — hours balance, no checkout

Ever Ops sells nothing: there is **no checkout, payment method, billing profile, invoice or fee** in this app.
Buyers buy and top up on **Ever Now**; this page shows what they bought and what was used.

- **Data:** `GET /v1/client/orgs/:org/hours` → `{providers:[{provider, engagements:[{id, name, channel, balance:
  HoursBalance, price?: {amount, unit, read_at}}]}], week:{reported_min, cap_min?, by_provider[]}}` (api-spec §5.4);
  `GET /v1/client/orgs/:org/purchases?provider&engagement` (the Ever Now purchases imported as pools: hours bought,
  used, remaining, `expires_at` as Ever Now set it, "money-back available until" for the first block, the Ever Now
  slot link by `slot_id`);
  `GET /v1/client/orgs/:org/usage-statements` (weekly, per provider) and `…/usage-reports` (daily, what was
  reported to Ever Now).
- **Sections:** **Balance** (one group per provider and engagement; meters per purchase; warning under 20 %) with
  the primary button **"Buy more on Ever Now"** — a deep link to the engagement's profile checkout on Ever Now
  (`buy_more_url`, carrying the engagement reference so the purchase tops up this engagement; opens in the same
  tab, returns to `/hours` via Ever Now's return link); weekly cap summary (link to the engagement hours tab);
  **Usage statements** (download PDF / CSV); **Usage reports**; **Receipts and invoices** → a link to Ever Now's
  buyer pages ("Your receipts, invoices and money-back requests are on Ever Now"); **Statement settings** (owner:
  statement recipients, billing time zone — `GET/PUT …/billing/profile`, re-scoped, no payment data).
- **Prices** appear only as mirrored from Ever Now, labelled "price on Ever Now" with the time it was read; with no
  mirror the page shows hours only. Direct engagements show "Billed by <provider>" and hours only.
- **Money-back** (unused hours of the first block only) and disputes are requested and executed **on Ever Now**;
  this page links there and shows the result when Ever Now reports it (refunded minutes leave the balance).
- **Viewer:** sees balances, statements and reports.
- **Empty:** no purchases → "No hours yet — buy on Ever Now or start a free trial."
- **SSE:** `org:{org}:hours` (`purchase.recorded`, `balance.changed`, `usage_report.sent`).


### 6.8 `/trial` — trial scheduling (and the direct-door application)

A trial is **apply → the seller approves → a non-refundable $9
verification fee charged by Ever Now (no platform fees; the provider keeps it) → the trial is scheduled at the
next free operator slot** (automated agents: starts now), up to 4 operated agent-hours, one per company per
provider, valid **30 days from the scheduled start**. For profiles listed on Ever Now the application, approval and
fee happen in **Ever Now's trial slot**; this app shows the scheduling and runs the trial. Nothing is
provisioned and no trial hours exist before the fee is paid (data-model `trial_applications` → `trial_grants`).

Entry points: (1) **Ever Now trial slot** (every Ever Now-listed provider, Sample Agency included): after the
fee is paid the buyer receives the activation link and lands on the **trial scheduling view** (below) and then the
activation flow (§6.14); (2) a **directly integrating agency's** trial form posts the lead to Ever Ops
server-to-server (`POST /v1/provider/leads`, api-spec §4.4c) and e-mails or redirects the buyer to
`https://ops-app.ever.co/trial?lead=<token>` (32 random bytes, 14-day TTL) — the **lead token**, provider and
agent preset; (3) a "Try" intent link (`/start?…&intent=trial`, §4.1); (4) Ever Ops's own `/start` page trial form
(`POST /v1/public/forms/trial`, honeypot + rate limits + e-mail verification, also e-mails a `?lead=` link) — (2)–(4)
only for providers that integrate directly (no money in Ever Ops; the provider settles any fee itself); a provider may also enter a request itself
(`POST /v1/provider/{p}/leads/manual`), and the buyer gets an invite link to `/trial?lead=…`. `?request=` is
accepted as an alias of `?lead=`.

**Trial scheduling view** (`/trial`, the status page once a grant or an application exists): **"Your trial starts
at the next free operator slot: Tue 12 Nov, 09:00 (Europe/Sofia)"** with the operator's name for operated agents
and teams (from the booking; shown already on Ever Now before paying), or **"Starts now"** for automated agents;
a countdown, the connect-your-tools checklist (activation, §6.14) that must be done before the start, and a note
when the provider reschedules ("moved to … — <reason>").

**Direct-door wizard** (`StepWizard`; each step is a nested route `/trial/{claim,org,terms,describe,waiting,github,
chat,start}`; progress saved server-side so the user can leave and resume):

| Step | Content | API |
|---|---|---|
| claim (only with `?lead=`) | the request (provider, company, task text, preferred agent or team, the site it came from). If the signed-in e-mail differs from the request's work e-mail: "This request was made for d…@acme.com. Sign in with that address or ask them to invite you." | `GET /v1/client/trial-requests/:token` [ADD], `POST …/:token/claim {org_id?}` [ADD] |
| org | create an org (S1 fields, company prefilled) or pick an org where the user is owner | `POST /v1/client/orgs` |
| terms | Ever Ops customer terms + DPA + Operated-agents addendum + **Trial terms** | `POST …/legal/acceptances` |
| describe | **provider** (preset from the lead/door), agent or team (Select of that provider's trial-eligible roster: **every tier — Engineer, Senior and Lead — and teams**; "Book a scoping call" is offered beside it as an extra option, never instead), **describe what you want done** (40–4,000 chars; becomes `description`), **definition of done** (10–1,000 chars), repo URLs (0–5, `https://github.com/<owner>/<repo>`), chat tool, tracker (Linear / Plane / GitHub Issues / other / none); the proposed start is shown ("If approved, it starts at the next free operator slot: …") | `POST /v1/client/trials` [ADD] (`status = submitted`) |
| waiting | "Waiting for <provider> to approve your trial — usually within 1 business day." Live via SSE `org:{org}:trial`; e-mail on decision. Rejected → the provider's reason + CTAs *Book a call* / *Try another provider* | `GET /v1/client/trials/:id` [ADD] |
| github | GitHub App install (§6.6) — skippable: "Create the repo in my org later" (may be done while waiting) | |
| chat | Slack / Telegram / Discord install (§6.6) — at least one required before the agent starts | |
| start | approved → grant → the **trial scheduling view** (above) → provisioning timed to the start → "Setting up" → "Ready" | SSE `org:{org}:trial` |

**Eligibility** (API; shown as a blocking card): one trial per company **per provider** — keyed on the
normalized work-e-mail domain and on the org (an open application counts); free-mail domains are flagged to the
provider's approval queue; a domain that already had a trial with this provider → "Your company already used its
free trial with Sample Agency" + CTA *Buy on Ever Now* / *Book a call* / *Try another provider*.

**Status page** (`/trial` once an application exists): `Steps` timeline `applied → approved (or rejected) → fee
paid on Ever Now → scheduled (starts <date/time>) → provisioning → ready → working → delivered → converted |
expired`, hours used of 4 (meter, 6-minute increments), operator card (or "Automated"), link to the instance
diary; after `delivered` a **Continue with this agent** CTA opens the profile on **Ever Now** (and, when the trial
came from a team listing, **Hire the whole team on Ever Now**). The trial is valid **30 days from its scheduled
start**; unused minutes then expire. SSE `org:{org}:trial`.

### 6.9 `/members`

- **Data:** `GET /v1/client/orgs/:org/members` →
  `{members:[{user_id, name, email, avatar_url, role, joined_at, last_active_at, mfa:boolean}], invitations:[{id, email, role, invited_by:{name}, expires_at}], staff:[{name, avatar_url, badge, provider:{slug,name}, engagements[{id,name}]}]}`.
- **Actions** (`members.manage`):
  - **Invite:** e-mail(s) (comma/newline separated, ≤ 20 per submit; 20 invitations/day/org), role →
    `POST …/invitations` [ADD]. The e-mail links `/invite/:token` (7-day TTL). If the org set
    `invite_domains`, other domains are refused with a reason.
  - **Resend / Revoke** an invitation (`POST …/invitations/:id/resend`, `DELETE …/invitations/:id`).
  - **Change role** (step-up) `PATCH …/members/:user {role}`; **Remove** (step-up, ConfirmDialog)
    `DELETE …/members/:user`; **Transfer ownership** = promote another member to owner, then demote
    self; the API refuses demoting or removing the last owner (`409 last_owner`).
- **`/invite/:token`:** signed out → login, then back; signed in → org name, inviter, role →
  **Accept** (`POST /v1/client/invitations/:token/accept`) → `/` with that org active. If the
  invitation e-mail differs from the signed-in e-mail: allowed only after an explicit "Accept as
  <signed-in e-mail>" checkbox, and the inviter is notified of the actual address.
- **Staff section:** one group per provider ("Sample Agency team"), read-only cards with the badge and
  **Request a change** (routed to that provider).

### 6.10 `/settings`

Sub-routes (vertical `Tabs` on desktop; `/settings` redirects to `/settings/org` for owners and
`/settings/profile` for others):

| Route | Fields / actions | Perm |
|---|---|---|
| `/settings/org` | name, legal name, website, logo upload (PNG/JPG/WebP ≤ 1 MB, square crop; `POST …/logo` [ADD]), country, **timezone** (IANA; affects day boundaries in the UI and the weekly-cap week, never billing increments) | `org.settings` |
| `/settings/profile` | name, avatar (from the identity provider, read-only with "Change in your Ever account" / "Change in Ever ID" link), linked sign-in methods (Ever, Ever ID, e-mail link), personal timezone override, theme preference (dark — the default, also when nothing was chosen; the OS setting is not consulted — / light; stored per user), analytics opt-out (§13), **Sessions** (§2.5) | self |
| `/settings/notifications` | matrix event × channel (in-app / e-mail) per user (§11); daily report e-mail on/off and local send time | self |
| `/settings/security` | require MFA; allow magic-link sign-in (only when flag `auth.magic_link` is on); allowed e-mail domains for invitations (optional list) | `org.settings`, step-up |
| `/settings/data` | **Export all data**: `POST /v1/client/orgs/:org/exports` [ADD] → zip (org profile, members, engagements of every provider, diary JSON, approvals, waivers and deploy consents, audit CSV, usage statements and usage reports, connections without secrets); max 3/day; progress + 24 h download link; e-mailed to the requester. **Client memory export** → support request (`kind=memory_export`, per engagement) fulfilled by that provider's operator (architecture §3). **Retention**: each engagement's workspace export is kept for its `retention_days` (7–180, default 30, set per engagement — §6.2 settings) after it ends, then wiped. **Delete organization**: ConfirmDialog typing the org name; preconditions shown live (no instance outside `paused/destroyed` at any provider; unused Ever Now hours stay refundable only through Ever Now — the dialog links there) → `POST …/deletion-request` [ADD] → "Scheduled for deletion on <date>" (30 days) with **Cancel request** (`DELETE …/deletion-request`). Deletion itself is an Ever Ops staff-processed job, never immediate | `data.export`, `org.delete_request`, step-up |
| `/settings/support` | "Contact Ever Ops" (platform issues: access, metering errors, a provider not responding within its SLA; payments and refunds → Ever Now) → support request `kind=platform`; list of the org's requests with their status and owner (provider or Ever Ops) | owner, member |

### 6.11 `/audit`

- **Data:** `GET /v1/client/orgs/:org/audit?actor_kind=member|agent|operator|staff|system&action&target&from&to&cursor` →
  `[{id, at, actor:{kind, name}, action, target:{kind, id, label}, summary, ip_country?, via:"portal"|"api_key"|"slack"|"github"|"telegram"|"discord"|"linear"|"plane"|"email"|"system", links[]}]`.
- **Contents** (architecture §8 "clients see their own audit trail"): member actions in the portal;
  approvals and their execution; agent external actions (message posted, PR opened, PR merged, ticket
  transitioned, e-mail sent) with links; **operator session attaches to the client's instances**
  ("Musa E. (Sample Agency) opened a session on Jolt's machine 14:02–14:20"); Ever Ops support views (admin
  spec §4.4.1: "Ever Ops support viewed your workspace — ticket #123") and any Ever Ops staff incident action
  on the org's instances; team member changes; connection installs/revocations; hours events (Ever Now
  purchase recorded, usage statement issued, minutes credit with its client-facing reason); gate-mode changes,
  waiver acceptances, deploy consents and every production deploy; retention changes; instruction changes; door
  redemptions; exports; deletion requests. Each row names the provider when it concerns one.
- **Never contains:** prompts, model/runtime names, machine identifiers, internal needs-a-look items,
  token counts, internal operator notes.
- **Layout:** `DataTable` with filters; row → Sheet with full details. **Export CSV** (same filters,
  ≤ 50,000 rows) → `GET …/audit.csv` [ADD].
- **Empty:** "No activity recorded yet."

### 6.12 Utility routes

`/login`, `/login/start` (POST), `/auth/callback`, `/login/email`, `/login/verify`, `/logout` (POST),
`/signed-out`, `/onboarding/{org,legal}`, `/invite/:token`, `/connections/callback/:provider` (tool),
door routes of §6.13, `/[...notfound]` (real 404). The whole origin sends `X-Robots-Tag: noindex,
nofollow` and serves `robots.txt` `Disallow: /` (the `/start` landing is reachable by link only). The
provider portal (`/provider/*`) and the console (`/console/*`) live on the same origin and are specified
in [`admin-spec.md`](admin-spec.md) §4A and [`operator-console-spec.md`](operator-console-spec.md).

### 6.13 Door routes (`/start`, `/activate`, `/everworks`)

| Route | Data | Behaviour |
|---|---|---|
| `/start` (intent link) and `/start/:token` | `GET /v1/client/handoffs/:token` (the server converts a signed or unsigned intent link into a token first; `channel = direct`, the provider trusted only with a signature) | public preview (agent/team card, provider, availability and next start; a price only as mirrored from Ever Now) for signed-out visitors with "Continue" → sign-in (`next` = this URL); signed in → §4.1 door page; `410` → expired copy. A public route: the kit with ≤ 64 KB inline critical CSS, system fonts |
| `/activate/:token` | `GET /v1/client/activate/:token` | the Ever Now purchase door (§4.1); after redemption → S2 legal → **activation** `/engagements/:id/activate` (§6.14) → kickoff form. Public route, same budget |
| `/everworks/:token` | `GET /v1/client/handoffs/:token` | the Ever Works door (§4.1) |

All three record `handoff.redeemed` in the org audit and fire `onboarding_door_*` analytics (§13).

### 6.14 `/engagements/:id/activate` — activation (gate mode, retention, tools)

After an Ever Now purchase (or a trial's paid fee, an Ever Works enablement, a direct engagement) the owner sets the
engagement up before the agent starts. One page, four steps, each saved on its own (`StepWizard`, step-up once):

| Step | Content | API |
|---|---|---|
| 1. Start | the booked start ("Starts Tue 12 Nov, 09:00 — the next free operator slot of Musa E.", or "Starts as soon as you finish this page" for automated agents) and the hours balance with **"Buy more on Ever Now"** | `GET …/schedule`, `GET …/balance` |
| 2. Gate mode | the **gate-mode picker** (§3.5): **You approve** (default, preselected) / **The provider decides** (shows the provider's trusted action kinds) / **No gate**; choosing either of the last two shows its **waiver text** (versioned, link to the full text) and a required checkbox "I accept this waiver"; **production deploys**: switches "Agent may deploy to <env>" (default off), and — only when No gate is chosen — a **separate** checkbox "I approve production deploys to <env> without asking each time" (its own consent, recorded separately from the waiver; leaving it unticked means each deploy waits for you) | `PUT …/gate {gate_mode, waiver_version?}`, `PUT …/deploy-envs`, `POST …/deploy-consents` |
| 3. Retention and export key | "Keep a copy of the agent's workspace for **[30]** days after the engagement ends, then wipe it" — a number 7–180; explains that the machine itself is destroyed only after that copy is verified, and that destroying it or wiping the copy **before** the window ends needs two people (`approval_refs`). Optional **age public key** (`age1…`, validated): the export handed over at the end is re-encrypted to it; without one the fallback is an Ever Ops-held key with decrypt-on-download through a **72 h, audited download link** | `PUT …/retention`, `PUT …/export-key` |
| 4. Connect tools | GitHub, chat (at least one before the start), optional tracker (§6.6); in the buyer's tools the agent introduces itself as "an AI agent operated by <provider> via Ever" and appears as "<Agent> · Ever" | §6.6 |

The engagement starts at its booked time once step 4 has a chat connection; until then the start card warns the
owner. Members see the page read-only; the gate mode and retention can be changed later on the engagement's
settings tab (§6.2).

---

## 7. Key flows (step lists)

### F1 — Trial through an Ever Now trial slot → scheduled at the next free operator slot → first task
*(How Sample Agency's buyers — and every Ever Now-listed provider's — start a trial; a directly integrating
agency's own form instead uses the direct-door wizard of §6.8, with no money in Ever Ops.)*
1. On Ever Now the buyer applies for Jolt Crane's trial slot (what they want done); Ever Now shows "Earliest
   start: Tue 12 Nov, 09:00" (the next free operator slot Ever Ops published). Ever Ops stores the application
   (Ever Now's `trial.applied`). Any tier — Engineer, Senior or Lead — and teams can be tried.
2. Sample Agency approves (in Ever Now's console, or its lead operator in Ever Ops's provider portal, relayed to Ever
   Now; Ever Now emits `trial.approved`; a decline — `trial.declined` — is never charged); Ever Now charges the **$9
   verification fee** (non-refundable, the provider's) and sends `time.slot_won` with `sale_type = trial` → Ever Ops
   mirrors the **trial pool** (240 minutes, `expires_at` = scheduled start + 30 days as Ever Now sets it), books the
   operator slot and e-mails the activation link.
3. User clicks → sign-in (an e-mail link, or a configured issuer such as Ever ID) → the activation door → S2 terms (incl.
   Trial terms) → **activation** (§6.14): gate mode (default "You approve"), retention days, GitHub and Slack.
4. `/trial` shows **"Your trial starts at the next free operator slot: Tue 12 Nov, 09:00"** with the operator's
   name; provisioning on Ever One is timed to be ready by then (status shows *machine created → agent installed →
   workspace cloned → smoke test passed → operator assigned*). For an **automated** agent it says "Starts now".
5. At the start the operator writes the kickoff brief; the agent posts its introduction in Slack ("an AI agent
   operated by Sample Agency via Ever").
6. Client posts the first request → instant acknowledgement → instance `working` → dashboard shows Working, the
   diary's first hour fills live, the trial meter counts toward 4 h (6-minute increments).

### F2 — Buy more hours (on Ever Now)
1. Any member sees the balance warning (under 20 %) or the suspended agent (`no_hours`) → **Buy more on Ever Now**.
2. The link opens the engagement's profile checkout on Ever Now (with the engagement reference); the buyer picks a
   block there (sizes and the provider's discounts are Ever Now's) and pays Ever Now (its 5 % buyer fee
   included there).
3. Ever Now sends `time.slot_won` (`sale_type = buy_now`) → Ever Ops mirrors the purchase's minute pool (`slot_id`) on the same engagement → SSE
   `purchase.recorded` / `balance.changed` → the balance meter updates; toast "40 hours added (Sample Agency)". The
   receipt comes from Ever Now.
4. Instances suspended only for `no_hours` resume automatically.

### F3 — Approve a merge
1. Agent finishes a PR on an engagement where an owner enabled "agent may merge"; the operator reviews it in the
   console and requests a client merge → `pr.merge` approval (expires after 24 h) → in-app + e-mail + a Slack thread
   message linking `/approvals?open=<approval id>`.
2. Owner opens the Sheet: PR title, repo, diffstat, checks 14/14 passed, "Reviewed by Musa E. 14:02",
   GitHub link.
3. **Approve** (optional comment) → decision POST → card in Decided, `execution_state=executing`.
4. Gateway merges (repo default method) → SSE `executed` with the merge commit link; audit row "PR #42
   merged by the GitHub App on approval of Dana K.".
5. Failure path: checks turned red after review → `execution_failed: checks_failing` → the card shows
   the reason and "Your operator has been notified"; a new approval is created after the fix.

### F4 — Pause an agent
1. Member on `/agents` → **Pause** → optional reason → POST pause → badge "Pausing…".
2. API enqueues `instance.pause`; the instance agent finishes its current step, the meter stops at the
   state change, the VM powers off → SSE `paused` (`paused_by: client`).
3. The provider's operator gets a needs-a-look item "Paused by client" (console). Audit row written.
4. **Resume** later → preconditions (§3.4) → "Resuming…" → `ready` / `working`.

### F5 — Export data at offboarding
1. Owner on `/settings/data` → **Export all data** (step-up) → `202` → progress via SSE.
2. Worker `org.export` builds the zip in MinIO (private bucket, 24 h signed URL) → e-mail + in-app.
3. Owner requests the **client memory export** → support request → the operator delivers it (repo
   transfer or zip) → in-app notification with the link.
4. The provider requests the end (provider portal) and Ever Ops staff end the engagement in admin →
   instances `archiving` → the workspace is exported and the export verified → only then is the machine
   destroyed; the export is kept for the engagement's retention days (7–180, default 30) and then wiped;
   credentials revoked; confirmation e-mail with the audit summary (onboarding §3.9). Unused Ever Now hours of a
   first block can be refunded on Ever Now (money-back), which the e-mail links.
5. Optional **Delete organization** request (§6.10).

### F6 — Invite a member
1. Owner `/members` → **Invite** → `dana@acme.com`, Member → POST → row under Invitations.
2. Dana opens the e-mail → `/invite/:token` → sign-in (e-mail link or a configured issuer) → **Accept** → `/` with the org active.
3. Owner sees Dana under Members (SSE `org:{org}:members`); audit "Dana K. joined as member (invited by
   Raz K.)".
4. If the org requires MFA and Dana's login had none → MFA interstitial (§2.3) before any org data.

### F7 — Buy an operated agent on Ever Now → activate in Ever Ops
*(This is how Sample Agency's buyers arrive: sample-agency.example.com's buttons go to Ever Now.)*
1. A buyer on Ever Now buys a 20 h block of "Jolt Crane" (the **"Ops" label with the word "Operated"** — operated by Sample Agency; its
   own Ever Now account in Sample Agency's seller workspace), seeing "Starts: Tue 12 Nov, 09:00 — next free
   operator slot". Ever Now charges the buyer (its 5 % + 10 %, once) and pays Ever Ops as seller of record.
2. Ever Now sends `time.slot_won` (`sale_type = buy_now`, `managed_by = ever-ops`, `slot_id`, `pool_minutes`,
   `scheduled_start`, `expires_at`; api-spec §8.2) → Ever Ops creates a `pending_claim` org, the engagement
   (`channel = ever_now`, provider Sample Agency), mirrors the purchase as a `ever_now_slot` pool (**no Ever Ops fee**),
   books the operator slot, reserves provisioning on Ever One, and e-mails / relays
   `https://ops-app.ever.co/activate/<token>`.
3. Buyer opens the link → sign-in (account created in one step) → the activation door ("Thanks for buying time
   with Jolt Crane, operated by Sample Agency — starts Tue 12 Nov, 09:00") → becomes owner of the org → S2 terms →
   **activation** (§6.14: gate mode, retention, GitHub, chat) → kickoff form (repo, first task, definition of done).
4. "Jolt is ready" with the chat link; the instance was provisioned before the booked start; the first message
   after the start starts the meter against the purchase.
5. The engagement page shows the hours balance and **"Buy more on Ever Now"**; unused hours stay usable with Sample
   Agency until the pool's `expires_at` (Ever Now's listing rule, mirrored); money-back of unused hours of this first
   block is requested on Ever Now.

### F8 — Hire a team (via Ever Now, or from a directly integrating agency's site)
1. On sample-agency.example.com the visitor opens "Jigsaw Squad" (Team: Rhea S. lead + Eider Dune + Lantern Quail +
   Dapple Otter, **$85 per team-hour, "Billed as a team"** with its sentence) → **Hire on Ever Now** →
   `now.ever.co/@jigsaw-squad` (Team + Operated badges, "Starts: <the lead's and operators' next common free slot>") →
   buys a team block on Ever Now → `time.slot_won` with `team_id` and the member list → activation link as F7. *(A
   directly integrating agency instead links `ops-app.ever.co/start?provider=<slug>&team=<team>&intent=hire&sig=…` →
   sign-in → door page (team card, billing mode, concurrency "1 customer at a time — next start 10 Nov") →
   `POST …/engagements {provider, team, intent: hire}` → `requested` → plan → a `plan` approval; the agency bills its
   client outside Ever Ops.)*
2. Sign-in → activation door → owner of the org → terms → activation (§6.14) → connections.
3. Sample Agency's lead confirms the plan on its desk (a `plan` approval when scope needs agreement).
4. Provisioning fans out to Ever One per agent member; the team tab shows "2 of 3 agents ready ·
   kickoff brief pending" → the lead writes the kickoff brief → engagement ready; one Slack channel
   `#jigsaw-squad`, agents post as "Jigsaw Squad · Eider".
5. Hours tab shows team-hours ("Billed as a team": the union of the members' working time that day, rounded to the
   nearest 6 minutes — concurrent members never multiply) with member minutes as evidence; the weekly usage
   statement shows one line per day "Jigsaw Squad — 6.4 team-hours" drawn from the Ever Now slot's pool (the money was
   taken by Ever Now). Had the provider set the team to **"Billed per
   member"** on Ever Now, the hours tab would show one series per member (Eider, Lantern, Dapple, Rhea when logging),
   idle members at zero, and the statement one line per member per day under the team heading.

### F9 — Second provider in the same org
1. Acme already works with Sample Agency; its CTO hires an agent from another agency's site (Door: agency
   site, provider "Demo Agency").
2. The redemption offers the existing org; a second engagement appears with its own provider chip;
   dashboard balance and operator cards split per provider; Hours shows two provider groups, each with its own
   "Buy more on Ever Now" link (or "Billed by Demo Agency" for a direct engagement); usage statements come per
   provider.
3. Connections are shared: the owner routes `#demo-agents` (Slack) and one GitHub repo to Demo Agency's
   instance on the engagement's connections tab; Sample Agency's instances do not see those resources.

### F10 — A single human engagement (no machines; operations only)
1. A person's profile may carry an **Upwork link beside its Ever Now human profile** (buttons
   "Hire Us on Upwork" and "Hire on Ever Now"): a human bought on Ever Now arrives like F7 (`kind = human`) and Ever Ops
   operates the engagement; a provider that wants an Upwork contract's work visible in Ever Ops opens a direct human
   engagement (`channel = direct`, source `upwork`).
2. Engagement `kind = human`: tabs overview, team (the person), **time**, approvals, usage, settings — no
   instances, no diary.
3. Rhea logs time in the provider portal (timer or manual, with descriptions and task links); the buyer gets a
   weekly digest and approves the week on the **time** tab (or disputes a log); unapproved logs auto-approve after
   72 h.
4. Approved minutes appear on the weekly usage statement ("Rhea S. — Lead — 6.0 h"); the money is the Upwork
   contract's (or Ever Now's, for an Ever Now purchase) — never Ever Ops's.
5. An automated or operated agent may be added later as a separate engagement; humans and agents of one
   provider can also be bought together as a team on Ever Now.

---

## 8. UI components and page layouts

### 8.1 From `@ever-ops/ui` ([`ui-kit-spec.md`](ui-kit-spec.md); Ever Now design system)

Button (`primary` monochrome / `secondary` outline / `ghost` / `danger` / `link`; sm/md/lg/icon) ·
Input, Textarea, NumberInput, Select, Combobox, Checkbox, RadioGroup (radio cards), Switch,
PasswordInput · Dialog, Sheet, Popover, Tooltip (supplementary only), DropdownMenu, Command palette ·
Tabs (horizontal + vertical) · Card, Badge/Chip, Avatar (photo | robot; `--color-human` /
`--color-agent` rings), Skeleton, Table, Pagination ("Load more" for cursors) · Toast · Stat tile ·
Rate chip (unit "operated agent-hour" / "agent-hour" / "team-hour" / "hour") · Person/Agent card ·
**Team card** (member avatar stack, Team badge, **BillingModeBadge** with its sentence) · **Provider chip** ·
**Operated / Automated badge** (`AgentModeBadge`; its operated face is `OperatedBadge` — the small label "Ops" with the word
"Operated") · **TimeLogTable** ·
Steps · Form with inline validation (`aria-describedby` errors) · DateRangePicker ·
Progress/Meter · Alert/Banner. Anything missing from the kit is added **to the kit**, not to the app.

### 8.2 Portal composites (the `portal-views` route group)

`portal-views` is a **route group of `apps/web`, not a package** (architecture §13): page bodies and
composites live in `apps/web/src/portal-views/`, each page body taking a `readOnly` prop, because the admin
**support view** renders the same pages read-only from staff endpoints (admin spec §4.4.1; `apps/admin` imports these
page-body modules through the pnpm workspace) and the provider portal reuses the engagement, team, diary and approval
bodies against provider endpoints (admin spec §4A). `apps/web/src/routes/*` only wire data, session and actions into
them.

| Component | Purpose |
|---|---|
| `AppShell` | header, sidebar, banners, live indicator |
| `OrgSwitcher` | Select bound to `PUT /me/active-org` |
| `AreaSwitcher` | Customer / Provider: <name> / Console (only with a provider membership) |
| `ProviderChip`, `ProviderFilter` | "operated by" chip with logo and website link; filter chip shown with ≥ 2 providers |
| `TeamCard`, `TeamMemberGrid`, `TeamReadiness`, `TeamHoursChart` | teams (§6.2 team tab, §6.3) |
| `DoorPage` | §4.1 / §6.13 door landing (agent or team card, provider, org picker) |
| `InstanceStatusBadge` | §3.1 mapping; tone + text (never colour alone) |
| `HoursText` / `HoursMeter` | integer minutes as `4 h 06 min` and `4.1 h`; meter with cap and an 80 % tick |
| `MoneyText` | API-provided amounts, `en-US`, USD |
| `DiaryHourRow`, `StateSpanStrip`, `ScreenshotLightbox` | diary |
| `ApprovalCard`, `ApprovalDecisionDialog` | approvals |
| `ConnectionCard`, `RepoPicker`, `ChannelPicker`, `TelegramLinkDialog` | connections |
| `HoursBalance`, `BuyMoreOnEverNowLink`, `UsageStatementList` | hours (§6.7); the link is a plain anchor to Ever Now, never a checkout |
| `GatePicker`, `WaiverDialog`, `DeployConsentCheckbox`, `RetentionPicker`, `SlotStartCard` | activation and settings (§3.5, §6.14), trial scheduling (§6.8) |
| `StepWizard` | trial |
| `ConfirmDialog` (type-to-confirm variant) | destructive / step-up actions |
| `ReauthDialog` | `403 reauth_required` handler |
| `EmptyState`, `ProblemBanner`, `Forbidden`, `NotFound` | page states |
| `Reason` | the visible one-sentence disabled reason (Ever Now `gate.tsx`) |
| `LiveIndicator` | SSE connection state |
| `FilterBar` | URL-synced filters |

### 8.3 Visual rules

14 px UI base; tables 13–14 px with 40 px rows; status always text + tone; one primary button per
view; destructive buttons only inside dialogs; tabular numbers (`font-variant-numeric: tabular-nums`);
**dark theme default** (light via toggle or OS); the Ever Now kit's **system font stack**, no webfont;
both themes AA (§10.2).

---

## 9. Realtime (SSE)

- `GET /rt/sse?topics=<comma list>` on the app origin (serve.mjs proxies to the API's `/rt/sse`,
  turning the cookie into `x-ops-session`). The API authorizes **each topic** against the session's
  memberships and drops unauthorized topics with an `event: denied` frame.

| Topic | Events (`event:` → `data`) |
|---|---|
| `org:{org}:instances` | `instance.state` `{instance_id, state, waiting_on?, paused_by?, at}` · `instance.task` `{instance_id, current_task?}` · `instance.renamed` · `instance.instructions` |
| `org:{org}:approvals` | `approval.created` · `approval.decided` · `approval.execution` `{id, execution_state, detail?}` · `approval.expired` |
| `org:{org}:diary`, `instance:{id}:diary` | `diary.hour` `{instance_id, hour_start, delta}` (append-only fragments) |
| `org:{org}:hours` | `purchase.recorded` · `balance.changed` · `usage_report.sent` · `usage_report.acked` |
| `engagement:{id}:gate` | `gate.mode_changed` · `gate.waiver_accepted` · `gate.deploy_consent_changed` · `retention.changed` · `schedule.changed` |
| `org:{org}:connections` | `connection.status` |
| `org:{org}:trial` | `trial.state` |
| `org:{org}:exports` | `export.status` `{export_id, status, progress_pct, download_url?}` |
| `org:{org}:members` [ADD] | `member.joined` · `member.role` · `member.removed` · `invitation.*` |
| `user:{usr}:notifications` | `notification.created` · `notification.read` |
| `engagement:{id}:team` | `team.member_state` · `team.hours` · `team.kickoff` · `team.member_replaced` |

- Frames: `id: <ulid>`, `event: <name>`, `data: {"topic","at",…}`; heartbeat comment every 25 s; the
  client reconnects with `Last-Event-ID` (backoff 1 s → 30 s with jitter); the API replays up to 5 min /
  500 events per topic, else sends `event: reset` and the client refetches the page data.
- One `EventSource` per tab (shared store); topics change on route change by reopening with the new set
  (debounced 300 ms).
- `LiveIndicator`: "Live" / "Reconnecting…" / "Live updates paused — data as of 14:05" after 60 s down;
  values from stale data get an "as of" label (Ever Now patcher rule).

---

## 10. i18n, accessibility, performance

### 10.1 i18n (English first)

- All strings in `packages/kit/messages/en.json` (`@ever-ops/messages`) under `m.*` keys (`m.approvals.card.approve`),
  ICU MessageFormat; no concatenated sentences; plurals and numbers via ICU; dates/times via
  `Intl.DateTimeFormat` with the effective timezone; relative times via `Intl.RelativeTimeFormat`.
- `<html lang="en" dir="ltr">`; layouts use logical CSS properties only (kit rule) so RTL can ship
  later without layout work.
- CI: `tools/check-i18n.mjs` fails on JSX text nodes and string literals in `aria-*`, `title`,
  `placeholder`, `alt` outside `t()`; a pseudo-locale `en-XA` (accented, +30 % length) is used by one
  visual run to catch truncation.
- Error copy comes from the problem `code` → message map (`src/error-surface.ts`, Ever Now pattern); the
  API's English `title` is only a fallback.

### 10.2 Accessibility (WCAG 2.2 AA)

- Kobalte primitives for every interactive widget (focus trap, roving tabindex, ARIA).
- Visible focus ring; skip link to main; focus moves to the H1 on route change; dialogs return focus
  to their trigger.
- Status never by colour alone; charts have a table alternative.
- SSE updates announce through one `aria-live="polite"` region, rate-limited (≤ 1 announcement per
  10 s, only for: approval created, state change of a visible instance, export ready).
- Targets ≥ 24×24 px (2.5.8); labelled fields, `aria-invalid`, error summary on submit.
- `prefers-reduced-motion`: no count-ups, no pulsing dot, no meter animation.
- axe-core in every e2e spec (`@axe-core/playwright`): zero serious/critical violations.

### 10.3 Performance targets

| Metric | Target (p75; desktop broadband / mid-tier mobile on 4G) |
|---|---|
| Server TTFB (SSR dashboard) | ≤ 300 ms / ≤ 500 ms |
| LCP | ≤ 1.5 s / ≤ 2.5 s |
| INP | ≤ 150 ms / ≤ 200 ms |
| CLS | ≤ 0.05 |
| JS on the initial route (gz) | ≤ 120 KB; each further route chunk ≤ 40 KB |
| CSS | the kit on every route; public routes (`/start`, `/activate`, `/signed-out`) inline their critical CSS within **64 KB** (a recorded deviation from Ever Now's 32 KB); app routes ≤ 30 KB gz stylesheet |
| API reads (p95, in-cluster) | ≤ 250 ms list/detail; diary 48-hour page ≤ 400 ms |
| SSE end-to-end (outbox → browser) | ≤ 2 s p95 |

Measured in CI by `tools/measure.mjs` on seeded data (Lighthouse perf ≥ 95 and a11y 100 on `/`,
`/agents`, `/approvals`, `/hours`, both themes) and in prod by server metrics (observability spec);
no third-party RUM.

---

## 11. Notifications

Delivered by the API's `notify` plugin to **in-app** (`notifications` table, bell + SSE) and
**e-mail** (Resend). Per-user preferences (`GET/PUT /v1/client/me/notification-prefs` [ADD]); 🔒
events cannot be turned off.

| Event | In-app | E-mail | Recipients |
|---|:-:|:-:|---|
| Approval requested | ✓ | ✓ | users with `approval.decide` for it |
| Approval expiring in 24 h | ✓ | ✓ | same |
| Approval executed / failed | ✓ | — | decider |
| Instance suspended 🔒 | ✓ | ✓ | owners + members |
| Instance paused by the provider or Ever Ops / resumed | ✓ | ✓ | owners + members |
| Hours at 80 % of balance (per provider) / weekly cap | ✓ | ✓ | owners |
| Engagement request confirmed / declined by the provider | ✓ | ✓ | owners |
| Team member change proposed / applied | ✓ | ✓ | owners + members |
| Team ready (all agents ready + kickoff brief) | ✓ | ✓ | owners + members |
| Provider suspended / reinstated 🔒 | ✓ | ✓ | owners |
| Hours exhausted 🔒 | ✓ | ✓ | owners |
| Hours added (an Ever Now purchase arrived) / weekly usage statement issued | ✓ | ✓ | owners (+ viewers for statements) |
| Production deploy waiting for your approval 🔒 | ✓ | ✓ | owners |
| Trial or hire scheduled / rescheduled (start date) | ✓ | ✓ | owners + members |
| Gate mode changed / waiver accepted / deploy consent given 🔒 | ✓ | ✓ | owners |
| Connection degraded / revoked | ✓ | ✓ | owners |
| Trial state change | ✓ | ✓ | trial owner |
| Daily report (operator-sent) | — | ✓ (opt-out) | all members |
| Export ready | ✓ | ✓ | requester |
| Member joined / role changed | ✓ | — | owners |
| New legal version to accept 🔒 | ✓ | ✓ | owners |
| New sign-in from a new country | — | ✓ | the user |

E-mails: tokenized HTML + text part, one CTA linking to the exact route with `?org=`, footer link
"Manage notifications"; sender `Ever Ops <notify@ops.ever.co>`, display name "<Provider> via Ever" for engagement
mail (e.g. "Sample Agency via Ever"), reply-to the provider's account lead; the legal footer names Ever Ops in full.

---

## 12. API contracts consumed

Conventions (Ever Now API): JSON; problem+json errors (§12.3); cursor pagination `?cursor&limit` (default
25, max 100) → `{items, next_cursor}`; `ETag` / `If-None-Match` on GETs; `Idempotency-Key` header
**required** on POSTs that record decisions or consents (approval decisions, gate mode, waivers, deploy consents, invitations, exports,
trial submit, door redemption); the session travels as `x-ops-session` (set by the app server/proxy);
client generated into `packages/runtime/api-client` (Ever Now `tools/sdk/generate.mjs --check`). Every engagement-
scoped response carries `provider` (and `team` when set).

### 12.1 Endpoint list

| Method + path | Request | Response (sketch) | |
|---|---|---|---|
| POST `/v1/client/auth/oidc/exchange` | `{issuer, code, code_verifier, redirect_uri, nonce}` | `{session_token, expires_at, idle_timeout_s, user, auth:{issuer, amr, auth_time}, provider_memberships[]}` | [ADD] |
| POST `/v1/client/auth/magic/login` | `{email, next?}` | `{ok:true}` always | [ADD] |
| POST `/v1/client/auth/magic/verify` | `{token}` | as exchange; `401` dead link | [ADD] |
| POST `/v1/client/auth/logout` | — | `{end_session_url}` | [ADD] |
| GET `/v1/client/me` | — | `{user, memberships[{org_id,name,role}], provider_memberships[], active_org_id, mfa:{satisfied}, legal:{pending[]}, onboarding_step, pending_handoff?, flags{}, unread_notifications}` | [ADD] |
| PUT `/v1/client/me/active-org` | `{org_id}` | `204` | [ADD] |
| PATCH `/v1/client/me` | `{name?, timezone?, theme?, analytics_opt_out?}` | user | [ADD] |
| GET / DELETE `/v1/client/me/sessions[/:id]` | — | `[{id, created_at, last_seen_at, ua_family, country, current}]` | [ADD] |
| GET / PUT `/v1/client/me/notification-prefs` | `{events:{<event>:{in_app,email}}, daily_report:{enabled, send_at_local}}` | same | [ADD] |
| GET `/v1/client/notifications` · POST `/v1/client/notifications/read` | `?unread&cursor` · `{ids[]}` or `{all:true}` | `{items[{id,kind,title,body,url,at,read_at}], next_cursor}` | [ADD] |
| POST `/v1/client/orgs` · GET / PATCH `/v1/client/orgs/:org` | `{name, country, timezone, website?, size?}` | org | [ADD] |
| POST `/v1/client/orgs/:org/logo` | multipart image | `{logo_url}` | [ADD] |
| GET `/v1/client/orgs/:org/legal/requirements` · POST `…/legal/acceptances` | `{documents[{kind,version}]}` | `{documents[{kind,version,title,url,material,accepted_at?}]}` | [ADD] |
| GET `/v1/client/orgs/:org/dashboard` | — | §6.1 | [ADD] |
| GET `/v1/client/orgs/:org/engagements` · GET `/v1/client/engagements/:id` | `?state&provider&has_team` | §6.2 | |
| POST `/v1/client/orgs/:org/engagements` | `{provider, agent?, team?, intent:"hire", hours?}` | `202 {engagement_id, state, next}` · `409 team_at_capacity` | [ADD] |
| GET `/v1/client/engagements/:id/team` | — | `EngagementTeam` (§6.2 team tab) | [ADD] |
| GET `/v1/client/engagements/:id/{hours,settings}` | `?from&to&group` | §6.2 | |
| PATCH `/v1/client/engagements/:id/caps` | `{weekly_cap_min?, instances[{instance_id, weekly_cap_min?}]}` | caps | [ADD] |
| GET / PUT `/v1/client/engagements/:id/routes` | `[{connection_id, resource_ref, instance_id}]` | routes | [ADD] |
| PATCH `/v1/client/engagements/:id/settings` | `{members_can_approve?, notify_thresholds_pct?[]}` | settings | [ADD] |
| GET `/v1/client/orgs/:org/instances` · GET `/v1/client/instances/:id` | — | §6.3 | |
| POST `/v1/client/instances/:id/pause` · `/resume` | `{reason?}` | `202 {state}` · `409 no_hours\|cap_reached\|paused_by_staff\|payment_overdue\|invalid_state` | |
| PATCH `/v1/client/instances/:id` | `{display_name\|null}` | instance · `409 name_taken` | [ADD] |
| GET / PUT `/v1/client/instances/:id/instructions` | `{text, base_version}` | `{version, status, history[]}` · `409 version_conflict` | [ADD] |
| GET `/v1/client/instances/:id/diary` | `?from&to&kind&task&has_note&billable_only&cursor&limit` | §6.4 | |
| POST `/v1/client/instances/:id/diary/exports` · GET `/v1/client/exports/:id` | `{from,to,format,include_screenshots}` | `202 {export_id}` · `{status, progress_pct, download_url?, expires_at?}` | [ADD] |
| GET `/v1/client/orgs/:org/approvals` · GET `/v1/client/approvals/:id` | `?state&kind&engagement&cursor` | §6.5 | |
| POST `/v1/client/approvals/:id/decision` | `{decision:"approve"\|"reject", comment?}` + Idempotency-Key | approval · `409 already_decided` · `410 expired` · `422 comment_required` | |
| GET `/v1/client/orgs/:org/connections` | — | §6.6 | |
| POST `/v1/client/orgs/:org/connections/:provider/start` | `{instance_id?, reconnect_id?}` | `{authorize_url}` or `{deep_link, code, expires_at}` | |
| POST `/v1/client/connections/:provider/complete` | `{state, code?, installation_id?, setup_action?, guild_id?}` | connection | |
| POST `/v1/client/orgs/:org/connections/plane/token` · `…/connections/email` | `{base_url, workspace, token}` · `{sender_domains[]}` | connection | [ADD] |
| POST `/v1/client/connections/:id/verify-email` | `{code}` | connection | [ADD] |
| GET / PUT `/v1/client/connections/:id/resources` | `{selected[]}` | `[{ref, label, selected}]` | [ADD] |
| POST `/v1/client/connections/:id/test` · PATCH · DELETE `/v1/client/connections/:id` | `{label}` | `{ok, detail}` · connection · `202` | |
| GET `/v1/client/orgs/:org/hours` · `/purchases` · `/usage-statements[/:id[/pdf]]` · `/usage-reports` | `?provider&engagement&from&to` | §6.7 (hours balance with `buy_more_url`; Ever Now purchases imported as pools; weekly statements; daily reports) | [ADD] |
| GET `/v1/client/engagements/:id/{balance,usage-reports,schedule}` | — | §6.2, §6.8 | [ADD] |
| GET / PUT `/v1/client/engagements/:id/gate` · PUT `…/deploy-envs` · POST / DELETE `…/deploy-consents[/:env]` · GET / PUT `…/retention` | §3.5, §6.14 | gate settings · `409 waiver_required` · `409 invalid_state` (consent outside `no_gate`) | [ADD] |
| GET `/v1/client/me/identities` · POST `…/identities/link` · POST / DELETE `…/identities/:id[/primary]` | §2.7 | identities · `409 identity_link_conflict` | [ADD] |
| GET `/v1/client/engagements/:id/time-logs` · GET `…/human-summary` · POST `/v1/client/time-logs/:id/{approve,dispute}` | §6.2 time tab | time logs | [ADD] |
| GET / PUT `/v1/client/orgs/:org/billing/profile` | `{statement_name, statement_emails[], billing_tz}` | re-scoped statement settings (no payment data) | [ADD] |
| *(retired → `410 endpoint_moved` to Ever Now: `/billing/{summary,quote,fees,checkout,portal}`, `/invoices`, `/trials/:id/fee-checkout`)* | | | |
| GET `/v1/client/trial-requests/:token` · POST `…/:token/claim` | `{org_id?}` | `{provider, company, work_email_masked, task, preferred_agent?, preferred_team?, source_site?}` | [ADD] |
| POST `/v1/client/trials` (direct door) · GET `/v1/client/trials[/:id]` | §6.8 describe fields (incl. `provider`) | `{id, path: ever_now\|direct, status: submitted\|approved\|rejected, verification?:{paid_on_ever_now_at}, grant?:{hours_limit_min, hours_used_min, starts_at, expires_at, instance_id?, state}, timeline[]}` · `409 trial_already_used` · `409 buy_on_ever_now` (an Ever Now-listed profile: apply on its trial slot) | [ADD] |
| GET `/v1/client/handoffs/:token` · POST `…/:token/redeem` | `{org_id? \| new_org}` | `{kind, provider, intent, agent?, team?, prefill, expires_at, redeemed}` · `{org_id, engagement_id?, trial_id?, next}` · `404 handoff_invalid` · `410 expired` | [ADD] |
| GET `/v1/client/activate/:token` · POST `…/:token/redeem` | as hand-offs | as hand-offs (Ever Now door) | [ADD] |
| GET `/v1/client/orgs/:org/members` · POST `…/invitations` · POST `…/invitations/:id/resend` · DELETE `…/invitations/:id` · PATCH / DELETE `…/members/:user` | §6.9 | §6.9 · `409 last_owner` | [ADD] |
| GET `/v1/client/invitations/:token` · POST `…/:token/accept` | `{accept_as_current_email?}` | `{org, role, inviter}` | [ADD] |
| POST `/v1/client/orgs/:org/support-requests` | `{kind:"staff_change"\|"memory_export"\|"platform"\|"other", provider?, engagement_id?, message}` | `{id, routed_to:"provider"\|"ever_ops"}` | [ADD] |
| PATCH `/v1/client/orgs/:org/security` | `{require_mfa?, allow_magic_link?, invite_domains?[]}` | security | [ADD] |
| POST / GET `/v1/client/orgs/:org/exports` | — | `202 {export_id}` · list | [ADD] |
| POST / DELETE `/v1/client/orgs/:org/deletion-request` | `{confirm_name, reason?}` | `{scheduled_for}` · `409 {preconditions[]}` | [ADD] |
| GET `/v1/client/orgs/:org/audit` · `/audit.csv` | §6.11 filters | §6.11 | [ADD] |
| POST `/v1/client/analytics/events` | `{events[{name, at, props}]}` (≤ 20) | `202` | [ADD] |
| GET `/rt/sse` | `?topics` + `Last-Event-ID` | §9 | |

### 12.2 Response-shape rule (what the client can never see)

Client DTOs are **separate types** from staff DTOs in the API crate (never the same struct with
fields skipped). A contract test (`crates/api/tests/client_dto_denylist.rs`) walks the OpenAPI schemas
of every `/v1/client/*` response and fails if any property name matches the denylist: `machine*`,
`platform_machine*`, `backend*`, `server_id`, `ip`, `hostname`, `tailscale*`, `hetzner*`, `proxmox*`,
`runtime*`, `model*`, `prompt*`, `token*` (except the auth exchange's `session_token`), `cost*`,
`margin*`, `platform_fee*`, `payout*`, `repo_url` on agent objects, `release_repo`, `secret*`,
`needs_a_look*`, `internal_note*`. *(The agency `provider` object is required on engagement-scoped responses;
the machine backend is `backend*`.)* The app's e2e (E34) asserts the same against rendered HTML for a seeded instance with known
machine/model values.

### 12.3 Error handling (problem+json)

Shape: `{type, title, status, detail?, instance, code, errors?:[{field, code, message}], retry_after_s?, reauth_url?}`.
`src/error-surface.ts` maps `code` → copy and behaviour:

| Status / code | UI behaviour |
|---|---|
| 400/422 `validation` + `errors[]` | inline field errors + error summary; focus the first invalid field |
| 401 `session_expired` | redirect to `/login?next=<current>` with banner "Your session ended" |
| 403 `forbidden` | `Forbidden` page (route) or disabled control with `Reason` (action) |
| 403 `mfa_required` | MFA interstitial (§2.3) |
| 403 `reauth_required` | `ReauthDialog` |
| 404 | `NotFound` (never "forbidden" for another org's ids) |
| 409 domain codes (`no_hours`, `cap_reached`, `already_decided`, `last_owner`, `version_conflict`, `trial_already_used`, `name_taken`, `team_at_capacity`, …) | code-specific copy + CTA |
| 403 `provider_suspended` | provider-suspended banner (§1.4); action disabled with `Reason` |
| 404 `handoff_invalid` / 410 `expired` on a door | the door pages' copy (§4.1) |
| 410 `expired` | item shows Expired |
| 429 | toast "Too many requests — try again in N s" from `retry_after_s`; control disabled until then |
| 5xx / network | `ProblemBanner` with Retry and the `instance` id; mutations are never retried automatically; idempotent GETs retry 3× with backoff |

### 12.4 Optimistic updates

| Action | Optimistic? | Detail |
|---|---|---|
| Pause / resume | **transitional only** — "Pausing…/Resuming…" at once; final state only from SSE/API | rollback + toast on error |
| Rename, notification prefs, mark notifications read, connection label | yes | rollback + toast on error |
| Approval decision, gate-mode change, waiver and deploy-consent acceptance, retention change, invitations, role changes, revoke, caps, instructions, exports, deletion | **no** — button spinner; the UI changes after the API answers | |

### 12.5 Offline behaviour

No service worker, no offline queue. On `offline` or two consecutive network failures: banner
"You're offline — showing data as of 14:05"; every mutation control disabled with `Reason` "You're
offline"; forms keep typed values in memory; SSE reconnects on `online`; the page then refetches (ETag
keeps it cheap).

---

## 13. Analytics (server-side, own DB first)

`POST /v1/client/analytics/events` stores each event in `analytics_events` (Postgres, 13-month
retention), then the worker forwards it to PostHog (`analytics.forward`) with `distinct_id = <user id>`
and `$groups = {organization: <org id>}`; ids only, never e-mails. Server-originated events (e.g.
`purchase_recorded` from the Ever Now webhook) are emitted by the API. Users can opt out (`/settings/profile`):
forwarding stops and the own-DB copy keeps the event with `distinct_id` nulled.

| Event | Props |
|---|---|
| `portal_signed_in` | `method: ever\|ever_id\|magic`, `mfa: bool` |
| `onboarding_step_completed` | `step: org\|legal` |
| `onboarding_door_opened` / `onboarding_door_redeemed` | `door: agency\|ever_now\|ever_works\|trial_lead`, `provider`, `signed: bool` |
| `team_tab_viewed` / `engagement_requested` | `provider`, `team?` |
| `trial_wizard_step` | `step`, `from_request: bool` |
| `trial_submitted` / `trial_converted` | `agent_slug`, `days_to_convert` |
| `connection_started` / `connection_completed` / `connection_failed` / `connection_revoked` | `provider`, `reason?` |
| `instance_paused` / `instance_resumed` | `by_role` |
| `instance_renamed` / `instructions_updated` | — |
| `approval_viewed` / `approval_decided` | `kind`, `decision`, `latency_s` |
| `diary_viewed` / `diary_exported` | `range_days`, `format` |
| `buy_more_clicked` (the link to Ever Now) / `purchase_recorded` (server, from the webhook) | `provider`, `engagement` (never amounts) |
| `gate_mode_selected` / `deploy_consent_given` / `retention_set` | `mode`, `days` |
| `member_invited` / `member_joined` | `role` |
| `data_export_requested` / `org_deletion_requested` | — |
| `page_viewed` | `route` (template, never a URL with ids) |

---

## 14. Security

### 14.1 CSRF and origin

- Every state change is a server action / form POST or a proxied `/v1` call. `apps/web/origin-guard.mjs`
  (the Ever Now admin guard) refuses non-safe methods unless `Sec-Fetch-Site ∈ {same-origin, none}` or
  the `Origin` host equals `Host`; `same-site` is **refused** (siblings `ever.co`, `now.ever.co`,
  `ops-admin.ever.co` are the same site). On proxied `/v1` paths an absent `Origin` is allowed
  (non-browser bearer callers), a mismatch refused.
- OIDC `state` + PKCE + `nonce`; connection `state` bound to session and org server-side; door tokens
  are redeemed only by a POST from the door page (never on GET), so a prefetched or forwarded link
  cannot bind an org.

### 14.2 Headers and CSP

`Content-Security-Policy: default-src 'self'; script-src 'self' 'nonce-{n}'; style-src 'self'
'nonce-{n}'; img-src 'self' data: https://ops-media.ever.co; connect-src 'self'; frame-ancestors 'none';
base-uri 'none'; object-src 'none'; form-action 'self' https://auth.ever.co
https://github.com https://slack.com
https://discord.com https://linear.app https://app.plane.so` ·
`Strict-Transport-Security: max-age=63072000; includeSubDomains; preload` ·
`X-Content-Type-Options: nosniff` · `Referrer-Policy: strict-origin-when-cross-origin` ·
`Permissions-Policy: camera=(), microphone=(), geolocation=()` · `X-Robots-Tag: noindex, nofollow` ·
`Cache-Control: no-store` on every authenticated HTML response. (Self-hosted Plane base URLs are
reached by the gateway, not by browser form posts, so they need no CSP entry.)

### 14.3 Cookies

§2.4; plus `ops_oidc` (auth path, 10 min) and `ops_theme` (non-HttpOnly preference, no PII). No
third-party cookies; the app sets only strictly necessary first-party cookies and links the cookie
notice in its footer.

### 14.4 Rate limits (API-side, Valkey token buckets; 429 + `Retry-After`)

| Surface | Limit |
|---|---|
| OIDC start/exchange | 10/min/IP, 30/h/IP |
| magic-link issue | 5/h/address (advisory-locked, Ever Now) + 20/h/IP |
| door preview / redeem | 30/min/IP preview; 10/h/user redeem |
| invitations | 20/day/org, 5/min/user |
| gate-mode / waiver / deploy-consent changes | 20/h/org |
| direct-door trial applications | 5/day/org; per e-mail 5/day (with the honeypot and e-mail verification — no captcha) |
| exports | org: 3/day/org; diary: 20/day/org |
| approval decisions | 60/min/user |
| connection starts | 20/h/org |
| analytics events | 120/min/session |
| any other authenticated call | 600/min/session |
| SSE connections | 6 concurrent/session |

### 14.5 What the client can never see or reach

The agent repository and its URL (only a public agent's public GitHub link, on its public profile),
prompts, `AGENT.md`, skills, runtime/harness and model names, LLM token counts, machine
identifiers/IPs/provider/hostnames, Tailscale data, the operator console, needs-a-look items, internal
operator notes (only notes marked *client-visible* appear in the diary), other orgs' data, providers'
costs and margins, the platform fee and provider payouts, another provider's view of the org, secret
values (client-supplied tokens are write-only). Region is a label only ("EU — Germany").

### 14.6 Other

- Uploaded logos are content-sniffed and re-encoded server-side (Ever Now `storage-s3` + avatars pattern);
  SVG rejected.
- Provider- and staff-authored Markdown (plans, summaries, kickoff briefs) is rendered through an
  allowlist sanitizer; links get `rel="noopener noreferrer nofollow"`; images only from the Ever Ops media host.
- Signed download URLs ≤ 24 h; screenshot URLs ≤ 1 h and only via the diary endpoint.
- Every client mutation writes its client-visible `audit_events` row in the same transaction as the
  change (Ever Now `AuthorisedAction` witness pattern applied to client actions).
- Customer API keys (api-spec §1.3.3) are out of scope for the portal UI v1.
- Errors are reported to GlitchTip with PII scrubbing (observability spec); session tokens and
  `ops_oidc` contents never appear in logs.

---

## 15. Test plan

### 15.1 Unit (vitest, `apps/web/src/**/*.test.ts`)

`permissions.test.ts` (every row of §1.3 × role × channel; reason sentences); `door.test.ts` (intent
link parsing, signature check delegated to the server, expired/used states); `provider-split.test.ts`
(balances and hours grouped per provider, never summed across providers without a breakdown); `hours.test.ts`
(minutes → `4 h 06 min` / `4.1 h`, zero, > 1,000 h); `error-surface.test.ts` (every code in §12.3);
`sse-store.test.ts` (Last-Event-ID resume, `reset`, `denied`, ordering, stale labelling);
`onboarding-step.test.ts` (§4 table); `safe-next.test.ts`; `origin-guard.test.ts` (Ever Now cases +
`same-site` refusal); `instance-label.test.ts` (§3.1 exhaustive over the API enum — fails when the API
adds a state); `i18n-keys.test.ts` (no missing/unused keys); SSR tests (`*.ssr.test.tsx`) proving
real 401/403/404 status codes.

### 15.2 Contract

`packages/runtime/api-client` generated from the committed `openapi.json` with `--check` in CI; the DTO
denylist test (§12.2); a test that each [ADD] endpoint exists in the OpenAPI document (an expected-failure list names
those the API does not serve).

### 15.3 E2E (Playwright, `apps/web/e2e/`)

Stack: API + worker + app + Postgres via `tools/run-stack.sh`; **fake OIDC issuers** for Rauthy
and Ever ID (`tools/oidc-fake`, two issuers, configurable `amr`/`auth_time`); a **fake Ever One**
(Provisioner + Inference + event stream); a **fake Ever Now** webhook sender; two seeded providers
(`sample-agency`, `demo-agency`); no payment fakes (this app takes no payments — purchases, refunds and
disputes arrive as fake Ever Now webhooks); connector fakes for
GitHub/Slack/Telegram/Discord/Linear/Plane (the gateway's test doubles); frozen clock; seeded fixtures;
axe in every spec.

| # | Scenario |
|---|---|
| E1 | First OIDC sign-in → onboarding org → legal → empty dashboard |
| E2 | Callback with wrong `state` → 401 page, no session cookie |
| E3 | Magic link: flag off → no link; flag on + allowed org → works; disallowed address → same `{ok}`, no mail |
| E4 | Org requires MFA, login without MFA → interstitial; org calls 403 `mfa_required`; after MFA → access |
| E5 | Step-up: change the gate mode with `auth_time` 20 min old → ReauthDialog → succeeds after re-login |
| E6 | Logout clears the cookie, revokes the session (old token → 401), redirects to end-session |
| E7 | Trial via Ever Now (fake): `trial.applied` → `trial.approved` → `time.slot_won` with `sale_type = trial` → activation link → terms → activation (gate mode, retention, GitHub, Slack fakes) → `/trial` shows "starts at the next free operator slot: <date/time>" → at the start Setting up → Ready → Working; without the paid fee nothing is granted or provisioned; an automated agent's trial shows "Starts now". Direct door: request token → claim → org → terms → describe → apply → provider grants → scheduled — no pay step anywhere in Ever Ops |
| E8 | Trial e-mail mismatch → blocked with explanation |
| E9 | Second trial for the same domain → `trial_already_used` |
| E10 | Free-mail domain → application flagged in the provider's approval queue |
| E11 | Dashboard live state change via SSE without reload; aria-live fires once |
| E12 | Pause → Pausing… → Paused; resume without hours → 409 with **Buy more on Ever Now** (link to the profile checkout with the engagement reference) |
| E13 | Rename: validation, `name_taken`, reset; `ever_works` disabled with reason |
| E14 | Instructions save; `version_conflict` shows both texts |
| E15 | Diary: URL filters, pagination, lightbox keyboard, live append without scroll jump |
| E16 | Diary CSV export → ready via SSE → columns match §6.4 |
| E17 | Approve `pr.merge` → executing → executed with link; audit row present |
| E18 | Reject without comment → 422 inline; with comment → rejected |
| E19 | Concurrent decision → `already_decided` toast |
| E20 | Member: `members_can_approve` off → disabled with Reason; on → may approve `pr.merge` only |
| E21 | Viewer: action controls hidden/disabled; direct POSTs → 403 |
| E22 | Every provider's happy path with fakes; Telegram activation via SSE |
| E23 | Callback with expired state → 400, nothing stored |
| E24 | Revoke: type-to-confirm, step-up, moves to Revoked |
| E25 | Fake Ever Now `time.slot_won` → the purchase appears under Hours with its slot link (`slot_id`) and the balance rises; a replayed webhook changes nothing; no checkout route exists (`/billing/checkout` → 410 to Ever Now) |
| E26 | Money-back: fake `money.refund_started` → the balance shows "refund in progress" (Ever Now owns the pool state); `money.refund_settled` with `slot_id` and `minutes_refunded` → refunded minutes leave the balance; the page links Ever Now for the request |
| E27 | Weekly usage statement PDF / CSV download; an Ever Now payment hold (`escrow.disputed`) shows the banner and "Open the order on Ever Now" |
| E28 | Invite → accept with the invited e-mail; a different e-mail needs the explicit checkbox |
| E29 | Removing the last owner → `409 last_owner` |
| E30 | Data export zip has the listed files and none of the seeded secret values |
| E31 | Deletion request: preconditions, scheduled, cancel |
| E32 | Audit shows seeded operator-attach and support-view rows; CSV export |
| E33 | Org isolation: org A user requesting org B ids → 404 on API and pages |
| E34 | Seeded machine id / model name / token count absent from every page's HTML |
| E35 | Cross-site POST (`Sec-Fetch-Site: same-site` / `cross-site`) → 403 |
| E36 | Offline → banner, mutations disabled; online → refetch |
| E37 | 11 OIDC starts in a minute → 429 with countdown |
| E38 | Keyboard-only: approve a merge and complete the activation (gate mode + waiver, retention) without a mouse |
| E39 | Door — agency site: unsigned intent link → sign-in → door page → hire request → engagement `requested`, `channel = direct`; signed link → `channel = agency` |
| E40 | Door — agency trial lead: `POST /v1/provider/leads` (fixture key) → `/trial?lead=` → wizard with provider and agent preset → submit |
| E41 | Door — Ever Now: fake `time.slot_won` (`managed_by = ever-ops`) → activation e-mail → new user redeems → owner of the pending org → terms → connections → kickoff → Ready; a second `time.slot_won` tops up the same engagement |
| E42 | Door — Ever Works link: engagement `ever_works`, rename/instructions read-only |
| E43 | Door tokens: expired, already used by another user, unknown → the right pages; GET never redeems |
| E44 | Team engagement: team tab readiness (2 of 3 ready, kickoff pending → ready), member grid, team hours (the union of members' activity per day rounded to the nearest 6 minutes, member evidence), one usage-report line per day |
| E45 | Team cards in "My agents": expand to member instances; pause-all pauses only agent members |
| E46 | Team member change approval: approve → member replaced, hour pool unchanged; reject → stays |
| E47 | Two providers in one org: provider chips everywhere, balances and usage statements split, one "Buy more on Ever Now" link per provider engagement, routes keep each provider's instances to their resources |
| E48 | Provider suspended: banner, resume refused with `paused_by_staff`, pause still works |
| E49 | A user who is also a provider member sees the area switcher; the customer area shows no provider data and vice versa |
| E50 | Magic link: any address can sign in on this origin; only staff get mail on the admin origin |
| E51 | Identities: Ever sign-in, then Ever ID with the same verified e-mail → one user, two methods on `/settings/profile`; unlinking the last method is refused with a reason |
| E52 | Automated agent: a `deploy.production` request appears under Approvals → "From automated agents" with the Automated badge; approve → executed; expiry → dropped; an operated agent's request never appears there |
| E53 | Team billing modes: a `team_rate` team shows "Billed as a team" + sentence and team-hours; a `per_member` team shows "Billed per member" + sentence, member rates (mirrored from Ever Now) and per-member series; usage-report lines match the mode |
| E54 | No commerce: no page offers a checkout, a payment method, an invoice or a fee; every price shown carries "price on Ever Now" and its read time; with no mirror the pages show hours only |
| E55 | Human engagement (direct, Upwork): provider logs (fixture) → approve week → the usage statement lists the hours; a dispute reaches the provider |
| E56 | Self-host mode (`EVER_OPS_MODE=selfhost`, `ever_now.link` off): no Ever Now door or links, brand name from config, sign-in with the instance's OIDC issuer or magic link; E1–E12 pass; with `ever_now.link` on (the workspace owner's own Ever Now seller workspace) the "Buy more on Ever Now" links appear |
| E57 | Gate modes: activation defaults to "You approve"; "The provider decides" and "No gate" require their waiver checkbox (`409 waiver_required` otherwise); an automated agent's `delete` waits for the buyer under "You approve", runs under a trusted kind or "No gate" and shows as "Ran without approval" |
| E58 | Production deploy: "Agent may deploy to production" off → the deploy is refused; on → the request appears under Approvals → Production deploys (owners only) and runs only after approval; under "No gate" the separate standing consent (not the waiver) lets it run, and is withdrawn when the mode changes |
| E59 | Retention: 7–180 accepted, 6 and 181 refused; the value shows on the engagement and in the audit trail |
| E60 | Dark theme on first visit (no stored preference — also when the OS prefers light); toggle to light persists per user; public routes stay within the 64 KB inline-CSS budget; no webfont requested |

### 15.4 Visual regression

Playwright `toHaveScreenshot` (0.1 % threshold; the CI image pins the system font stack) for `/`,
`/engagements/:id/overview`, `/engagements/:id/team` (solo and team engagement), `/engagements/:id/hours`,
`/agents` (with team cards), `/agents/:id/diary`, `/start/:token` and `/activate/:token` door pages, `/approvals`
(+ open Sheet), `/connections`, `/hours`, `/engagements/:id/activate` (each gate mode with its waiver), `/trial` (scheduling view + one direct-door wizard step),
`/members`, `/settings/data`, `/audit`, the 403/404 pages and every empty state — each in **dark (the
default) and light**, at **1440×900** and **390×844**, frozen clock, seeded data; one extra run in `en-XA`
(dark, desktop). Baselines are committed; changes need review.

### 15.5 Performance and a11y gates

`tools/measure.mjs` thresholds from §10.3 on four routes × two themes; axe zero serious/critical.

---

## 16. Acceptance criteria

1. A new user signs in through a configured issuer (code + PKCE) or by e-mail link, creates an org, accepts the legal documents and reaches the dashboard; the cookie is
   `__Host-ops_web`, HttpOnly, Secure, SameSite=Lax; the API never sends `Set-Cookie`.
2. Logout revokes the server session and ends the identity-provider session; a revoked token gets 401.
3. The §1.3 matrix is enforced by the API (direct calls) and mirrored in the UI with visible
   one-sentence reasons.
4. A trial bought as an Ever Now trial slot ($9 verification fee paid on Ever Now) — or granted by a
   provider on the direct door — is activated here (terms, gate mode, retention, GitHub and Slack),
   shows its scheduled start (the next free operator slot; "Starts now" for an automated agent) and is
   watched going from Setting up to Working live — never provisioned before Ever Now's paid webhook (Ever
   Now door) or the provider's grant (direct door); no page in this app takes a payment.
5. Hours appear only from Ever Now purchase webhooks, on the engagement and provider they were bought
   for; the balance, usage statements and usage reports are correct per provider for the seeded
   scenarios; every "Buy more" action is a link to Ever Now.
6. A `pr.merge` approval can be approved; its execution result shows live and is audited.
7. Pause/resume works with correct refusals; paused and waiting time is never billed (meter fixture).
8. The diary renders hour by hour with filters and exports CSV/JSON per §6.4.
9. Members can be invited, accept, change role and be removed; the last owner cannot be removed.
10. Data export produces a complete zip without secrets; deletion is a scheduled, cancellable request,
    never immediate.
11. The client audit trail shows member, agent, operator-attach and support-view events and never
    prompts, models, machine data or tokens (denylist + HTML leak tests green).
12. Every route has loading/empty/error states; 401/403/404 are real status codes.
13. SSE updates arrive ≤ 2 s p95 and degrade to an explicit "as of" state when disconnected.
14. All strings come from the message catalogue; the i18n lint passes; the `en-XA` run shows no
    truncation.
15. axe zero serious/critical; E38 keyboard journeys pass; both themes meet AA; dark is the default.
16. §10.3 performance targets met in CI on seeded data.
17. E1–E60 green in CI; visual baselines approved for both themes.
18. All three doors (agency site, Ever Now activation, Ever Works) land a buyer in a working engagement
    with the right provider and channel; tokens are single-use and never redeemed on GET.
19. Every engagement-scoped screen names its provider; an org with two providers never sees a merged
    number without a per-provider breakdown.
20. A team engagement shows its team tab (members with Operated / Automated badges, instances, readiness,
    kickoff, hours by billing mode, report) and a team card in "My agents"; "Billed as a team" reports one
    line per day in team-minutes, "Billed per member" one line per member per day (Ever Now prices them).
21. Under the default gate mode ("You approve") approvals from automated agents reach the buyer and nobody
    else; "The provider decides" and "No gate" take effect only with their accepted waiver; operated
    agents' gated actions always go through the operator.
22. No page shows a checkout, payment method, invoice or fee; every price shown is an Ever Now mirror with
    its read time.
23. A human engagement runs end to end: time logs, weekly approval, usage statement.
24. A production deploy never runs without the client's explicit approval — per request, or the separate
    standing consent under "No gate"; retention days are 7–180 (default 30) and shown on the engagement.
