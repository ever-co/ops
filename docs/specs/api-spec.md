# Build spec — Ever Ops API (`crates/api`, Service `ever-ops-api`, reached same-origin)

The one HTTP API behind `ops-app.ever.co`, `ops-admin.ever.co`, the catalogue read surface that directly
integrating agency sites use, the agent instances (Runtime API) and every third-party webhook, per
[`../architecture.md`](../architecture.md) §5–§11.
Built on the Ever Now backend (axum 0.8, tokio, sqlx 0.9, Postgres; `crates/{core,db,auth,realtime}`,
`problem.rs`, `etag.rs`, `openapi.rs`, `mcp.rs`, `webhooks.rs`).

This file is the **consolidated contract**. Consumer specs describe the screens and list the calls
they make: [`customer-app-spec.md`](customer-app-spec.md) §2, §9, §12 (customer), [`admin-spec.md`](admin-spec.md)
§1, §2, §4A, §5, §8, §10 (staff and provider portal), [`operator-console-spec.md`](operator-console-spec.md)
(console). Tables and enum types: [`data-model.md`](data-model.md). Teams:
[`teams-spec.md`](teams-spec.md). Ever Now side: Ever Now's teams and managed agents design
and [`integrations-spec.md`](integrations-spec.md) §1. Ever One side: Ever One's design docs §2.
Where a consumer spec and this file disagree on a path or field, this file is fixed to match the
consumer (they were written from the UI); where this file and the data model disagree on an enum, the
data model wins.

> **Key rules.** User-facing text says **"operated agents"** (first mention "human-operated agents") and the unit
> **"operated agent-hour"**; the badges are **Operated** (shown as the small label "Ops"), **Automated**, **Team**,
> **Human** and **Agent**; `managed` stays the field name. Agent rates are $19 / $29 / $39 only.

> **What is built.** The API serves 198 operations; `GET /v1/openapi.json` (`crates/api/src/openapi.rs`) lists them
> per surface and is the list of what exists. Served:
>
> - sign-in under `/v1/auth/*` and `/v1/me` for both origins (§3 names other paths), and the staff and provider second
>   factor;
> - the public reads `/v1/public/{providers,agents,people,teams}` (lists and single entries), the provider feed
>   `/v1/public/providers/{slug}/catalog` and the provider application (§4);
> - for customers (§5): organizations, engagements, the gate mode, deploy environments and consents, retention, routes,
>   settings, instances (rename, pause, resume, diary), approvals and their decisions, connections (start, complete),
>   hours and balance, human time logs, members (read), API keys, outbound webhooks, daily reports and tasks;
> - for providers (§5A): the catalogue, "List on Ever Now", releases and certifications, engagements, the console queue,
>   payout accounts and statements, legal acceptance, time logs, API keys and webhook endpoints;
> - for staff (§6): the second factor, moderation, engagements, Ever Now sales, gateway apps, instances, provider
>   applications and providers;
> - `POST /v1/instance/meter-events` of §7 (the other instance routes answer `503 instance_link_not_configured`), the
>   Ever Now webhook of §8 (the Ever Works and Stripe Connect routes stay off), SSE (§10) and MCP (§11).
>
> The app servers forward the session as `Authorization: Bearer <token>`, not as `x-ops-session` with
> `x-ops-proxy-auth`. **Not built:** the other public routes of §4 (releases, facets, sitemap entries, media, trial
> eligibility, legal documents, forms, events, OG images, one feed entry, `/v1/public/catalogue`), the trial, lead, hand-off, invitation, export, analytics and session routes, the staff routes of §6 beyond those above,
> the Ever Works partner API (§8C), the outbound calls of §8B other than the listing push and read-back, and the
> committed client document and DTO denylist tests of §1.10.

---

## 0. Assumptions

1. One Rust binary `ever-ops-server` serves every router below: role `api` (the `/v1` routers behind the app proxies),
   role `instance` (`/v1/instance/*` on `ops-instance.ever.co`), role `hooks` (`/v1/webhooks/*` on
   `ops-hooks.ever.co`) and role `worker` (jobs from the same `crates/db` queue, SKIP LOCKED, claim-and-complete in
   one transaction); connection pools are sized per role. Configuration is environment variables with
   the one prefix `EVER_OPS_` (non-secrets from a Git ConfigMap, secrets from OpenBao via ESO; deployment-spec
   variable table). A request calls a
   third party only for: OIDC token exchange, Stripe **Connect** onboarding-link creation (provider payout
   accounts), GitHub installation-token minting. Everything else — including every call to **Ever One**
   (Provisioner, Inference) and to **Ever Now** (listing push, usage reports, mirror pulls) — goes through jobs.
   There is no captcha provider.
2. **Identity.** The **magic link** (an e-mail sign-in link) always works; beside it each origin lists the OpenID
   Connect issuers it pins (`EVER_OPS_OIDC_ISSUERS`, `EVER_OPS_OIDC_ADMIN_ISSUERS`): **Ever ID** (ZITADEL,
   `auth.ever.co`) on the hosted service, a self-hosted installation's own
   provider such as Rauthy. **Second factor
  :** customers sign in by magic link with an **optional** TOTP; a TOTP is **required** for the provider
   roles `provider_owner`, `provider_admin` and `provider_billing` and for all Ever Ops staff; for `operator` it
   follows the provider's policy (`providers.operator_totp_required`); the staff break-glass magic link
   (`auth.staff_magic_link`) is **off** by default. **Identity linking** by verified e-mail is automatic only when
   the e-mail's domain is verified for the org (`organizations.email_domain_verified_at`); otherwise the link waits
   for Ever Ops staff (`409 identity_link_conflict` until confirmed; staff confirmation is not built, so such a
   sign-in is refused).
3. **The API never sets cookies** (as in Ever Now). Each origin's server holds its own HttpOnly cookie and
   forwards the session as `x-ops-session` through its same-origin proxy.
4. Money: integer minor units + ISO currency (`{amount_minor, currency}`). Money in client and provider DTOs is
   only ever a **price mirrored from Ever Now** (`{amount, unit, source: "ever_now", synced_at}`); Ever Ops never
   computes a price, a total or a fee. **Public routes carry no price and no availability** — those are Ever Now's
   embed — with one exception, the Ever Works catalogue route (§4.5). Times: RFC 3339 UTC. **IDs:
   bare UUIDv7 strings** — no type prefixes (`org_`, `blk_`, `inv_`, `ins_`, `prv_` …) ever appear on the wire;
  prefixes exist only on secrets and keys (`ops_live_`, `etie_` …). Public catalogue objects are addressed
   by `slug` (globally unique for people, agents and teams — data model) and carry their provider's slug.
5. **Nothing is hard-deleted.** `DELETE` verbs exist only where a consumer spec uses them and always
   mean a soft operation (revoke, disable, end, archive, cancel) that keeps the row (data is
   never destroyed). Agent instance machines are the one exemption, under **export → verify → destroy**: the
   job `instance.destroy` runs at engagement end / after 72 h hibernation only once Ever One reported
   `export.verified` for the workspace export (Ever One stream-decrypts and lists every export and checks it
   against the manifest itself; the export stays in **Ever One's** archive storage for the engagement's
   `retention_days`, Ever One enforces `retention_until` + 7 days' grace), writes the audit row and asks Ever One's
   Provisioner (`POST /v1/machines/{id}:destroy {mode: "archive", export_id, approval_refs[]}`, provisioning
   §2A.3); a staff-initiated destroy needs `platform.provisioning.destroy`, step-up and type-to-confirm, and a destroy
   inside the retention window in prod carries **two** `approval_refs` (two-person).
6. **Two tenancy keys** (data model): customer `org_id` and provider `provider_id`. Every handler
   scopes by the caller's memberships (customer) and provider memberships (provider); Ever Ops staff
   hold `platform.*` scopes and are never implicitly provider staff, and provider staff never hold
   `platform.*` scopes by virtue of their role.
7. **Hosted and self-hosted.** One binary, one router. A self-hosted instance
   (`docker compose`: `ever-ops` + Postgres; or k8s) sets `EVER_OPS_MODE=selfhost`; feature flags switch off
   what needs Ever's hosted accounts: `payouts.stripe_connect` (bank/manual payouts remain),
   `ever_now.link` (on when the instance has **its own Ever Now seller-workspace credentials** — then the
   webhooks, "List on Ever Now", usage reports and the purchase mirror work exactly as hosted, and Ever Now pays
   the instance's workspace owner; off = operations only, no money), `everworks.door`, `gauzy.sync` (direct
   engagements only; **off by default everywhere** — otherwise only Ever Now's Gauzy connector writes
   to Gauzy). A route behind a disabled flag answers `404 feature_disabled` and is absent from that
   instance's `openapi.json` (`/v1/meta` lists `features{}`). Hostnames below are the hosted ones; a
   self-hosted instance serves the same paths on its own origin(s).
8. **No commerce in Ever Ops (Now-vs-Ops boundary).** Ever Now sells, charges (5 % buyer + 10 %
   seller, once), takes the $9 trial fee for the provider, refunds (money-back: unused hours of the first block
   only) and handles disputes; Ever Ops **mirrors** purchases and prices, **reports** usage and **pays** providers
   (Ever Now's payout − Ever One usage at cost). When a buyer needs more hours, every Ever Ops surface links to the
   profile's checkout on Ever Now (`buy_more_url`). Direct (non-Now) engagements carry no money inside Ever Ops.
   No provider has a special rate.

---

## 1. Conventions

### 1.1 Hosts and surfaces

| Surface | Prefix | Reached at | Auth |
|---|---|---|---|
| Public | `/v1/public/*` (no prices, no availability) | `https://ops-app.ever.co/v1/…` (app proxy); agency sites call it server-side | none, rate-limited |
| Catalogue read API (agency sites that integrate directly; **not used by sample-agency.example.com**) | `/v1/public/providers/{slug}/*` (operational facts + Ever Now links; no prices) | `https://ops-app.ever.co/…`; no CORS; live rates and availability for third-party pages are Ever Now's public embed API — Ever Ops has no embed | none (feeds), provider API key for hand-offs (§4.4) |
| Ever Works catalogue (the only public route with mirrored prices and availability) | `/v1/public/catalogue?channel=ever_works` (§4.5) | `https://ops-app.ever.co/…` (server-to-server from Ever Works, cached 1 h) | none, rate-limited |
| Partner (Ever Works → Ever Ops) | `/v1/partners/ever-works/*` (§8C) | `https://ops-app.ever.co/…` (app proxy passes body and signature headers untouched) | Standard Webhooks request signature with the per-environment partner secret |
| Client (customer) | `/v1/client/*` (incl. `/v1/client/auth/*`) | `https://ops-app.ever.co/v1/…` (app proxy), also for customer API keys | customer session (audience `web`, org membership) or customer API key |
| Provider | `/v1/provider/*` (incl. `/v1/provider/console/*`) | `https://ops-app.ever.co/v1/…` (app proxy), also for provider API keys | the same `ops-app.ever.co` session holding a provider membership + presented second factor (§1.3.2), or provider API key |
| Staff | `/v1/staff/*` (incl. `/v1/staff/auth/*`, `/v1/staff/2fa/*`) | `https://ops-admin.ever.co/v1/…` (admin proxy) only | staff session (audience `staff`) + `platform.*` scope + presented TOTP; or staff API key |
| Instance (Ever One's Runtime API, server side — `instance-proto`, §7) | `/v1/instance/*` | **`ops-instance.ever.co`** → Service `ever-ops-api`, role `instance`: the mTLS link `wss://ops-instance.ever.co/v1/instance/link` and the HTTP routes over the tailnet; only `POST /v1/instance/enroll` is reachable publicly (rate-limited, before the machine joins the tailnet) | instance certificate issued by Ever One (enroll: one-time token in the body) |
| Internal (Ever One → Ever Ops events) | `POST /internal/platform-events` (the event endpoint Ever Ops registered as caller `ever-ops`) | role `instance` listener, tailnet only (§8A) | mTLS with Ever One's service identity (trust domain `one.ever.co`) + the provisioner's / gateway's Ed25519 event signature (provisioning §2A.4) |
| Webhooks in | `/v1/webhooks/*` | `https://ops-hooks.ever.co/v1/webhooks/…` → Service `ever-ops-api`, role `hooks` (own host and rate limits, Basic-Auth bypass route; body and headers untouched — the app proxy never sees it) | sender signature |
| OAuth return | provider → `https://ops-app.ever.co/connections/callback/<provider>` → app server → `POST /v1/client/connections/{provider}/complete` | — | customer session + signed `state` |
| Realtime | `/rt/sse` | each origin's proxy | session |
| MCP | `/mcp` | `https://ops-app.ever.co/mcp` (app proxy; bearer keys) | none (public read tools) / provider API key / staff API key |
| OG images | `/og/*` | `https://ops-app.ever.co/og/…` (app proxy) | none |
| Meta | `/v1/openapi.json`, `/v1/meta`, `/healthz`, `/readyz`, `/metrics` (cluster-internal) | `ever-ops-api` | none |

Environments: `ops-app.ever.co` / `ops-admin.ever.co` (prod), `ops-app-stage.ever.co` / `ops-admin-stage.ever.co`,
`ops-app-dev.ever.co` / `ops-admin-dev.ever.co`; all public, no Basic-Auth gate.

The proxies (`apps/{m,admin}/api-proxy-paths.mjs`, Ever Now pattern) forward `/v1`, `/rt`, `/og`, `/mcp`
to the cluster service `ever-ops-api:8080`, strip `Cookie`, add `x-ops-session`, `x-ops-origin` (`web|admin`),
`X-Forwarded-For`, `X-Request-Id`, and `x-ops-proxy-auth` (HMAC of request id + time with a key from
OpenBao). The API honours `x-ops-*` headers **only** with a valid `x-ops-proxy-auth` (NetworkPolicy also
restricts who can reach the service); otherwise `401 unauthenticated`. Browsers never talk to `ever-ops-api`
directly; there is no CORS.

### 1.2 Versioning

- URL major `/v1`. Additive changes ship in place; clients ignore unknown fields. Breaking changes go
  to `/v2` alongside, `/v1` kept ≥ 6 months with `Deprecation` and `Sunset` headers (RFC 8594).
- `GET /v1/meta` → `{api_version: "1.<minor>.<patch>", build_sha, built_at}` (the apps' build chip).
- Enums are **closed** (never gain values in v1: instance, task, approval, engagement states) or
  **open** (may gain values; clients render unknown values raw). §2.1 marks each.
- The listing API (§4.4) is a **published contract for third parties** (agency sites): its feed schema
  is versioned separately (`feed_version`, currently `1`) and changes only additively within `/v1`.

### 1.3 Authentication

> **Provider client fronts.** A provider's own client front may hold an `ops_prov_` key with `provider.engagements.read` and the narrow scope `provider.engagements.end_request`, under every `integrates_via` value ([`provider-front-handoff-spec.md`](provider-front-handoff-spec.md) §3).

| Scheme | Material | Who | Rules |
|---|---|---|---|
| None | — | public, catalogue read feeds | IP rate limits (trusted `X-Forwarded-For`) |
| `ops-app.ever.co` session | `x-ops-session` from cookie `__Host-ops_web` (dev `ops_web_session`) — **these cookie names are canonical** for every Ever Ops spec | customers, provider staff, operators — one session per person | audience `web`; 30-day absolute, 7-day idle (`last_seen_at` updated ≤ every 5 min); token 256-bit, stored SHA-256 (`auth_sessions`); `issuer`, `amr`, `auth_time` recorded per login; `/v1/client/*` routes need an org membership (customer TOTP optional, required only where the org sets `require_mfa`); `/v1/provider/*` routes need a provider membership **and**, for the roles that require it (`provider_owner`, `provider_admin`, `provider_billing`; `operator` per the provider's policy), a TOTP presented on this session within its 12 h provider window (§1.3.2); refused on `/v1/staff/*` |
| Staff session | `x-ops-session` from cookie `__Host-ops_admin` (dev `ops_admin_session`) | Ever Ops staff on ops-admin | audience `staff`; 12 h absolute, 2 h idle; a grant has no effect until a TOTP factor is enrolled **and presented on this session** (every staff member); refused on `/v1/client/*` and `/v1/provider/*` |
| Customer API key | `Authorization: Bearer ops_live_<…>` / `ops_test_<…>` | customer automation | org-scoped, fixed scope list (§1.3.3), SHA-256 at rest, prefix shown; refused with `403 key_not_allowed` on session-only routes (members, invitations, keys, connections start/complete/delete, gate mode / waivers / deploy consents / retention, security, deletion, exports of audit) |
| Provider API key | `Authorization: Bearer ops_prov_<…>` | an agency's automation: agent-repo CI registering releases, catalogue sync from its own systems, its website's server sending hand-offs and trial leads (agencies that integrate directly), a provider's own client front (note above) | provider-scoped; scopes ⊆ §1.3.2 minus `provider.members.manage`, `provider.payouts.manage`, `provider.console.operate`, `provider.instances.attach` (never on keys); optional IP allow-list; SHA-256 at rest |
| Staff API key | `Authorization: Bearer ops_staff_<…>` | MCP, staff tooling | bound to one staff account; scopes ⊆ that account's live grants; lapses when the account holder has not presented TOTP in 7 days; optional IP allow-list |
| Instance certificate | mTLS client cert, URI SAN **`spiffe://one.ever.co/instance/<id>`** (the legacy form `spiffe://ever.tech/instance/<id>` only when the verifier turns on `accept_legacy`) | the agent runtime on the machine (shipped by Ever One) | **issued by Ever One's Instance CA** (PKI mount `pki_instances`; `:issue-identity` / `:renew-identity`, provisioning §2A.3) — Ever Ops issues no certificates; 7-day TTL, renewed at ⅔; the serial must be the instance's current serial (or the previous one inside its overlap window) as reported by `machine.identity_issued` (`agent_instances.cert_serial`) |
| Enrollment token | `token` in the `POST /v1/instance/enroll` body (`etie_…`; no `Enroll` header) | machine first boot (and `:rejoin` after a reboot) | minted by Ever Ops, one-time, 15 min, SHA-256 at rest (`enrollment_tokens`); handed to Ever One **write-only** in `MachineSpec.enrollment` (provisioning §2A.3); every failure answers the same `401 enrollment_refused` (reason codes only in logs and needs-a-look) |
| Ever One service identity | mTLS (trust domain `one.ever.co`) + Ed25519 event signature | the Provisioner and the inference gateway pushing events to `POST /internal/platform-events` | pinned Ever One CA and signing keys; route allow-list. Ever Ops calls Ever One as caller `spiffe://one.ever.co/caller/ever-ops/<env>` (provisioning §2A.1) |
| Webhook signature | sender-specific (§8) | Stripe (Connect only), Ever Now (the **seller workspace's** secret, chosen by the `{workspace_id}` path segment), Ever Works, GitHub, chat/tracker apps | verified on the raw body before parsing |
| Hand-off / activation token | path segment `/start/<token>`, `/activate/<token>`, `/everworks/<token>`, `?lead=<token>` | a person arriving through one of the three doors | 256-bit, single use, 14 days, SHA-256 at rest (`handoff_tokens`); redeemed only by a signed-in session (§5.6) |
| Preview token | `?preview=<token>` on the listing feed | staff and provider editors previewing a draft on their own site | HMAC-SHA256 over `{entity_type, id, rev, locale, provider, exp}` with `EVER_OPS_PREVIEW_KEY`, 30 min (admin spec §5.3) |

**Sign-in on `ops-app.ever.co`** (customer app spec §2.1): the app server generates `state`, `nonce`, PKCE
verifier, keeps them in a sealed cookie, redirects to the issuer (on the hosted service Ever ID, `auth.ever.co`)
and on callback calls
`POST /v1/client/auth/oidc/exchange {issuer, code, code_verifier, redirect_uri, nonce}`. The API performs
the token request with its confidential client secret for that issuer (`ever-ops-{env}`), verifies the ID
token (issuer pinned per allowed issuer, `aud`, `exp`, `nonce`, alg allow-list RS256/EdDSA), resolves the
**`identities`** row by `(issuer_url, sub)` — creating it and linking it to an existing `users` row by
verified e-mail **only when that e-mail's domain is verified for one of the user's orgs**
(`organizations.email_domain_verified_at`); otherwise, and on any conflict, the link waits for Ever Ops staff
(`409 identity_link_conflict`) — creates the session and returns `{session_token, expires_at, idle_timeout_s,
user, auth: {issuer, amr, auth_time, identity_id}, provider_memberships[]}`. The sign-in page shows one button per
configured issuer, in the configured order, beside the magic link. A self-hosted instance lists its own OIDC issuer
(§0.7). **Staff sign-in** (admin spec §2.1) is the same against client
`ever-ops-admin-{env}` at `POST /v1/staff/auth/oidc/exchange`, answering `403 not_staff` when the user holds
no live `platform.*` grant, then `/v1/staff/2fa/*`. Provider members present their TOTP through
`/v1/provider/2fa/*` and customers who opted into one through `/v1/client/2fa/*` (same Ever Now `totp.rs`, `user_totp`
table). The staff break-glass magic link (`/v1/staff/auth/login`) exists only while the flag
`auth.staff_magic_link` is on — **off by default**.

**Step-up.** Customer actions that need `auth_time` ≤ 15 min (gate-mode change and waiver acceptance, enabling a
deploy environment or giving the `no_gate` standing deploy consent, retention change, role change, member
removal, ownership transfer, connection revoke, security settings, export, deletion request) answer
`403 reauth_required` with `reauth_url`. Staff and provider dangerous actions (admin spec §1.1
column 3, §4A, §9) need a TOTP presented in the last 5 min: `403 factor_stale`. Some staff actions are
**two-person**: `409 two_person_required {pending_action_id}` until a second holder confirms.

#### 1.3.1 Staff scope vocabulary (closed; `ever_ops_auth::PlatformScope`, admin spec §1.1)

Ever Ops staff only. Agency-website content (pages, jobs, applications) belongs to the agency's own CMS; Ever Ops has
no content scopes.

| Scope | Purpose |
|---|---|
| `platform.providers.read` | read providers, their members, agreements, payout accounts (metadata) |
| `platform.providers.write` | onboard, edit, suspend, reinstate, offboard providers |
| `platform.catalog.write` | edit any provider's catalogue entry on that provider's documented request |
| `platform.catalog.moderate` | approve / request changes / hide provider catalogue entries; release kill switch across providers |
| `platform.engagements.write` | create/edit engagements, leads, trial requests on any provider's behalf |
| `platform.engagements.suspend` | suspend / resume / end engagements |
| `platform.clients.read` / `.write` / `.support_view` | customers: read, verified-request edits, time-boxed read-only support view |
| `platform.billing.read` / `.adjust` / `.refund` | read purchases in, usage reports, settlements, payout statements, ledger / minutes adjustments (sent to Ever Now as usage-report adjustments) / record Ever Now refund and dispute outcomes (clawbacks) on payout statements — refunds themselves are executed in Ever Now |
| `platform.payouts.run` | prepare, approve, execute and hold provider payouts |
| `platform.operators.manage` | incident-time operator reassignment and certification overrides across providers |
| `platform.provisioning.run` / `.destroy` | provisioning health and actions through Ever One |
| `platform.console.operate` / `platform.instances.attach` | incident response only; day-to-day console work is provider scopes |
| `platform.read_all` | read every provider's console data (queues, instances, reports) without acting — the operator console's staff read capability (operator-console spec §2.2) |
| `platform.kill_switch` | engage / release the kill switches across providers (release, provider freeze, engagement suspend, Ever One `kill`) |
| `platform.act_on_behalf` | act on a provider's console item with an incident or provider-request reason, labelled "acted as Ever Ops staff" in the provider's and customer's audit |
| `platform.incidents.manage` | declare/close incidents (billable flag, scope incl. `agency`) |
| `platform.sync.run`, `platform.queue.manage`, `platform.import.run`, `platform.settings.write`, `platform.flags.write`, `platform.reports.read`, `platform.audit.read` | run syncs, manage the job queue, run imports, edit settings and feature flags, read reports and the audit trail |
| `platform.legal.publish` | publish Ever Ops legal versions (platform terms, customer terms, DPA, provider agreement) |
| `platform.scope.grant` | grant/revoke staff scopes; implied by nothing, cannot grant itself |

**31 scopes** (the 28 above plus the three console scopes). No scope implies another. Each staff action passes `require_scope` and receives the
non-`Clone` `AuthorisedAction` witness whose consumer writes the staff audit row in the same transaction
(as in Ever Now). The data model's `staff_scope_grants` CHECK list carries exactly this vocabulary.

#### 1.3.2 Provider scope vocabulary (closed; `ever_ops_auth::ProviderScope`) and roles

Provider scopes are **not granted individually**: they derive from the member's `provider_role`(s) by
this fixed table (a member may hold several roles). They act only inside that provider
(`provider_id ∈ app.provider_ids`) and — for `provider_owner`, `provider_admin` and `provider_billing`, and for
`operator` when the provider's policy says so — only after a TOTP factor is enrolled and presented on the session
(provider window 12 h). The roles are the data-model `provider_role` enum; an operator in
training carries `provider_members.supervised = true` (every client-facing approval held for a certified co-sign,
operator-console spec §3.6) — a flag, not a fifth role.

| Scope | provider_owner | provider_admin | operator | provider_billing | Purpose |
|---|:-:|:-:|:-:|:-:|---|
| `provider.catalog.write` | ✓ | ✓ | — | — | own humans, agents, teams, availability, media (drafts); prices are read-only mirrors |
| `provider.catalog.publish` | ✓ | ✓ | — | — | "List on Ever Now" (account + handle, kind, badges, member list, link, payout destination, and prices / discounts / availability on the provider's behalf) and other channels (subject to Ever Ops moderation) |
| `provider.releases.manage` | ✓ | ✓ | — | — | register, approve, set default, deprecate, kill own agent releases |
| `provider.operators.manage` | ✓ | ✓ | — | — | certify own operators, assignments, capacity, others' slot calendars and bookings |
| `provider.console.operate` | ✓ | ✓ | ✓ | — | operator console (queue, instances, daily reports) |
| `provider.instances.attach` | ✓ | — | ✓ | — | session attach to own customers' instances (recorded) |
| `provider.engagements.read` | ✓ | ✓ | ✓ | ✓ | engagements of its customers: state, team, gate mode, hours, usage reports, mirrored purchases |
| `provider.engagements.write` | ✓ | ✓ | — | — | plans, team assignment, trial approve/reject/assign (direct door; on the Ever Now path relayed through Ever Now's seller-workspace API), trusted action kinds (provider_decides), bookings, caps proposals, end requests |
| `provider.payouts.read` | ✓ | ✓ | — | ✓ | payout statements, Ever Now settlement statements, usage charges |
| `provider.payouts.manage` | ✓ | — | — | ✓ | payout account onboarding (Stripe Connect / bank) |
| `provider.members.manage` | ✓ | ✓ (not owners) | — | — | invite/remove members, roles |
| `provider.settings.write` | ✓ | ✓ | — | — | provider profile, site origins, hand-off key rotation, outbound webhooks |
| `provider.audit.read` | ✓ | ✓ | — | ✓ | the provider's audit trail |

13 scopes. Provider API keys carry an explicit subset (see §1.3).

#### 1.3.3 Customer roles and API-key scopes

Roles (`role` enum: `owner`, `member`, `viewer`, `staff`) map to capabilities exactly as customer app spec
§1.3 (mirrored in `apps/m/src/permissions.ts` and enforced in the API). `staff` marks provider staff and
Ever Ops staff shown in a customer org (badge "<Provider> · Operator"); it grants nothing in `/v1/client/*`.
API-key scopes (closed): `engagements:read`, `instances:read`, `instances:control` (pause/resume),
`tasks:read`, `diary:read`, `approvals:decide`, `billing:read` (hours balance, purchases in, usage reports), `audit:read`,
`exports:create` (diary exports only), `webhooks:manage`.

### 1.4 Request and response format

- JSON (`application/json; charset=utf-8`), `snake_case`, optional fields omitted in responses, `null`
  in PATCH means "clear". Uploads `multipart/form-data` (`file` + optional JSON `meta`).
- Localised reads: `?locale=` (default `en`) or `Accept-Language`; responses carry `Content-Language`.
- `X-Request-Id` on every response (ULID); logs, audit rows and problem bodies carry it.
- Client clocks are never authoritative, except instance meter events (validated ± 5 min against
  receipt; outliers clamped and recorded in `meter_anomalies`).

### 1.5 Errors — `application/problem+json` (RFC 9457)

```json
{ "type": "https://ops-app.ever.co/problems/validation", "title": "Validation failed", "status": 422,
  "code": "validation", "detail": "2 fields are invalid", "instance": "/v1/public/forms/trial",
  "request_id": "01JC…", "errors": [ { "field": "work_email", "code": "email_invalid", "message": "Enter a work e-mail address" } ],
  "retry_after_s": null, "reauth_url": null }
```

`code` is the stable key the customer app, provider portal, admin and agency sites map to copy
(`error-surface.ts`). Catalogue:

| code | status | Meaning |
|---|---|---|
| `bad_request` | 400 | malformed JSON, wrong types |
| `validation` | 422 | field rules; `errors[]` field codes: `required`, `too_long`, `too_short`, `email_invalid`, `url_invalid`, `enum_invalid`, `file_type`, `file_too_large`, `out_of_range`, `comment_required` |
| `email_unverified` | 403 | a public form or application whose e-mail link was not confirmed yet (honeypot + rate limits + e-mail verification; there is no captcha) |
| `unauthenticated` | 401 | no or invalid credential |
| `session_expired` | 401 | absolute or idle expiry |
| `mfa_required` | 403 | org requires MFA from the identity provider (customer app spec §2.3) |
| `reauth_required` | 403 | client step-up (`reauth_url`) |
| `not_staff` | 403 | identity without Ever Ops staff access |
| `not_provider_member` | 403 | `/v1/provider/*` without a live membership of that provider |
| `factor_not_enrolled` / `factor_not_presented` / `factor_stale` | 403 | staff and provider TOTP states |
| `scope_missing` | 403 | `{"scope": "platform.provisioning.run"}` or `{"scope": "provider.catalog.publish"}` |
| `forbidden` | 403 | role does not allow |
| `provider_suspended` | 403 | the provider is `suspended`: its portal is read-only, its listings hidden, running engagements continue under Ever Ops staff control |
| `provider_mismatch` | 422 | an object of another provider in the request (operator, agent, team member, rate) |
| `moderation_pending` | 409 | publishing outside the provider needs Ever Ops approval first (`{moderation}`) |
| `team_incomplete` | 409 | team composition guard failed (`{checks[]}`: lead, members, releases, operator certifications of operated agents, automated members' acceptance) — prices are Ever Now's and there is **no price floor** |
| `slug_taken` | 409 | the handle is taken in Ever Now's shared handle space — pick another public slug |
| `unmanaged_not_accepted` | 409 | turning an agent or team member to Automated without the provider's explicit acceptance (`accept_responsibility: true`, §5A.2) |
| `purchase_already_recorded` | 409 | a replayed Ever Now purchase (`entitlement_pools.ever_now_slot_id` unique key / ledger idempotency `ever:<slot id>`) — internal guard, surfaced on staff replays |
| `verification_required` | 409 | an Ever Now trial grant without a paid verification fee (billing spec §9.1) |
| `duplicate_company` | 409 | a second trial for the same company at the same provider — Ever Ops declines the `trial.applied` application through Ever Now's seller-workspace API so Ever Now never charges a fee |
| `ever_now_link_pending` | 409 | "List on Ever Now" waits for the profile's Ever Now account (`{sync_state}`, §5A.2a) |
| `buy_on_ever_now` | 409 | a hire or top-up of an Ever Now-linked profile was requested in Ever Ops: `{buy_more_url}` — buy on Ever Now (Ever Ops has no checkout) |
| `waiver_required` | 409 | `provider_decides` / `no_gate` without a current waiver acceptance of the shown text version (`{gate_mode, waiver:{version, url}}`) |
| `deploy_not_enabled` | 403 | a `deploy.production` (or `deploy.preview`) to an environment the client did not enable |
| `deploy_approval_required` | 409 | a `deploy.production` without the client's explicit approval (one-off, or — automated agents under `no_gate` only — the standing deploy consent), or a `pr.merge` without the client's one-off approval (never trusted, never standing) |
| `no_free_slot` | 409 | no operator slot inside the booking horizon (`{next_check_at}`); the booking stays `held` and the buyer is told |
| `feature_disabled` | 404 | a hosted-only route on a self-hosted instance (§0.7) |
| `identity_link_conflict` | 409 | the identity's e-mail belongs to another user; staff resolve |
| `team_at_capacity` | 409 | team concurrency reached |
| `handoff_invalid` | 404 | unknown hand-off / activation token (never says whether it existed) |
| `key_not_allowed` | 403 | API key on a session-only route |
| `origin_rejected` | 403 | cross-site state change (origin guard) |
| `org_suspended` | 403 | writes blocked, reads allowed (the "Buy more on Ever Now" link stays) |
| `not_found` | 404 | unknown, or not visible to the caller (never 403 for another org's ids) |
| `expired` | 410 | invitation, approval, trial request, export link |
| `gone` | 410 | archived public entity (`Location` when a redirect exists) |
| `endpoint_moved` | 410 | legacy `/api/*` paths on an agency's old website only — the Ever Ops API itself has no retired or alias routes |
| `locked` | 423 | TOTP lockout (5 failures → 15 min) |
| `stale` | 409 | `If-Match` revision is not current (`{current_rev}`) |
| `version_conflict` | 409 | instance instructions / settings base version mismatch |
| `two_person_required` | 409 | `{pending_action_id}` |
| `precondition_failed` | 409 | `{checks[]}` (e.g. deletion preconditions, provisioning prerequisites) |
| `invalid_state` | 409 | state machine refusal; `{state}` |
| `already_decided` | 409 | the approval is no longer `pending` (`{state}`: approved, rejected, withdrawn, expired, superseded) |
| `no_hours` / `cap_reached` / `paused_by_staff` / `payment_overdue` | 409 | resume refused (customer app spec §3.4); `no_hours` carries `{buy_more_url}` (the profile's checkout on Ever Now); `payment_overdue` = Ever Now reported a failed or disputed payment |
| `last_owner` | 409 | removing/demoting the last owner |
| `name_taken` | 409 | instance display name already used in the org |
| `trial_already_used` | 409 | one trial per company key |
| `duplicate_recent` | 409 | application from the same e-mail within 10 min (legacy rule) |
| `idempotency_in_progress` | 409 | same key still executing |
| `idempotency_key_reused` | 422 | same key, different body |
| `precondition_required` | 428 | write without `If-Match` on a revisioned resource |
| `payload_too_large` | 413 | JSON 1 MB, uploads 10 MB, screenshots 2 MB |
| `unsupported_media_type` | 415 | |
| `rate_limited` | 429 | `retry_after_s` + `Retry-After` |
| `webhook_signature_invalid` | 401 | |
| `enrollment_refused` / `certificate_rejected` | 401 | instance auth — one uniform answer for every enrollment failure (unknown, expired, consumed, binding or image mismatch, wrong state); the reason code goes only to logs and a needs-a-look item (instance-agent spec §3.1) |
| `connection_failed` | 502 | provider rejected a token test |
| `upstream_unavailable` | 503 | identity provider, Stripe Connect, GitHub, OpenBao, Ever One, Ever Now or a chat/tracker API down |
| `maintenance` | 503 | write freeze flag |
| `internal` | 500 | anything else, no detail |

### 1.6 Pagination, filtering, sorting

- `?limit=` (default 25, max 100), `?cursor=` → `{items, next_cursor?, total?}`; the cursor is opaque
  base64url of the last row's sort key + id; `total` only when cheap (≤ 10 000 rows).
- Filters are named query parameters per endpoint; repeat a parameter for OR; ranges `from`/`to`
  (inclusive/exclusive); `?sort=field|-field` from a per-endpoint allow-list, ties broken by id;
  `?q=` full-text only where stated (`websearch_to_tsquery`); `?fields=card|full` on catalogue lists.

### 1.7 Idempotency

`Idempotency-Key` (16–64 url-safe chars) is **required** on POSTs that create something, move money or
hours, record a decision or change instance state (minutes adjustments, payouts, approval decisions, gate-mode
changes, waiver and deploy-consent acceptances, slot bookings, "List on Ever Now" pushes, invitations, exports,
trial submit, provisioning, pause/resume, instance actions), optional elsewhere,
and sent by the web on every public form. Stored per `(principal, key)` with the body hash and the full
response for **24 h**: replay → stored response + `Idempotent-Replayed: true`; different body
→ `422 idempotency_key_reused`; concurrent → `409 idempotency_in_progress`. Webhooks dedupe on the
provider event id; instance batches on `(instance_id, seq)`.

### 1.8 Rate limits

Token buckets in Valkey (fallback in-process, halved). Headers `RateLimit-Limit`,
`RateLimit-Remaining`, `RateLimit-Reset`; 429 adds `Retry-After`.

| Bucket | Limit |
|---|---|
| public GET per IP | 600/min |
| catalogue read feed per provider slug per IP | 120/min (ETag revalidations count; 304s are cheap) |
| public forms per IP | 10/h, burst 3; per e-mail 5/day (the abuse gate with honeypot and e-mail verification — no captcha) |
| public events / client analytics per IP | 120/min, ≤ 50 events per batch (client: ≤ 20) |
| auth exchange per IP | 30/min; magic-link login 5/h per address (advisory-locked, Ever Now) |
| client session | 1 200/min per user |
| client API key | 600/min per key (org-configurable) |
| provider session | 1 200/min per user |
| provider API key | 600/min per key; hand-offs 300/min per provider |
| staff | 3 000/min per account |
| instance | 1 200/min per instance |
| Ever One internal | 6 000/min per service (event bursts after a region outage) |

### 1.9 Caching, ETags, concurrency

- Public GETs: strong `ETag` over the serialized body, `Cache-Control: public, max-age=60,
  stale-while-revalidate=300`, `If-None-Match` → 304; list ETags include the newest published revision.
  Media: `public, max-age=31536000, immutable`. Catalogue read feeds (§4.4) use the same rule, their ETag also
  covers Ever Now link changes; the Ever Works catalogue (§4.5) also covers price-mirror and availability changes.
- Client/provider/staff responses: `private, no-store`; GETs still return ETags so `If-None-Match` saves bytes.
- Revisioned entities (catalogue incl. teams, legal versions, engagements, settings, daily reports) use the admin spec
  §5.1 model: writes send `If-Match: "<draft_rev or published_rev>"` → `409 stale {current_rev}`
  on mismatch, `428 precondition_required` without it. Instance instructions and settings use
  `base_version` in the body → `409 version_conflict`.

### 1.10 OpenAPI and the drift test

- `utoipa` derives schemas from the request/response types; `crates/api/src/openapi.rs` assembles the
  document; `GET /v1/openapi.json` (`?surface=public|listing|client|provider|staff|instance|internal`).
  Client, provider and staff DTOs are separate types (never one struct with skipped fields).
- `packages/runtime/api-client/openapi.json` (package **`@ever-ops/api-client`**) is committed;
  `cargo run -p ever-ops-admin -- openapi` regenerates
  it and `tools/sdk/generate.mjs --check` (Ever Now) fails CI on drift between the router, the document,
  the committed file and the generated TS client. A test enumerates the axum router and the document
  and fails when either has an operation the other lacks.
- Error codes, scopes, roles, enums and webhook event names are emitted as `x-` extensions so the TS
  client exports them as unions.
- `crates/api/tests/client_dto_denylist.rs` (customer app spec §12.2) fails if any `/v1/client/*` or
  `/v1/public/*` response schema contains a denylisted property (`machine*`, `platform_machine*`,
  `backend*` (the machine backend — the agency `provider` object is **allowed** and
  shown on every engagement), `server_id`, `ip`, `hostname`, `tailscale*`, `hetzner*`, `proxmox*`,
  `runtime*` on client DTOs, `model*`, `prompt*`, `token*` except `session_token`, `cost*`, `margin*`,
  `fee*`, `payout*`, `secret*`, `needs_a_look*`, `internal_note*`). Client DTOs carry no fee and no total: a
  price appears only as the mirrored `price {amount, unit, source: "ever_now", synced_at}` and every purchase
  action is a `buy_more_url` to Ever Now. **`/v1/public/*` schemas additionally deny `price*`, `prices`,
  `block_discounts`, `availability*` and `next_available_at`**, except the Ever Works catalogue route (§4.5).
- `crates/api/tests/provider_dto_denylist.rs` fails if any `/v1/provider/*` schema contains customer
  payment data (`card*`, `payment_method*`, `billing_profile*`, `vat*`, `stripe_customer*` — Ever Ops holds none), member
  e-mails outside engagement contacts, `cost*` of other providers, or any field of another provider; a
  property test seeds two providers and asserts no response for provider A contains an id owned by B.

### 1.11 MCP

`POST /mcp` (Streamable HTTP, JSON-RPC; Ever Now `mcp.rs`). Tools call the REST handlers (one code path,
one authorisation). Public read tools need no credential; provider tools need a provider API key and
staff tools a staff API key, each declaring a scope; mutating tools are limited to drafts (§11).

### 1.12 Outbox events and audit

Every state change writes in its own transaction (a) an outbox event `domain.verb` (`ops_outbox`)
consumed by the worker for notifications, SSE, outbound webhooks (customer and provider) and syncs, and
(b) an `audit_events` row `{id, at, actor{kind, id}, org_id?, provider_id?, action, target{kind, id},
scope?, request_id, data}` for every customer-visible, provider-visible or staff action. Endpoint tables
list (a) under **Events**.

---

## 2. Shared shapes

### 2.1 Enums (data-model §2 types; API names in parentheses where they differ)

| Enum | Values | |
|---|---|---|
| `locale_code` | en ar bg zh nl fr de he it pl pt ru es | closed |
| `tier` | engineer, senior, lead, specialist | open |
| `human_role` | engineer, senior_engineer, lead_engineer, designer, project_manager, qa_engineer | open |
| `role` (org) | owner, member, viewer, staff | closed |
| `provider_role` | provider_owner, provider_admin, operator, provider_billing | closed |
| `provider_status` | onboarding, active, suspended, offboarded (applications live in `provider_applications`, §6.9) | closed |
| `moderation_state` | pending, approved, changes_requested, hidden | closed |
| `team_member_kind` / `team_member_role` | human, agent / lead, engineer, qa, pm, design, specialist | closed / open |
| `team_billing_mode` | per_member ("Billed per member"), team_rate ("Billed as a team"); mirrored from the Ever Now listing | closed |
| `engagement_kind` | agent, team, human (human hours only, operations only) | closed |
| `gate_mode` | buyer_approves (default), provider_decides, no_gate | closed |
| `approver_kind` | operator (operated agents, every mode), buyer (automated agents under buyer_approves / untrusted kinds under provider_decides, and every production deploy) | closed |
| `identity_issuer` | rauthy, ever_id, magic_link | open |
| `channel_kind` (engagement `channel`) | ever_now, ever_works, direct (+ `direct_source`: provider_site, upwork, offline) — billing spec §1 | closed |
| `handoff_kind` | agency_handoff, ever_now_activation, everworks_link, trial_lead | open |
| `engagement_state` | draft, trial, active, paused, ended | closed |
| `instance_state` | requested, provisioning, enrolling, ready, working, waiting, paused, suspended, archiving, destroyed, failed | closed |
| meter state (instance agent) | idle, working, waiting, paused | closed |
| `meter_reason` | task_started, task_resumed, task_done, client_reply, client_review, client_merge, operator_review, operator_takeover, approval_pending, ci_wait, provider_outage, rate_limited, budget_stop, client_pause, operator_pause, balance_exhausted, cap_daily, cap_weekly, payment_overdue, staff_suspend, upgrade, smoke_eval, provisioning, recovery, crash | open |
| `task_state` | queued, assigned, in_progress, waiting_client, waiting_operator, in_review, done, cancelled, failed | closed |
| `task_source` | tracker, chat, github, email, operator, portal | open |
| `action_kind` | **exactly [agent-repo-spec §3.5](agent-repo-spec.md#35-action-kinds--the-one-closed-vocabulary)**: message.ack, message.progress, message.retract, message.reply, message.post, message.external, email.send, comment.progress, issue.comment.internal, comment.issue, comment.pr, issue.create, issue.update, issue.transition, issue.assign, issue.close, label.add, branch.push, branch.delete, branch.push_default, branch.force_push, pr.draft, pr.ready, pr.review, pr.merge, deploy.preview, deploy.production, dependency.add, migration.run, spend.external, secret.read, repo.create, webhook.create, secret.write, repo.delete, repo.settings, member.invite (37 kinds; gate classes A / R / G / C / F there) — class C `deploy.production` and `pr.merge` need the client's explicit approval (never trusted; `pr.merge` only where the owner enabled "agent may merge"; only `deploy.production` may carry a standing consent, automated agents under `no_gate`); `deploy.preview` is never trusted; class F `branch.push_default`, `branch.force_push`, `repo.delete`, `repo.settings`, `member.invite`, `secret.write` are forbidden on client repos (refused, never approvable) | closed |
| `approval_subject` | action (an `action_kind`), plan (`send-plan` → the customer accepts), cap_change, trusted_actions, instructions | closed |
| `event_kind` (task events) | message.received, mention.received, ticket.assigned, ticket.updated, ticket.commented, pr.opened, pr.commented, pr.reviewed, pr.merged, ci.status, task.created, task.state_changed, instance.state_changed, action.requested, action.executed, action.failed, approval.requested, approval.decided, operator.note, budget.threshold | open |
| `approval_state` | pending → approved \| rejected \| withdrawn \| expired \| superseded (an edited message action is `approved` with `edited = true`); expiry per subject: **24 h** for gated actions, **7 days** for plans (settings) | closed |
| `connection_kind` | slack, telegram, discord, linear, plane, github, jira, email, notion, figma | open |
| `assignment_role` | lead_operator, backup_operator, reviewer | open |
| `machine_backend` (staff DTOs only) | hetzner, proxmox, kubernetes, other_cloud, ever_node (Ever One target plugins, per-tenant policy) | open |
| `pool_kind` / `pool_status` (billing spec §5.1) | trial, ever_now_slot (an Ever Now purchase), staff_credit, everworks_postpaid, direct / pending, active, refunding, disputed, exhausted, expired, refunded, revoked, closed | open |
| usage report `status` / `delivery_state` | provisional, final / pending, sent, acked, rejected, failed | closed |
| slot booking `state` / `kind` | held, confirmed, started, completed, rescheduled, cancelled / trial, hire, team_trial, team_hire, instant | closed |
| Ever Now link `sync_state` / `badges` | requested, creating, active, paused, suspended, error, closed / agent, operated, automated, team, human | closed |
| `publication_state` | draft, published, hidden, archived (+ derived `changes_pending`, `scheduled`, `unpublished` per admin spec §5.1) | closed |
| `person_kind` | employee, contractor, alumni | closed |
| lead `source` / `status` | trial_form, contact_form, diagnosis_call, ever_now, ever_works, upwork, referral, agency_site, ever_ops_direct / new, contacted, diagnosis_booked, plan_sent, won, lost, spam | open / closed |

### 2.2 Core public shapes

```ts
type Money = { amount_minor: number; currency: "USD" | "EUR" };
type Page<T> = { items: T[]; next_cursor?: string; total?: number };
type Media = { id: string; url: string; width: number; height: number; mime: string; alt: string;
  dark?: { url: string; width: number; height: number };
  variants: { w: number; format: "avif" | "webp" | "png" | "jpeg"; url: string }[]; dominant?: string };
type Localised = { locale: Locale; locale_fallback: boolean; fallback_fields?: string[] };

type ProviderRef = { slug: string; name: string; website_url: string; logo?: Media };   // "operated by Sample Agency"
type ProviderCard = ProviderRef & Localised & { tagline: string; about?: string; counts: { agents: number;
  humans: number; teams: number }; url: string };
type MirroredPrice = { amount: Money; unit: "operated agent-hour" | "agent-hour" | "team-hour" | "member-hour" | "hour";
  block_discounts: { hours: number; pct: number }[];   // as the provider set them in Ever Now
  source: "ever_now"; synced_at: string };             // Ever Ops never shows a price it did not get from Ever Now
// Public shapes below carry NO `price` and NO `availability`: those fields exist only in client and provider
// DTOs and on the Ever Works catalogue route (§4.5). Listing sites render prices and availability from Ever Now's embed.
type EverNowLink = { handle: string; profile_url: string; kind: "agent" | "team" | "human";
  badges: ("agent" | "operated" | "automated" | "team" | "human")[];   // "operated" renders as the small label "Ops", label "Operated"
  sync_state: "requested" | "creating" | "active" | "paused" | "suspended" | "error" | "closed";
  buy_url: string };                                   // the profile's checkout on Ever Now ("Buy more on Ever Now")
type AgentCard = Localised & { slug: string; name: string; title: string; tier: Tier; categories: string[];
  chips: string[]; avatar: { light: Media; dark?: Media };
  price?: MirroredPrice;                  // client / provider DTOs and §4.5 only — never in other public responses
  provider: ProviderRef;
  operator?: { display: string; slug: string };   // absent when automated
  trialable: boolean; featured: boolean;
  managed: boolean;                       // technical flag: true = human-operated
  badge: "operated" | "automated";        // UI text "Operated" / "Automated"
  badge_explainer: string;                // one sentence, e.g. "A human operator reviews this agent's work before it reaches you."
                                          //   / "Fully automated: no operator; actions that can't be undone wait for your approval."
  team_only: boolean; teams: { slug: string; name: string }[];
  ever_now?: EverNowLink;                 // the commerce surface: hire, trial slot and top-ups happen there
  links: { trial?: string; hire?: string; github?: string };   // direct-integration hand-offs only (§4.4c), no money in Ever Ops
  availability?: Availability;            // client / provider DTOs and §4.5 only
  url: string };
type Agent = AgentCard & { bio: string[]; good_at: string[]; channels: ConnectionKind[];
  skills: string[];                       // agent track record (catalogue / agent.toml, Ever Now profile bio/portfolio)
  experience_summary: string;             // localised
  track_record: { project: string; role: string; operator?: { slug: string; display: string };
    outcome: string; from: string; to?: string }[];   // past projects the agent did with its operators
  current_release?: { version: string; released_at: string };
  operators: { slug: string; display: string; photo?: Media }[]; public: boolean;
  seo: { title?: string; description?: string }; published_rev: number; published_at: string };
// note: the public Agent omits the runtime name (client DTO denylist); the site shows "runtime" only
// as the marketing label `runtime_label` ("Claude Code", …) when the agent's profile marks it public.
type Release = { version: string; released_at: string; title: string; notes_md: string;
  evals_summary?: { passed: number; total: number; suite: string } };
type PersonCard = Localised & { slug: string; name: string; title: string; kind: PersonKind; photo: Media;
  chips: string[]; price?: MirroredPrice /* client / provider DTOs only */; provider: ProviderRef; is_operator: boolean;
  links: { upwork?: string; ever_now?: string };   // a person: the "Hire Us on Upwork" link and the Ever Now
                                                   //   human profile (e.g. now.ever.co/@agency-lead)
  teams: { slug: string; name: string; role: TeamMemberRole }[];
  socials: { name: string; link: string }[]; country?: string; featured: boolean; url: string };
type TeamCard = Localised & { slug: string; name: string; tagline: string; provider: ProviderRef;
  badges: ("team" | "operated" | "automated")[];   // "operated" when ≥ 1 operated agent, "automated" when ≥ 1 automated agent
  billing_mode: "per_member" | "team_rate";        // an Ever Now listing attribute mirrored here
  billing_mode_label: "Billed per member" | "Billed as a team";
  billing_mode_explainer: string;                  // shown under the rate on every surface:
    // per_member: "You pay each member's own hourly rate, only for the minutes that member actually works. Idle members cost nothing."
    // team_rate:  "One team rate per hour. An hour counts whenever at least one team member is working."
  price?: MirroredPrice;                           // client / provider DTOs and §4.5 only; team_rate: the team rate from Ever Now (no floor)
  lead: { slug: string; name: string; photo?: Media };
  members: { kind: "human" | "agent"; slug: string; name: string; role: TeamMemberRole; avatar: Media;
    instances?: number; managed?: boolean;           // agents only
    badge?: "operated" | "automated" | "human";
    operator?: { slug: string; name: string };       // "operated by <name>" for operated agents
    price?: MirroredPrice }[];                       // per_member: each member's rate, mirrored (client / provider DTOs only)
  concurrency: number; availability?: Availability /* client / provider DTOs and §4.5 only */;
  channels: ConnectionKind[]; chips: string[];
  ever_now?: EverNowLink; links: { trial?: string; hire?: string }; featured: boolean; url: string };
type Team = TeamCard & { description_md: string; what_we_do: string[]; min_block_hours: number;
  trial_minutes: number;                           // ≤ 240 (the trial pool)
  published_rev: number; published_at: string };   // block and trial sizes as mirrored from Ever Now
type Availability = { status: "available" | "limited" | "booked" | "paused"; next_available_at?: string;
  starts: "next_operator_slot" | "instant";          // operated agents and teams start at the next free operator slot
  concurrency?: number; note?: string };
type CatalogFeed = { feed_version: 1; provider: ProviderCard; generated_at: string; etag: string;
  agents: (AgentCard | Agent)[]; humans: PersonCard[]; teams: (TeamCard | Team)[];   // public shapes: no price, no availability
  removed?: { kind: "agent" | "person" | "team"; slug: string; redirect_to?: string }[] };   // since= deltas
```

*(Website content shapes such as `CaseStudy`, `Job`, `Testimonial` and `NavLink` are not part of Ever Ops: an agency
site builds them from its own content and enriches them from the feed.)*

Customer, provider and staff shapes (Org, Member, Engagement (with `provider: ProviderRef`, `team?:
{slug, name}`, `gate_mode`, `retention_days`, `starts_at`), EngagementTeam, Instance, Task, Approval, DiaryHour,
HoursBalance (`{purchased_min, used_min, remaining_min, pools[], buy_more_url}`), Pool (an Ever Now purchase or
trial / credit / direct pool), UsageReport, UsageStatement, ProviderUsageInvoice,
GateSettings, WaiverAcceptance, DeployConsent, SlotBooking, Connection, AuditEvent, QueueItem, OperatorSession,
DailyReport, Provider, ProviderMember, PayoutStatement, SettlementStatement, EverNowLink, ModerationItem) are the
response sketches in customer app spec §6, admin spec §4/§4A/§6
and teams-spec §5, formalised as Rust types in `crates/api/src/dto/{client,provider,staff}/*.rs`; the
OpenAPI document is their normative form.

---

## 3. Auth endpoints

> **Paths as built.** Both origins use `POST /v1/auth/magic-link`, `POST /v1/auth/magic-link/redeem`,
> `POST /v1/auth/oidc/{issuer}/authorize`, `POST /v1/auth/oidc/{issuer}/exchange` and `POST /v1/auth/sign-out`, plus
> `GET /v1/me`; the second factor is served as `/v1/staff/2fa/{enrol,confirm,present,recovery}` and
> `/v1/provider/2fa/{enrol,confirm,present,recovery}`. The `/v1/client/auth/*` and `/v1/staff/auth/*` paths, sessions,
> identities, recovery-code renewal and `/v1/client/2fa/*` below are not built.

| Method | Path | Auth | Request | Response | Errors | Events |
|---|---|---|---|---|---|---|
| POST | `/v1/client/auth/oidc/exchange` | m proxy | `{issuer: ever\|ever_id, code, code_verifier, redirect_uri, nonce}` | `{session_token, expires_at, idle_timeout_s, user, auth:{issuer, amr, auth_time}, provider_memberships[{provider:{slug,name}, roles[]}]}` | 400, 401, 503 | `user.signed_in`, `user.created` |
| POST | `/v1/client/auth/magic/login` | m proxy | `{email, next?}` | `{ok:true}` always | 429 | mail only when allowed (customer app spec §2.2) |
| POST | `/v1/client/auth/magic/verify` | m proxy | `{token}` | as exchange, `issuer: magic_link`, `amr:["email"]` | 401 | `user.signed_in` |
| POST | `/v1/client/auth/logout` | client session | — | `{end_session_url}` | | `session.revoked` |
| GET / DELETE | `/v1/client/me/sessions[/{id}]` | client session | — | list `[{id, created_at, last_seen_at, ua_family, country, current}]` / 204 (revoke; all when no id) | | `session.revoked` |
| GET | `/v1/client/me/identities` | client session | — | `[{id, issuer: ever\|ever_id\|magic_link, issuer_url, email, is_primary, federated_via?, linked_at, last_used_at}]` | | |
| POST | `/v1/client/me/identities/link` ⤴ | client session | `{issuer, code, code_verifier, redirect_uri, nonce}` (an OIDC round trip started from the account page) | the new identity | 409 `identity_link_conflict` | `identity.linked` (audit) |
| POST / DELETE | `/v1/client/me/identities/{id}/primary` · `/v1/client/me/identities/{id}` ⤴ | client session | — | 204 (DELETE sets `revoked_at`; the last identity cannot be removed → `409 precondition_failed`) | 409 | `identity.unlinked` |
| POST | `/v1/staff/auth/oidc/exchange` | admin proxy | `{code, code_verifier, redirect_uri, nonce}` | `{session_token, expires_at, account, factor:{enrolled, presented}}` | 403 `not_staff` | `staff.signed_in` |
| POST | `/v1/staff/auth/login`, `/v1/staff/auth/verify` | admin proxy | `{email}` / `{token}` | `{ok:true}` / as exchange | 401 | break-glass only while the flag `auth.staff_magic_link` is on (**off by default**), alert `auth.break_glass` |
| POST | `/v1/staff/auth/logout` | staff session | — | 204 | | |
| GET / DELETE | `/v1/staff/me`, `/v1/staff/me/sessions[/{id}]` | staff session | — | `{account, scopes[], factor, sessions[]}` | | |
| POST | `/v1/staff/2fa/enrol` | staff session | — | `{otpauth_uri, secret}` (once) | 409 enrolled | |
| POST | `/v1/staff/2fa/confirm` | staff session | `{code}` | `{recovery_codes[10]}` (once) | 422 | `staff.factor_enrolled` |
| POST | `/v1/staff/2fa/present` | staff session | `{code}` | `{presented_at}` | 401, 423 `locked` | |
| POST | `/v1/staff/2fa/recovery` | staff session | `{recovery_code}` | `{presented_at}` | 401, 423 | `staff.recovery_code_used` |
| POST | `/v1/staff/2fa/recovery-codes` | staff session, fresh factor | — | `{recovery_codes[10]}` | 403 `factor_stale` | |
| POST | `/v1/provider/2fa/{enrol,confirm,present,recovery,recovery-codes}` | `ops-app.ever.co` session with a provider membership | as the staff `2fa` routes | as the staff `2fa` routes | as staff | `provider.factor_enrolled` |
| POST | `/v1/client/2fa/{enrol,confirm,present,recovery,recovery-codes}` | `ops-app.ever.co` session | as the staff `2fa` routes — **optional** for customers, required only where the org sets `require_mfa` | as the staff `2fa` routes | as staff | `user.factor_enrolled` |

TOTP: RFC 6238; seed XChaCha20-Poly1305 under `EVER_OPS_TOTP_KEY` outside the DB (`user_totp`, shared by
staff and provider members); one acceptance per time step (compare-and-set); a seed rewrite
de-authenticates every session of the account (Ever Now `totp.rs`).

---

## 4. Public endpoints (`/v1/public`, no auth)

All GETs take `?locale=`, return ETags, `404 not_found` for unknown slugs, `410 gone` (+ `Location`
when a redirect exists) for archived ones, and only **published, moderation-approved** revisions of
**active** providers. Every catalogue object carries its `provider`.

### 4.1 Catalogue

| Method | Path | Query | Response |
|---|---|---|---|
| GET | `/providers` | `kind`, `has` (`agents`\|`teams`\|`humans`) | `Page<ProviderCard>` |
| GET | `/providers/{slug}` | | `ProviderCard` |
| GET | `/agents` | `provider` (repeatable), `category`, `tier`, `featured`, `trialable`, `team` (member of), `sort` (`position`\|`name`), `fields` (`card`\|`full`) | `Page<AgentCard\|Agent>` (no price, no availability) |
| GET | `/agents/{slug}` | | `Agent` |
| GET | `/agents/{slug}/releases` | `cursor`, `limit` | `Page<Release>` (published, newest first) |
| GET | `/people` | `provider`, `kind`, `featured`, `active` (default true), `operators_only` | `Page<PersonCard>` |
| GET | `/people/{slug}` | | `PersonCard & {bio}` (the site adds its own case-study links) |
| GET | `/teams` | `provider` (repeatable), `category`, `featured`, `sort` (`position`\|`name`), `fields` (`card`\|`full`) | `Page<TeamCard\|Team>` (teams-spec §5; no price, no availability) |
| GET | `/teams/{slug}` | | `Team` |
| GET | `/technologies`, `/tech-categories`, `/categories` | `active` | `{items:[…]}` (platform facets) |
| GET | `/sitemap-entries` | `kind` (`agents`\|`teams`\|`providers`), `provider` | `{items:[{path, locales[], lastmod}]}` — paths are the provider site's own when it registered a URL template, else `ops-app.ever.co` profile paths |
| GET | `/media/{id}/{filename}` | `w`, `format` | binary, immutable |
| GET | `/trial-eligibility` | `domain`, `provider` | `{trial_available}` (30/min/IP) |
| GET | `/legal/{kind}/current` | | `{kind, version, effective_at, url}` (Ever Ops's own documents) |

*Not in Ever Ops (the agency site serves them from its own content model):*
`/case-studies[/{slug}]`, `/project-categories`, `/tags`, `/testimonials`, `/logos`, `/jobs[/{slug}]`,
`/packages`, `/team-stats`, `/nav`, `/footer-products`, `/pages-meta`, `/redirects`, `/preview/{token}`
for site entities. *(Hire-Us "packages" read live prices from Ever Now's embed API.)*

**No prices, fees or availability on public routes.** There is no `/prices`, `/fees` or `/availability`
route: prices, block discounts, availability and next slots for any public page come from **Ever Now's public
embed API**; Ever Ops's own activation and start pages show price-free cards. The one exception is
the Ever Works catalogue route (§4.5), which Ever Works reads server-to-server.

### 4.2 Forms and events

| Method | Path | Request | Response | Errors | Events |
|---|---|---|---|---|---|
| POST | `/forms/trial` | `{provider, name, work_email, company, task, repo_url?, chat_tool, tracker, preferred_agent?, preferred_team?, locale, page_path, consent:true, anti_spam}` — Ever Ops's own `/start` page for **directly integrating providers**; agency sites use `POST /v1/provider/leads` (§5A) instead; a profile listed on Ever Now answers `409 buy_on_ever_now {buy_more_url}` with its **trial slot** link (the application, approval and $9 fee happen in Ever Now) | `202 {received:true, lead_id, next:"check_email"}` | 422, 409 `trial_already_used` / `buy_on_ever_now`, 429 | `lead.created{source:ever_ops_direct}` once the e-mail link is confirmed (`email_verified_at`), `trial.requested` (a lead only — the buyer then applies and the provider approves; no money in Ever Ops) → e-mail with `https://ops-app.ever.co/trial?lead=<token>` (claimed via `GET/POST /v1/client/trial-requests/{token}[/claim]`, customer app spec §6.8); provider desk tile |
| POST | `/events` | `{anon_id, events:[{name, at, path, locale, props}]}` | `204` | 422, 429 | rows in `analytics_events`; worker `analytics.forward_posthog` (public `ops-app.ever.co` pages only) |

*Not in Ever Ops: `/forms/contact`, `/forms/application`, `/forms/subscribe`, `/uploads`
(resumes). An agency's contact, careers and newsletter forms are its own; a trial or hire intent reaches
Ever Ops as a provider lead or a hand-off (§4.4).*

`anti_spam = {website: "", ft}`. Handling for the trial form (**honeypot + per-IP / per-account rate limits +
e-mail verification**, no third-party captcha; Turnstile only if abuse appears):

1. Honeypot non-empty, or `ft` invalid/expired/too fast (signed by the `ops-app.ever.co` server) → the same
   success response with a random id, nothing created, `form.spam_dropped` logged.
2. Rate limits (§1.8) per IP and per e-mail; then an **e-mail verification** link — the lead reaches the provider
   only after the link is confirmed (`leads.email_verified_at`); unconfirmed submissions expire after 24 h.
3. Trials: `company_key` = registrable domain of `work_email`; free-mail and disposable domains are
   refused (`trial_blocked_domains`); one trial per `company_key` **per provider** (`trial_already_used`).
4. Stored with `locale`, `page_path`, `utm`, `consent`; the IP column holds the request IP only where
   the data model keeps it (`leads.ip`) under its retention rule (applicant PII anonymised 12 months after the
   lead closes or on request, `anonymised_at`).
5. Mail goes through `mail_outbox` in the same transaction as the row; delivery retries never affect
   the response. *(The row is the record, mail is the notification: storing never waits on mail.)*

### 4.3 OG and meta

| Method | Path | Response |
|---|---|---|
| GET | `/og/{kind}/{slug}.png?locale=&v=` | PNG 1200×630 (`share` plugin, resvg); kinds `agent`, `team`, `provider`, `release` (the site's own `page`, `case-study`, `job` OG images are served by the site) |
| GET | `/v1/meta`, `/v1/openapi.json`, `/healthz`, `/readyz` | build info; OpenAPI 3.1; liveness; readiness (DB, migrations; Valkey degraded allowed) |

### 4.4 Catalogue read API for agency sites (feed, hand-off)

> **Sales doors only.** `integrates_via` governs **sales doors** (direct hire and trial, leads, signed hand-off links) and not operations. An `ever_now_only` provider (Sample Agency) never calls the feed or the doors below, but its own client front may read its engagements and file end requests by key (§5A.4; [`provider-front-handoff-spec.md`](provider-front-handoff-spec.md) §3).

How an agency website that **integrates with Ever Ops directly** (hosted or self-hosted Ever Ops) reads the
**operational facts** of its humans, agents and teams (names, titles, badges, operators, releases, availability,
next slot) and their **Ever Now profile links** from Ever Ops, and hands buyers into Ever Ops for operations.
**Prices and live availability for third-party pages come from Ever Now's public embed API, not from
Ever Ops**; the feed carries **no prices and no availability**. **sample-agency.example.com does not
call these endpoints**: Sample Agency integrates with Ever Now only — its pages render from Ever Now's embed
API and its buttons go to Ever Now; Sample Agency's catalogue lives in Ever Ops and reaches Ever Now
through "List on Ever Now" (§5A.2a). Two pieces, keyed by the provider's slug (examples use a fictional agency
`northwind`):

**(a) Catalogue feed** — server-side fetch by the site (SSR/ISR), cached by ETag.

| Method | Path | Query | Response |
|---|---|---|---|
| GET | `/v1/public/providers/{slug}/catalog` | `locale`, `kinds` (`agent,person,team`; default all), `fields` (`card`\|`full`), `since` (RFC 3339: only changed entries + `removed[]`) | `CatalogFeed` (§2.2). Strong `ETag` over (feed body); `If-None-Match` → `304`; `Cache-Control: public, max-age=60, stale-while-revalidate=300`. Only published, approved entries in `published_locales`; per-field English fallback flagged in `fallback_fields` |
| GET | `/v1/public/providers/{slug}/catalog/{kind}/{entity_slug}` | `locale`, `preview` (token, §1.3) | one `Agent` / `PersonCard` / `Team` (the preview token returns that draft revision with `no-store`) |

Freshness: a publish or an Ever Now link change bumps the feed ETag within 5 s (outbox `catalog.published`,
`catalog.ever_now_link.changed`); providers that registered an outbound webhook (§5A `provider.settings.write`) also
receive `catalog.changed {kinds, slugs[]}` to revalidate immediately. Target: a change is visible on the agency
site ≤ 60 s (admin spec §5.2).

**(b) Live rate / availability — Ever Now's embed.** Ever Ops serves no embed script or rate card: prices,
discounts, availability, next slots and the buy buttons are rendered from Ever Now's public embed API.
`providers.site_origins` only governs hand-off referrer checks and the provider portal's preview frame.

**(c) Hand-off into Ever Ops** — the "Try with <provider>" / "Hire with <provider>" buttons of a **direct**
integration (operations only: the engagement carries no money in Ever Ops; the agency bills outside, or sends the
buyer to the profile's Ever Now checkout).

| How | Request | Result |
|---|---|---|
| Plain intent link (no PII) | `https://ops-app.ever.co/start?provider=northwind&agent=<agent-slug>&intent=trial` (or `team=<team-slug>`, `intent=hire`) | the start page shows the entry, asks the buyer to sign in, then continues as door "agency site" (customer app spec §4) |
| Signed link (no server call) | the same URL plus `&sig=<HMAC-SHA256 over the query with the provider's hand-off key>&exp=` (key from `providers.handoff_key_ref`, rotated in the provider portal) | the engagement is `channel = direct`, `direct_source = provider_site`; the provider attribution is trusted only when the signature verifies (unsigned links keep `provider` as a hint until the provider confirms) |
| Lead hand-off (site collected a form) | `POST /v1/provider/leads` with an `ops_prov_` key (§5A) `{name, work_email, company, task, intent, agent?, team?, chat_tool?, tracker?, repo_url?, consent, source_page}` | `201 {lead_id, start_url: "https://ops-app.ever.co/trial?lead=<token>"}` — the site e-mails or redirects the buyer to `start_url`; the lead token (`handoff_tokens.kind = trial_lead`) prefills the trial wizard |

All three create or reuse a `leads` row with `provider_id`, `source = agency_site`, `source_site`. A hand-off for a
profile whose provider sells it on Ever Now (`integrates_via ≠ direct_only`) and `intent = hire` is redirected to
the profile's Ever Now checkout (`buy_on_ever_now`).
Hand-off redemption (`/v1/client/handoffs/*`) is in §5.6. A provider whose `integrates_via = ever_now_only`
(Sample Agency) gets `403 forbidden` on `POST /v1/provider/leads` and its signed hand-off links are not issued
(the portal hides the hand-off key) — the guard keeps such a provider's sales on Ever Now by construction.

### 4.5 Ever Works catalogue route (the one public route with prices)

| Method | Path | Query | Response |
|---|---|---|---|
| GET | `/v1/public/catalogue` | `channel=ever_works` (required; any other value → `422`), `locale`, `provider` (repeatable) | `{data: [{provider: {slug, name}, slug, kind: agent\|team, name, title, tier, tags[], badges[], rate: {amount_minor, currency, unit, price_source: "ever_now", read_at}, avatar_url (`ops-media.ever.co`), summary, trial_minutes, scopes[], available: bool, profile_url, members[]? (teams), billing_mode? (teams)}], version}` — only profiles of providers that enabled the Ever Works channel; `rate` is the newest `ever_now_price_mirror` row (never an Ever Ops price) and `available = false` when the profile is paused for capacity (integrations §3.2, §1.5 steps 4–5). `Cache-Control: public, max-age=3600` (Ever Works caches 1 h) |

The DTO denylist exempts only this route from the "no price / no availability on public routes" rule (§1.10).

## 5. Client endpoints (`/v1/client`)

`ops-app.ever.co` session with an org membership, or customer API key with the listed scope. Org membership
is checked on every call: other orgs' ids answer `404`. Resources addressed without `{org}`
(`/instances/{id}`, `/approvals/{id}`, …) are resolved through their org and checked the same way.
Suspended org: reads allowed, writes `403 org_suspended`. An org may hold engagements
with **several providers**: every engagement, instance, approval, diary hour, purchase and usage report carries
`provider: ProviderRef` ("operated by Sample Agency") and list endpoints accept `?provider=<slug>`. A
suspended **provider** leaves its engagements readable; pause works, resume answers `409
paused_by_staff`. 🔁 = `Idempotency-Key` required; ⤴ = step-up (`reauth_required`).

### 5.1 Me, orgs, members, security

| Method | Path | Role / key scope | Request → Response | Errors | Events |
|---|---|---|---|---|---|
| GET | `/me` | session | → `{user, memberships[{org_id, name, role}], provider_memberships[{provider:{slug,name}, roles[], factor_presented}], active_org_id, mfa:{satisfied}, legal:{pending[]}, onboarding_step, pending_handoff?:{kind, provider, agent?, team?}, flags{}, unread_notifications}` | | |
| PUT | `/me/active-org` | session | `{org_id}` → 204 | 404 | |
| PATCH | `/me` | session | `{name?, timezone?, theme?, analytics_opt_out?}` → user | 422 | `user.updated` |
| GET / PUT | `/me/notification-prefs` | session | `{events:{<event>:{in_app, email}}, daily_report:{enabled, send_at_local}}` | | |
| GET | `/notifications` · POST `/notifications/read` | session | `?unread&cursor` · `{ids[]}\|{all:true}` | | |
| POST | `/orgs` | session | `{name, country, timezone, website?, size?}` → `201 Org` (caller = owner) | 409 | `org.created` |
| GET / PATCH | `/orgs/{org}` | any / owner | → Org · `{name?, country?, timezone?, website?, size?}` + `If-Match` | 409 `stale` | `org.updated` |
| POST | `/orgs/{org}/logo` | owner | multipart image → `{logo_url}` | 413, 415 | |
| GET | `/orgs/{org}/legal/requirements` · POST `…/legal/acceptances` | owner | `{documents[{kind, version}]}` → requirements with `accepted_at` | 422 | `legal.accepted` (audit) |
| GET | `/orgs/{org}/dashboard` | any | → dashboard (customer app spec §6.1) | | |
| GET | `/orgs/{org}/members` | any | → `Page<Member>` | | |
| POST | `/orgs/{org}/invitations` 🔁 | owner (session) | `{email, role}` → `201 {id, expires_at}` | 409 member | `invitation.created` (mail) |
| POST | `/orgs/{org}/invitations/{id}/resend` · DELETE `…/invitations/{id}` | owner | → 204 (DELETE = revoke) | | `invitation.revoked` |
| GET | `/invitations/{token}` · POST `/invitations/{token}/accept` | session | `{accept_as_current_email?}` → `{org, role, inviter}` | 410 `expired` | `member.joined` |
| PATCH / DELETE | `/orgs/{org}/members/{user}` ⤴ | owner (session) | `{role}` → Member / 204 (DELETE ends the membership; row kept) | 409 `last_owner`; 403 for staff members | `member.role_changed`, `member.removed` |
| POST | `/orgs/{org}/support-requests` | owner, member | `{kind: staff_change\|memory_export\|other, message}` → `{id}` | | desk tile |
| PATCH | `/orgs/{org}/security` ⤴ | owner (session) | `{require_mfa?, allow_magic_link?, invite_domains[]?}` | 403 `mfa_required` (owner must satisfy MFA first) | `org.security_changed` |
| POST / DELETE | `/orgs/{org}/deletion-request` ⤴ | owner (session) | `{confirm_name, reason?}` → `{scheduled_for}` / 204 (cancel) | 409 `precondition_failed {checks[]}` | `org.deletion_requested` (staff processes; data retention rules apply) |
| GET / POST | `/orgs/{org}/api-keys` · DELETE `…/api-keys/{id}` | owner (session) | `{name, scopes[], expires_at?}` → `201 {id, key}` (raw key once) / 204 (revoke) | 422 | `api_key.created`, `api_key.revoked` |

### 5.2 Engagements, trials, instances, approvals, diary

| Method | Path | Role / key scope | Request → Response | Errors | Events |
|---|---|---|---|---|---|
| GET | `/orgs/{org}/engagements` · GET `/engagements/{id}` | any / `engagements:read` | `?state&provider` → `Page<Engagement>` / Engagement (`provider`, `team?`, `channel`, `gate_mode`, `retention_days`, `starts_at`, `ever_now?: EverNowLink`) | | |
| GET | `/engagements/{id}/team` | any / `engagements:read` | → `EngagementTeam` (teams-spec §5): `{team?:{slug, name, lead:{name, photo}, billing_mode: per_member\|team_rate, billing_mode_label, billing_mode_explainer, price?: MirroredPrice, hours:{used_min, remaining_min?}}, members:[{kind: human\|agent, name, role, avatar, instance_id?, state?, hours_week_min, managed?, badge?: operated\|automated\|human, operator?:{name}, price?: MirroredPrice, reported_week_min?, replaced_at?}], humans[{name,title,avatar_url,contract:{kind:"ever"\|"upwork"\|"direct"\|"team",url?}}], staff[{name, avatar_url, badge}], kickoff:{written_at?, brief_url?}, report:{latest_date?, url?}}`; for a solo-agent engagement `team` is absent and `members` lists the agents and contracted humans | | |
| GET | `/engagements/{id}/{hours,settings}` | any / `engagements:read`, `billing:read` | `?from&to&group=day\|week\|instance\|member` (minutes in 6-minute increments, nearest, per instance per day; team engagements by mode: `team_rate` → `team_hours` series = reported team minutes, plus member evidence; `per_member` → `member_hours` series = each member's reported minutes; human engagements → `human_hours` from approved time logs) | | |
| GET | `/engagements/{id}/balance` | any / `billing:read` | → `HoursBalance {purchased_min, used_min, refunded_min, remaining_min, pools:[{id, kind: trial\|ever_now_slot\|staff_credit, minutes_total, minutes_remaining, purchased_at?, expires_at? (Ever Now's, mirrored into `entitlement_pools.valid_until` — validity is Ever Now's), first_purchase, money_back_until?, ever_now_slot_id?}], buy_more_url}` — the engagement's minute pools; Ever Now purchases are imported from `time.slot_won`; `buy_more_url` = the profile's checkout on Ever Now with `engagement_ref`; direct engagements answer `{remaining_min: null, note: "billed by <provider> outside Ever Ops"}` | | |
| GET | `/engagements/{id}/usage-reports` | any / `billing:read` | `?from&to` → `[{billing_day, status: provisional\|final, version, previous_minutes, minutes, unit, by_instance[], by_member[], drawn_from[{slot_id, minutes}], expired[{slot_id, minutes}], delivery_state, acked_at?}]` — the §8B report exactly as sent to Ever Now (late events as new final versions); empty for direct engagements | | |
| GET | `/engagements/{id}/schedule` | any / `engagements:read` | → `{starts_at, kind: trial\|hire\|team_trial\|team_hire\|instant, state, operator?:{name}, message}` — e.g. "Your trial starts at the next free operator slot: Tue 12 Nov, 09:00"; automated agents: "Starts now" | | |
| PATCH | `/engagements/{id}/caps` | owner | `{weekly_cap_min?, instances[{instance_id, weekly_cap_min?}]}` | 422 | `engagement.caps_changed` |
| GET / PUT | `/engagements/{id}/routes` | any / owner | `[{connection_id, resource_ref, instance_id}]` + `If-Match` | 409 `stale` | `routes.changed` |
| PATCH | `/engagements/{id}/settings` | owner | `{members_can_approve?, notify_thresholds_pct[]?}` (the engagement settings columns, data-model §4.3) | | |
| GET / PUT | `/engagements/{id}/retention` ⤴ (PUT) | any / owner (session) | `{retention_days}` (7–180, default 30) → `{retention_days, retention_until?}`; the workspace export is kept that long after offboarding, then wiped | 422 `validation` (`out_of_range`) | `engagement.retention_changed` → `config.update` to the runtime (§7) |
| GET | `/trial-requests/{token}` · POST `…/{token}/claim` | session | lead token from the trial form or an agency-site lead (`handoff_tokens.kind = trial_lead`); `{org_id?}` → `{provider, company, work_email_masked, task, preferred_agent?, preferred_team?, source_site?}` | 410 `expired`, 409 | `trial.claimed` → prefills the trial **application** (`POST /v1/client/trials`, direct door) |
| POST | `/v1/client/trials` 🔁 (apply — **direct door only**) | owner, member (session) | `{org_id, provider, agent? \| team?, description (≥ 40 chars: what you want done), repo_urls[]?, chat_tool?, tracker?}` → `201 {id, status:"applied", provider, path:"direct"}`; for a profile listed on Ever Now → `409 buy_on_ever_now {buy_more_url}` = its **trial slot** (application, approval and the $9 fee happen in Ever Now) | 409 `trial_already_used` (a grant or an open application for this company at this provider), 422 | `trial.applied` → the provider's trial-approval queue |
| GET | `/v1/client/trials` · `/v1/client/trials/{id}` (status) | any member | `?org&provider` → `[{id, provider, agent?, team?, path: ever_now\|direct, status: applied\|approved\|declined\|expired (Ever Now's trial states), decision_note?, verification?:{paid_on_ever_now_at}, grant?:{id, trial_minutes (≤ 240), minutes_used, scheduled_start, expires_at, instance_id?, state}, timeline[]}]` — Ever Now trials appear once `trial.applied` / `trial.approved` arrive and the grant once `time.slot_won` with `sale_type = trial` arrives (§8.2); the $9 fee is paid in Ever Now (no Ever Ops route) | | |
| GET | `/orgs/{org}/instances` · GET `/instances/{id}` | any / `instances:read` | → `Page<Instance>` / Instance (client DTO: no machine/runtime/model data) | | |
| POST | `/instances/{id}/pause` · `/resume` 🔁 | owner, member / `instances:control` | `{reason?}` → `202 {state}` | 409 `no_hours\|cap_reached\|paused_by_staff\|payment_overdue\|invalid_state` | `instance.pause_requested` / `instance.resume_requested` → commands |
| PATCH | `/instances/{id}` | owner, member | `{display_name\|null}` | 409 `name_taken` | `instance.renamed` |
| GET / PUT | `/instances/{id}/instructions` | any / owner, member | `{text, base_version}` → `{version, status, history[]}` | 409 `version_conflict` | `instance.instructions_updated` (operator reviews before the agent uses them) |
| GET | `/orgs/{org}/tasks` · GET `/tasks/{id}` | any / `tasks:read` | `?instance&state&from&to` → `Page<Task>` / Task + client-safe events | | |
| GET | `/instances/{id}/diary` | any / `diary:read` | `?from&to&kind&task&has_note&billable_only&cursor&limit` → hour buckets | | |
| POST | `/instances/{id}/diary/exports` 🔁 · GET `/exports/{id}` | owner, member / `exports:create` | `{from, to, format, include_screenshots}` → `202 {export_id}` · `{status, progress_pct, download_url?, expires_at?}` | 410 `expired` | `export.requested`, `export.ready` |
| GET | `/orgs/{org}/approvals` · GET `/approvals/{id}` | any / `approvals:decide` or `instances:read` | `?state=pending\|decided\|all&subject&kind&engagement&approver=buyer\|operator&cursor` — **buyer approvals** (`approver_kind = buyer`): the gated actions of **automated** agents under `buyer_approves` (the agent repo's `outbound_requires_approval` kinds, e.g. `message.external`, `deploy.preview`, `branch.delete`) and untrusted kinds under `provider_decides`, plus **every `deploy.production` and every `pr.merge`** in every mode (after the operator's review for operated agents), plus plans, cap changes and trusted-action proposals (`subject`); each carries `{subject, agent?:{name, badge}, action? (action_kind), env?, preview, risk_note, gate_mode, expires_at}` — expiry **24 h** for gated actions, **7 days** for plans; actions that passed without a human decision (`auto_decision: trusted_action_kind\|no_gate\|deploy_consent`) are listed under `state=decided` for the audit | | |
| POST | `/approvals/{id}/decision` 🔁 | owner (member if `members_can_approve`; `deploy.production` and `pr.merge`: owner only) / `approvals:decide` | `{decision: approve\|reject, comment?, edited_payload?}` → Approval (`edited_payload` only for buyer approvals of message actions; the approval becomes `approved` with `edited = true`) | 409 `already_decided`, 410 `expired`, 422 `comment_required` | `approval.decided` → gateway executes/drops; an approved `deploy.production` sets the runtime's `production_deploy_approved` for that one deploy (`config.update`, §7); an expired buyer approval drops the action and tells the agent; a re-requested action marks the older approval `superseded`, a cancelled task `withdrawn` |
| GET | `/orgs/{org}/daily-reports` | any / `diary:read` | `?from&to&engagement&provider` → sent reports (one per engagement per day; team reports have a section per member) | | |

### 5.2A Human engagements (single human hours, no machines — operations only)

Humans keep their **"Hire Us on Upwork"** links **and** get a **Ever Now human profile** in the provider's seller
workspace (e.g. `now.ever.co/@agency-lead`) — an Ever Now purchase of a human arrives like any other (§8.2) and
Ever Ops operates it (`people.sold_alone_in_ops` defaults to true). In Ever Ops a human engagement (`kind = human`, no
instances) is **operations only**: **time logs** the human records in the provider portal (timer or manual), the
buyer's weekly approval, and the usage report (Ever Now channel) or a record (Upwork, direct). A Gauzy sync for
direct engagements (`timesheets.sync_gauzy`) is off by default.

| Method | Path | Role / key scope | Request → Response | Errors | Events |
|---|---|---|---|---|---|
| POST | `/orgs/{org}/engagements` 🔁 (as §5.6, `person`) | owner | `{provider, person: <slug>, intent: hire, hours?}` → `202 {engagement_id, kind:"human", state:"draft", next}` (direct door, no money in Ever Ops) | 409 `invalid_state` (person not sold alone), 409 `buy_on_ever_now` | `engagement.requested` |
| GET | `/engagements/{id}/time-logs` | any / `billing:read` | `?from&to&status=pending\|approved\|rejected\|reported&cursor` → `Page<{id, person:{name, photo}, started_at, ended_at, minutes, description, task_ref?, evidence[], status, logged_via: portal_timer\|manual}>` | | |
| POST | `/time-logs/{id}/approve` · `/time-logs/{id}/dispute` 🔁 | owner (member if `members_can_approve`) / `approvals:decide` | `{}` / `{reason ≥ 20 chars, minutes_disputed}` → time log; unapproved logs auto-approve after 72 h (setting); a dispute is accepted within `DISPUTE_WINDOW_DAYS` (14) of the log | 409 `already_decided`, 410 `expired` (window passed) | `time_log.approved`, `time_log.disputed` → provider desk |
| GET | `/engagements/{id}/human-summary` | any / `billing:read` | `{week:{logged_min, approved_min, reported_min}, balance_min?, next_report_at}` | | |

Human engagements produce no invoices in Ever Ops: approved minutes go into the engagement's usage report
(Ever Now channel) or stay a record (Upwork contract, direct engagement billed by the agency).

### 5.2B Gate mode, waivers and production deploys

The customer chooses the gate mode per engagement; operated (managed) agents keep the operator gate in every mode.
`deploy.production` needs the client's **explicit** approval in **every** mode: one-off per deploy, or — **only for
automated agents under `no_gate`** (nobody else to ask) — a **standing approval given once at activation as a
separate explicit opt-in**, recorded as a consent artefact (`deploy_consents`); operated agents ask the client each
time even under `no_gate`. `pr.merge` always needs the client's one-off approval (never trusted, never standing). A
waiver never covers deploys or merges, and the provider's trusted kinds under `provider_decides` can never include
`deploy.*` or `pr.merge`.

| Method | Path | Role / key scope | Request → Response | Errors | Events |
|---|---|---|---|---|---|
| GET | `/engagements/{id}/gate` | any / `engagements:read` | → `GateSettings {gate_mode, waiver_ref?, waiver?:{gate_mode, version, accepted_by, accepted_at}, trusted_action_kinds[] (provider_decides; set by the provider; agent-repo §3.5 kinds), deploy_envs[], production_deploy_approved, deploy_consents[{env, accepted_by, accepted_at}] (automated agents under no_gate only), waiver_texts:{provider_decides:{version, url}, no_gate:{version, url}}, deploy_consent_text:{version, url}}` — the same field names the runtime receives (§7) | | |
| PUT | `/engagements/{id}/gate` 🔁 ⤴ | owner (session) | `{gate_mode, waiver_version?}` — `provider_decides` / `no_gate` need `waiver_version` = the current text version, which records a `waiver_acceptances` row (who, when, text version, the trusted list shown); back to `buyer_approves` withdraws the waiver and any deploy consent | 409 `waiver_required`, 409 `stale` | `engagement.gate_mode_changed` (customer + provider audit) → `config.update` to every instance (§7) |
| PUT | `/engagements/{id}/deploy-envs` ⤴ | owner (session) | `{envs: ["production", "staging", …]}` — "agent may deploy to <env>" (default none) | 422 | `engagement.deploy_envs_changed` → `config.update` |
| POST / DELETE | `/engagements/{id}/deploy-consents[/{env}]` 🔁 ⤴ | owner (session) | `{env, consent_version}` — **only while `gate_mode = no_gate` and only for the engagement's automated agents**, as a separate checkbox at activation (or later from settings): records the standing approval of `deploy.production` to `env` for those agents; DELETE withdraws it | 409 `invalid_state` (not `no_gate`, or no automated agent on the engagement), 403 `deploy_not_enabled` | `engagement.deploy_consent_given` / `_withdrawn` → `config.update` (`production_deploy_approved`) to the automated instances |

### 5.2C Retention

`GET / PUT /engagements/{id}/retention` (§5.2 table): 7–180 days, default 30; the value travels to the
runtime and to Ever One (the export's `retention_days`), which keeps the verified workspace export in its archive
storage that long after offboarding and then wipes it (keys deleted, resources verified gone); Ever One enforces
`retention_until` + 7 days' grace itself, independent of Ever Ops's timer.

### 5.3 Connections

| Method | Path | Role | Request → Response | Notes |
|---|---|---|---|---|
| GET | `/orgs/{org}/connections` | any | → `Page<Connection>` | |
| POST | `/orgs/{org}/connections/{provider}/start` | owner (session) | `{instance_id?, reconnect_id?}` → `{authorize_url}` or `{deep_link, code, expires_at}` (Telegram) | `state` = signed `{org, provider, user, nonce, exp 10 min}` |
| POST | `/connections/{provider}/complete` | owner (session) | `{state, code?, installation_id?, setup_action?, guild_id?}` → Connection | the app's `/connections/callback/<provider>` route calls it; tokens are stored as **ciphertext in `connection_secrets`** under `EVER_OPS_CONNECTORS_KEK` (one model), never in plaintext, never returned; `connection.created` / `connection.failed` (`{provider}` in these paths is the **tool** — github, slack, … — not the agency) |
| POST | `/orgs/{org}/connections/plane/token` · `/orgs/{org}/connections/email` | owner (session) | `{base_url, workspace, token}` · `{sender_domains[]}` → Connection | self-hosted Plane token is write-only; e-mail creates `<agent-slug>.<org-short>@ops-agents.ever.co` |
| POST | `/connections/{id}/verify-email` | owner | `{code}` | |
| GET / PUT | `/connections/{id}/resources` | any / owner | `{selected[]}` → `[{ref, label, selected}]` | repos, channels, teams the agent may use |
| POST | `/connections/{id}/test` | owner | → `{ok, detail}` | 502 `connection_failed` |
| PATCH / DELETE | `/connections/{id}` ⤴ (DELETE) | owner (session) | `{label}` / → `202` (disable + revoke at the provider; row kept) | `connection.disabled` |

A customer's connection is shared by every engagement of that org; routes (`/engagements/{id}/routes`)
decide which provider's instances may use which resource, so a Slack workspace can host a channel per
provider. Tool specifics: **GitHub** — the agent's GitHub App (connector-gateway spec; was "Ever Agents") (`installations/new?state=…`, `installation_id`,
`setup_action`); repository list maintained from `installation_repositories` webhooks. **Slack** —
OAuth v2, bot scopes `chat:write chat:write.customize channels:history groups:history
app_mentions:read users:read reactions:write files:read`. **Linear** — OAuth2
`read,write,issues:create,comments:create`. **Plane Cloud** — OAuth; self-hosted — token. **Jira** —
Atlassian 3LO `read:jira-work write:jira-work offline_access`. **Discord** — bot invite (permissions:
send, read history, threads) returning `guild_id`. **Telegram** — deep link
`https://t.me/<agent_bot>?startgroup=<code>`; the bot receives `/start <code>` (§8.6) and binds the chat.
**Notion / Figma** — read-only OAuth, optional.

### 5.4 Hours balance and usage (no checkout)

Ever Ops has **no checkout, quote, payment method, billing profile, invoice or fee** (Now-vs-Ops boundary). It shows
the hours the buyer bought on Ever Now (mirrored from the webhooks) and what it reported as used; every "buy" is a
link to the profile's checkout on Ever Now.

| Method | Path | Role / key scope | Request → Response | Errors | Events |
|---|---|---|---|---|---|
| GET | `/orgs/{org}/hours` | owner, member, viewer / `billing:read` | → `{providers:[{provider, engagements:[{id, name, balance: HoursBalance, price?: MirroredPrice}]}], week:{reported_min, cap_min?, by_provider[]}}` — hours bought from one provider draw only on that provider's work; each balance carries its `buy_more_url` (Ever Now) | | |
| GET | `/orgs/{org}/purchases` | owner, viewer / `billing:read` | `?provider&engagement` → `Page<Pool>` of kind `ever_now_slot` (the view `purchases_in`: `{id, provider, engagement?, minutes_total, minutes_remaining, purchased_at, expires_at? (Ever Now's), first_purchase, money_back_until?, status, ever_now_slot_id, ever_now_url}`) — receipts, invoices and money-back requests are on Ever Now | | |
| GET | `/orgs/{org}/usage-statements[/{id}]` · `…/{id}/pdf` · `…/{id}.csv` | owner, member, viewer / `billing:read` | the **weekly usage statement** per provider (billing spec §10.4): lines per instance / team / human per day, the Ever Now slots drawn from, balances, adjustments; not a tax document, asks for no payment | | |
| GET | `/orgs/{org}/usage-reports` | owner, viewer / `billing:read` | `?from&to&provider&engagement` → the day reports of §5.2 across engagements, CSV with `?format=csv` | | |
| GET / PUT | `/orgs/{org}/billing/profile` ⤴ (PUT) | owner | re-scoped: `{statement_name, statement_emails[], billing_tz}` — the billing day/week and who receives statements; no address, VAT id or payment data | 422 | `billing_profile.updated` |

There is no quote, checkout, portal, fee or invoice route (none existed in this new API): every buy, receipt and
refund is a link to the matching Ever Now page.

### 5.5 Audit, exports, analytics, outbound webhooks

| Method | Path | Role / key scope | Request → Response | Events |
|---|---|---|---|---|
| GET | `/orgs/{org}/audit` · `/orgs/{org}/audit.csv` | owner, viewer / `audit:read` | `?actor_kind=member\|agent\|operator\|staff\|system&action&target&from&to&cursor` | |
| POST / GET | `/orgs/{org}/exports` 🔁 ⤴ | owner (session) | full export (org, members, engagements, diary JSON, approvals, waivers and deploy consents, audit CSV, usage reports CSV, connections without secrets) → `202 {export_id}` / list (`exports` table) | `export.requested` → job `export.build` (zip in Ever Ops's object storage, `EVER_OPS_STORAGE = s3\|fs`, signed link 24 h). The **workspace** export of an ended engagement is a different thing: it lives in Ever One's archive storage and reaches the customer re-encrypted to the org's age public key (`organizations.export_age_recipient`, registered at activation) or as a 72 h audited link |
| POST | `/analytics/events` | session | `{events[{name, at, props}]}` (≤ 20) → `202` | `analytics_events` rows (13-month retention), then forwarded to PostHog by `analytics.forward_posthog` (ids only, honouring `analytics_opt_out`; outbound path in §9) |
| GET / POST | `/orgs/{org}/webhook-endpoints` · POST `…/{id}/test` · DELETE `…/{id}` · GET `…/{id}/deliveries` | owner / `webhooks:manage` | `{url (https, public IPs only), events[]}` → `201 {id, secret}` (once) / disable | `webhook_endpoint.created` |

Outbound customer events (Standard Webhooks: `webhook-id`, `webhook-timestamp`, `webhook-signature:
v1,<base64 HMAC-SHA256 of "{id}.{ts}.{body}">`; retries 5 m, 30 m, 2 h, 6 h, 24 h; Ever Now
`plugins/webhooks`): `instance.state_changed`, `task.done`, `approval.requested`,
`approval.decided`, `diary.hour_closed`, `daily_report.sent`, `hours.threshold_reached`,
`usage_report.sent`, `engagement.gate_mode_changed` (no `invoice.*` events: invoices are Ever Now's). Every
payload carries `provider` (slug).

### 5.6 Doors: hand-offs, Ever Now activations, Ever Works links

The three ways a buyer arrives (customer app spec §4): an **agency site that integrates directly**
(hand-off link or lead token — not sample-agency.example.com), **Ever Now** (activation link after buying a profile
Ever Ops operates, an agent, a human or a team — the door Sample Agency's buyers use), **Ever Works** (link from
the marketplace entry). All end in the same redemption: a signed-in user, an org (new or existing, where the
user is owner), terms accepted, an engagement (draft, trial or active) with the provider.

| Method | Path | Auth | Request → Response | Errors | Events |
|---|---|---|---|---|---|
| GET | `/handoffs/{token}` | session (or anonymous: masked preview only) | → `{kind, provider: ProviderRef, intent, agent?: AgentCard, team?: TeamCard, prefill:{company?, task?, chat_tool?}, email_hint_masked?, expires_at, redeemed: bool}` | 404 `handoff_invalid`, 410 `expired` | |
| POST | `/handoffs/{token}/redeem` 🔁 | session | `{org_id? \| new_org:{name, country, timezone}}` → `{org_id, engagement_id?, trial_id?, next: "/onboarding/legal"\|"/trial/task"\|"/engagements/<id>/activate"}` | 409 (already redeemed by someone else), 410 | `handoff.redeemed`; `ever_now_activation`: links the user as owner of the `pending_claim` org created by the Ever Now order (status → `active`) and moves its engagement to the **activation** step (gate mode with its waiver text, the separate `no_gate` deploy consent for automated agents, retention days, the age public key for the workspace export hand-over, connect tools; customer app §4.1); `agency_handoff`/`trial_lead`: creates or reuses the lead and a draft engagement (`channel = direct`, `direct_source = provider_site`, provider trusted when the link was signed, §4.4) with its valueless `direct` pool, or a trial draft — no money in Ever Ops; `everworks_link`: binds the Ever Works workspace to the org |
| GET | `/activate/{token}` · POST `/activate/{token}/redeem` | as above | aliases for `kind = ever_now_activation` (the URL e-mailed / relayed to the Ever Now buyer is `https://ops-app.ever.co/activate/<token>`) | as above | as above |
| POST | `/orgs/{org}/engagements` 🔁 | owner | `{provider, agent? \| team? \| person?, intent: hire, hours?}` — **direct door only** (a provider that integrates with Ever Ops directly; no money in Ever Ops): self-serve when the provider allows it, otherwise a request on the provider's desk; `person` creates a human engagement (§5.2A) → `202 {engagement_id, kind, state:"draft", starts_at?, next}`; a profile listed on Ever Now answers `409 buy_on_ever_now {buy_more_url}` | 409 `team_at_capacity` / `buy_on_ever_now`, 422 `provider_mismatch` | `engagement.requested` |

---

## 5A. Provider endpoints (`/v1/provider`)

What an agency's own people and systems use: its catalogue, releases, operators, the operator console,
its customers' engagements, leads and payouts. `ops-app.ever.co` session with a membership of
`{provider}` + presented TOTP (§1.3.2), or an `ops_prov_` key. Every route is scoped by
`provider_id ∈ app.provider_ids`; ids of another provider answer `404`. Writes on a `suspended` provider
answer `403 provider_suspended` (reads stay open). Paths relative to `/v1/provider/{provider}` (the
provider slug), except `/v1/provider/2fa/*` and `/v1/provider/me`. 🔁, ⚠ as §6.

### 5A.1 Me, members, settings, audit

| Method | Path | Scope | Notes / events |
|---|---|---|---|
| GET | `/v1/provider/me` | any provider membership | `{providers[{slug, name, roles[], scopes[]}], factor:{enrolled, presented_at}}` |
| GET / PATCH | `/profile` | any / `provider.settings.write` | display name, tagline/about (`tr`), logo, website URL, `site_origins`, `integrates_via` (`ever_now_only` \| `direct_only` \| `ever_now_and_direct`), support/billing e-mails; `If-Match`; `provider.updated` |
| POST | `/handoff-key/rotate` ⚠ | `provider.settings.write` | new HMAC key for signed hand-off links (§4.4c); old key valid 24 h; returns the new key once; `403 forbidden` when `integrates_via = ever_now_only` |
| GET / POST / DELETE | `/members[/{user}]` · `/invitations[/{id}]` | any / `provider.members.manage` | invite by e-mail with roles; remove (row kept, `archived_at`); `provider_admin` cannot change owners; last owner guarded (`409 last_owner`) |
| GET / POST / DELETE | `/api-keys[/{id}]` | `provider.settings.write` | `ops_prov_` keys with a scope subset; raw key once |
| GET / POST / DELETE | `/webhook-endpoints[/{id}]` · POST `…/{id}/test` | `provider.settings.write` | Standard Webhooks, events: `catalog.changed`, `catalog.moderated`, `engagement.created`, `engagement.state_changed`, `lead.created`, `trial.submitted`, `payout.paid`, `incident.declared` |
| GET | `/audit` · `/audit.csv` | `provider.audit.read` | provider-visible audit (`audit_events.provider_id`) |
| GET | `/legal/requirements` · POST `/legal/acceptances` | `provider_owner` | provider agreement and platform terms versions |

### 5A.2 Catalogue (own humans, agents, teams, rates, availability)

| Method | Path | Scope | Notes / events |
|---|---|---|---|
| GET / POST | `/catalog/agents` | any / `provider.catalog.write` | list (filters: publication, moderation, tier, featured) / create draft |
| GET / PATCH | `/catalog/agents/{slug}` | any / `provider.catalog.write` | `If-Match`; i18n per field (`tr`); admin spec §6.1 fields, incl. the track record: `skills[]`, `experience_summary` (localised), `track_record[{project, role, operator (person slug), outcome, from, to?}]` — pushed to the Ever Now profile's bio / portfolio |
| POST | `/catalog/agents/{slug}/avatar` · `/avatar:generate` | `provider.catalog.write` | light/dark pair |
| POST | `/catalog/{agents\|humans\|teams}/{slug}/publish` · `/unpublish` `?channel=provider_site\|ever\|ever_works` | `provider.catalog.publish` | first publication outside the provider and material changes go to Ever Ops moderation (`moderation = pending` → `202 {moderation:"pending"}`); approved → `catalog.published` → catalogue-feed ETag bump, `catalog.sync_everworks`. **`channel=ever_now` = "List on Ever Now"** (§5A.2a); `unpublish` pauses the Ever Now profile, never closes the account |
| GET | `/catalog/ever-now-links[/{id}]` · POST `…/{id}/retry` | any / `provider.catalog.publish` | the provider's per-profile Ever Now links: workspace, account, handle, kind, badges, sync state, last push / mirror, last error; retry a failed creation (the workspace key is rotated under `/ever-now/workspace`) |
| GET / POST / PATCH | `/catalog/humans[/{slug}]` | any / `provider.catalog.write` | people of this provider; `is_operator` follows membership + certification; `sold_alone_in_ops` (**default true**: humans get an Ever Now human profile and keep "Hire Us on Upwork"); `upwork_url`; `ever_now_handle` (handle = slug unless the provider sets one at creation) |
| POST | `/catalog/agents/{slug}/managed` ⚠ | `provider.catalog.write` (provider_owner or provider_admin; never a key) | `{managed: bool, accept_responsibility?: true, default_operator?: <person-slug>}` — switching to **Automated** (`managed: false`) needs `accept_responsibility: true` and returns the consequences the portal showed: "No operator reviews this agent's work. Actions that cannot be undone (external messages, branch deletes, preview deploys …) follow the buyer's gate mode — by default they wait for the buyer's approval; production deploys and merges always need the buyer's explicit approval. Your agency remains responsible for what it does." → `409 unmanaged_not_accepted` without it; switching to **Operated** needs a certified `default_operator`. Running instances keep their mode until their next engagement · `catalog.managed_changed` |
| GET / POST / PATCH | `/catalog/teams[/{slug}]` | any / `provider.catalog.write` | team fields (teams-spec §1): lead, concurrency (default 1, may be raised), `tr`; **`billing_mode`, `team_hourly_usd`, min block and `trial_minutes` (≤ 240) are read-only mirrors of the Ever Now listing** (set them in Ever Now or propose them in "List on Ever Now") |
| PUT | `/catalog/teams/{slug}/members` | `provider.catalog.write` | `[{member_kind, ref (slug), role, instances?, managed? (agents), operator? (person slug, operated agents), accept_responsibility? (automated agents), hours_share_pct?, team_only}]` + `If-Match`; validated: same provider (`422 provider_mismatch`), operated ⇒ certified operator, automated ⇒ accepted (`409 unmanaged_not_accepted`); member rates are Ever Now's; a replacement on a live team notifies every customer with an active team engagement (teams-spec §4) and pushes the new member list to Ever Now |
| GET | `/catalog/teams/{slug}/check` | any | composition guard result `{ok, checks[]}` (also run before "List on Ever Now" → `409 team_incomplete`) |
| GET | `/catalog/{kind}/{slug}/prices` | any (provider DTO, not public) | the mirrored Ever Now price, block discounts, billing mode and member rates with `synced_at` and a link to Ever Now's seller console — **read-only**; **no team price floor** |
| GET / PUT | `/catalog/availability/{kind}/{slug}` | `provider.catalog.write` | calendar rules, capacity, pause; the derived availability and next slot are pushed to the Ever Now listing |
| POST | `/catalog/preview-tokens` | `provider.catalog.write` | `{entity_type, slug, rev, locale}` → `{token, feed_url}` for the provider's own site preview (§4.4a) |
| POST / GET / PATCH | `/media[/{id}]` · `/media/{id}/replace` · `/media/{id}/archive` | `provider.catalog.write` | images ≤ 10 MB (png/jpeg/webp/avif, sanitised svg for logos); job `media.variants` |
| GET | `/catalog/sync` | any | sync status of own entries per channel (Ever Now, Ever Works) |

### 5A.2a "List on Ever Now" — through Ever Now's seller-workspace listing API

Ever Now gives each provider a **seller workspace** (one provider login owning many single-handle accounts) and an
API scoped to it. Ever Ops calls it with the workspace's API key (hosted: the provider links its workspace and Ever Ops
uses the key on its behalf, payout destination = Ever Ops as seller of record; **self-hosted: the instance's own
workspace credentials**, payee = the workspace owner). Ever Now stays the commerce master: its console shows and
overrides everything, and Ever Ops mirrors the result back.

| Method | Path | Scope | Notes / events |
|---|---|---|---|
| GET / PUT | `/ever-now/workspace` · POST `/ever-now/workspace/rotate-key` ⚠ | `provider.catalog.publish` (PUT, rotate: `provider_owner`) | link the provider's Ever Now seller workspace (`{workspace_ref, api_key}` — the key goes to OpenBao, never back out; self-host: from `EVER_OPS_EVER_NOW_*`), status, payee (`ever_ops` \| `workspace_owner`), the registered webhook **`ops-hooks.ever.co/v1/webhooks/ever-now/{workspace_id}`** (one URL per workspace; the path selects the workspace's signing secret; the secret itself is never in the DB) |
| POST | `/ever-now/listings/{kind}/{slug}` 🔁 | `provider.catalog.publish` | **push**: job `ever_now.listing_push` → creates (once) or updates the profile's **account + handle** in the workspace (handle = slug; `<slug>-<provider-slug>` only on a collision, or the handle the provider set at creation), **kind** (`agent` \| `team` \| `human`), **badges** (Agent / Operated — the "Ops" label — / Automated / Team / Human), **member list** (teams), the **link** back to the Ever Ops agent/team (`ever_ops_link`), the **payout destination**, Ever Now's listing fields (`model_info`, `autonomy`, `intake`, `access_endpoint` / `access_docs_url` / `access_notes`, `operated_by`, `pricing_mode`, `escrow`, `paused`, `operator_slots[]` for the next 14 days, `track_record`; integrations §1.2), and — when the body carries them, **on the provider's behalf** — `{price, block_discounts[], billing_mode?, member_rates?, trial_slot?:{minutes ≤ 240}}`; operational facts (availability, next free operator slot, concurrency, pause) are pushed on every change without a body. → `202 {ever_now_link:{sync_state}}`; moderation applies before the first push for `pre` providers · `ever_now.listing_pushed`, `ever_now.listing_failed` |
| POST | `/ever-now/listings/{kind}/{slug}/pull` | `provider.catalog.write` | job `ever_now.listing_pull`: refresh the price mirror (`ever_now_price_mirror`), billing mode, member rates and listing snapshot from Ever Now (also nightly and on `listing.updated`) · `catalog.price_mirrored` |
| GET | `/ever-now/listings/{kind}/{slug}` | any | link + last pushed payload + mirrored listing + Ever Now seller-console URL for editing prices, discounts and availability there |

Errors: `409 ever_now_link_pending`, `409 slug_taken` (shared handle space), `409 moderation_pending`,
`503 upstream_unavailable` (job retried with backoff), `404 feature_disabled` (self-hosted without workspace
credentials).

### 5A.3 Releases and operators

| Method | Path | Scope | Notes / events |
|---|---|---|---|
| POST | `/releases` 🔁 | `provider.releases.manage` (key allowed — the agent repo's CI) | `{agent_slug, version, git_tag, git_sha, manifest, eval_report, changelog_md, base_image}` → registered release (`agent_releases`); evals are re-run by the platform before `approve` |
| GET | `/catalog/agents/{slug}/releases` | any | releases with eval runs |
| POST | `/releases/{id}/approve` · `/set-default` · `/deprecate` | `provider.releases.manage` | `release.approved`, `release.default_set` → upgrade commands at the next window |
| POST | `/releases/{id}/kill` ⚠ | `provider.releases.manage` | kill switch for this provider's agent (architecture §8): instances on it stop the current task and move to `waiting`; `release.killed` (Ever Ops staff can also kill any release: §6.2) |
| GET | `/operators[/{person}]` | any | load (instances, open queue, review latency) |
| POST / DELETE | `/operators/{person}/certifications[/{agent}]` ⚠ (decertify with live assignments) | `provider.operators.manage` | `{agent_slug, evidence_url}` / revoke (row kept); operator and agent of this provider only |
| PUT | `/operators/{person}/capacity` · `/availability` | `provider.operators.manage` | |
| POST | `/assignments` | `provider.operators.manage` | `{instance_id, operator_person, role}`; operator must be certified for the agent |
| GET | `/slots` | `provider.console.operate` | `?operator&from&to&state` → the **slot calendar** of the provider's operators and leads (`operator_slots`) with bookings (console §8.4) |
| POST / PATCH | `/operators/{person}/slots[/{slot_id}]` | own slots: `provider.console.operate`; others: `provider.operators.manage` | `{starts_at, ends_at, capacity_points?, state: open\|blocked}` — overlapping slots of one person → `422` · `slots.changed` → availability push to Ever Now |
| GET | `/slots/next` | any | `?agent=<slug>\|team=<slug>` → `{starts_at, operator?, kind: next_operator_slot\|instant}` — next free slot of a certified operator (operated agent), of the lead and all operators (team), or now (automated) |
| GET / PATCH | `/slot-bookings[/{id}]` | `provider.console.operate` / `provider.operators.manage` (PATCH) | bookings of trials and hires (`held → confirmed → started`); PATCH reschedules `{starts_at, reason}` and notifies the customer · `slot_booking.rescheduled` |

### 5A.4 Engagements of its customers, leads, trials

> **Provider client fronts** ([`provider-front-handoff-spec.md`](provider-front-handoff-spec.md) §3). The engagement DTO carries `origin_ref`, `ever_now.slot_ids[]`, `end_request`, `offboarding` and `links`, and the list takes `?origin_ref=`, `?ever_now_slot_id=` and `?updated_since=`. `end-request` takes `reason`, `client_request_ref` and `effective_at` (default: the end of the next business day), and the instances pause at `effective_at`. Provider webhooks include `engagement.end_requested` and `engagement.offboarding_step`, and `engagement.state_changed` fires on every change.

| Method | Path | Scope | Notes / events |
|---|---|---|---|
| GET | `/engagements[/{id}]` | `provider.engagements.read` | provider DTO: customer org name and contacts named on the engagement, state, channel, team, gate mode (+ waiver version and date), retention days, booked start, instances, hours, mirrored purchases and usage reports; **no** other providers' engagements (Ever Ops holds no buyer payment data) |
| GET | `/engagements/{id}/{team,hours,balance,usage-reports,schedule,gate,approvals,diary,daily-reports}` | `provider.engagements.read` | same data as the customer's views, provider DTOs |
| POST | `/engagements/{id}/send-plan` · PUT `/engagements/{id}/team` · PUT `/engagements/{id}/caps` (proposal) | `provider.engagements.write` | plan → an approval with `subject = plan` for the customer (expires after 7 days); team members/assignments; cap changes the customer must accept (`subject = cap_change`) |
| PUT | `/engagements/{id}/trusted-actions` ⚠ | `provider.engagements.write` (owner/admin) | `{action_kinds[]}` (agent-repo §3.5 kinds) — the kinds the provider trusts under `provider_decides`; never `deploy.*`, `pr.merge` or a forbidden kind (`422`); a change asks the customer to accept a new waiver before it applies (`subject = trusted_actions`) · `engagement.trusted_actions_proposed` |
| POST | `/engagements/{id}/end-request` | `provider.engagements.write` | asks Ever Ops staff to end (archiving starts only on staff `end`, §6.3) |
| GET / PATCH | `/leads[/{id}]` | `provider.engagements.write` | its leads (`source = agency_site`, Ever Now, direct with its provider) |
| POST | `/leads` 🔁 | `provider.engagements.write` (key allowed — the agency site's server) | §4.4c lead hand-off → `201 {lead_id, start_url}`; `403 forbidden` for `integrates_via = ever_now_only` providers (Sample Agency) — they enter interim trial leads in the portal (`POST /leads/manual`, `source = ever_ops_direct`) until Ever Now trial slots exist |
| POST | `/leads/manual` 🔁 | `provider.engagements.write` (session only) | `{name, work_email, company, task, agent? \| team?, note}` → `201 {lead_id, invite_url}` — the provider's own staff record a trial request that reached them by other means |
| GET | `/trials` · `/trials/{id}` | `provider.engagements.write` | the **trial queue**: `?status=applied\|approved\|declined\|expired&path=ever_now\|direct` → applications (Ever Now path: from `trial.applied`, refreshed through Ever Now's trial-application read) with the buyer's company, description, repo URLs, `risk{}` flags (free-mail, repeat company, other providers' trials — integrations Appendix A), path, the proposed start (next free operator slot), `verification_paid_at` (Ever Now path), booked start |
| POST | `/trials/{id}/approve` 🔁 · `/trials/{id}/decline` | `provider.engagements.write` | approve `{agent_slug? \| team + member?, operator_person?, scoped_task, trial_minutes ≤ 240}` (`operator_person` required for operated agents; every tier and teams may be trialled); **Ever Now path**: the decision is sent through Ever Now's `POST /v1/seller-workspace/trial-applications/{id}/decision {decision, scheduled_start, reason?, relayed_from: "ever_ops", relay_message?}` and Ever Now relays the outcome to the buyer (the seller may also decide in Ever Now's console) and then charges the $9 — the grant is created only by `time.slot_won` with `sale_type = trial` (§8.2); **direct path**: → **trial grant** (source `provider_direct`, no money) at once; either way the start is booked at the **next free operator slot** (automated: at activation) and the trial is valid 30 days from that start; decline `{reason (buyer-visible)}` → `status = declined`, no fee taken · `trial.approved`, `trial.scheduled`, `trial.declined` |
| POST | `/trials/{id}/assign` | `provider.engagements.write` | change the operator (and its slot) before or after the grant |
| GET / POST | `/engagements/{id}/time-logs` · POST `/time-logs/timer/start` · `/time-logs/timer/stop` · PATCH `/time-logs/{id}` | `provider.console.operate` (own logs) / `provider.engagements.write` (anyone's) | human time logs for human engagements, `per_member` team humans and extra human hours: `{engagement_id, started_at, ended_at, description, task_ref?, evidence[]?}`; a log is editable until the buyer approves it; overlapping logs of one person → `422` · `time_log.created` → customer notification (weekly digest) |

### 5A.5 Operator console (`/console/*`)

The console is a provider surface: operators are provider staff. Routes and semantics follow the operator console
spec, prefixed `/v1/provider/{provider}/console`, under `provider.console.operate` and `provider.instances.attach`. Ever Ops
staff reach the same handlers for incident response through `/v1/staff/console/*` with
`platform.console.operate` / `platform.instances.attach` (§6.5); every staff use is visible in the
provider's and the customer's audit.

| Method | Path | Scope | Request → Response | Events |
|---|---|---|---|---|
| GET | `/console/queue` | `provider.console.operate` | `?operator=me\|<id>\|all&state=open,claimed&kind&org&team` → `Page<QueueItem>` (priority, then `sla_due_at`). **Only operated (managed) instances produce needs-a-look items**; automated instances' gated actions are buyer approvals (§5.2) and appear here only as a read-only `buyer_approval_pending` lane so the provider can see what its automated agents are waiting on | |
| GET | `/console/queue/{id}` | `provider.console.operate` | → item + context (diff, message draft, task, diary tail) | |
| POST | `/console/queue/{id}/claim` · `/snooze` `{until}` · `/resolve` `{note}` | `provider.console.operate` | → item | `queue.claimed`, `queue.resolved` |
| POST | `/console/queue/{id}/approve` 🔁 | `provider.console.operate` | `{comment?}` → item; the operator gate passes → approval `approved`, or **forwarded to the customer** when the gate mode or the action requires the customer — always for `deploy.production` and `pr.merge` (explicit client approval in every mode; an operated agent asks each time, the standing consent covers automated agents under `no_gate` only); a `supervised` operator's approval is held as "pending co-sign" | `approval.decided` / `approval.forwarded_to_client` |
| POST | `/console/queue/{id}/edit` 🔁 | `provider.console.operate` | `{body}` → approval `approved` with `edited = true`; action executed with the edited payload | |
| POST | `/console/queue/{id}/reject` | `provider.console.operate` | `{reason, instruct_agent?}` | |
| POST | `/console/queue/{id}/ask-client` | `provider.console.operate` | `{message, approval_kind?}` — posted as the operator via the gateway | |
| GET | `/console/instances/{id}/events` | `provider.console.operate` | `?from&kind` → full task events | |
| GET | `/console/instances/{id}/memory` | `provider.console.operate` | customer memory files (read-only) | |
| GET | `/console/teams/{engagement}` | `provider.console.operate` | team view: member instances (operated ones with their operator, automated ones marked "Automated"), one queue filtered by team, the team's billing mode and hours by mode, workload of the lead (teams-spec §4) | |
| POST | `/console/instances/{id}/messages` 🔁 | `provider.console.operate` | `{connection_id, resource_ref, text, as: operator\|agent}` (as-agent marked internally, architecture §5; team engagements tag "Jigsaw Squad · Jolt"; the shared app identity is "<Agent> · Ever" and any disclosure says "via Ever") | `message.sent` |
| POST | `/console/instances/{id}/redact` | `provider.console.operate` | `{targets[{kind: diary_item\|task_event\|message, id}], reason}` (text replaced by a marker; original encrypted for the retention window, never shown) | `content.redacted` |
| POST | `/console/instances/{id}/sessions` 🔁 | `provider.instances.attach` | `{mode: terminal\|tmux\|vscode, reason}` → `201 {session_id, attach_url, expires_at}` (session broker over the Ever One mesh, recorded, 1 h) | `session.started` (customer audit "operator X attached") |
| POST | `/console/sessions/{id}/end` · GET `/console/sessions` · GET `/console/sessions/{id}/recording` | `provider.instances.attach` / `provider.audit.read` | | `session.ended` |
| GET / PATCH | `/console/daily-reports[/{id}]` | `provider.console.operate` | `?state=draft&date&org&team` / `{body_md}` + `If-Match` (team engagements: one report, a section per member) | |
| POST | `/console/daily-reports/{id}/regenerate` · `/send` | `provider.console.operate` | send posts to the customer's channels as the operator + e-mail digest | `daily_report.sent` |
| POST | `/console/engagements/{id}/kickoff` | `provider.console.operate` | `{brief_md}` — the lead's kickoff brief; a team engagement becomes `ready` when all member instances are ready and this is written (teams-spec §2) | `engagement.kickoff_written` |

### 5A.6 Payouts and statements

| Method | Path | Scope | Notes |
|---|---|---|---|
| GET | `/payout-statements[/{id}]` · `…/{id}/statement.pdf` · `.csv` | `provider.payouts.read` | **payout statement** (billing spec §13.6): opening payable, gross value at the price paid by channel (Ever Now, Ever Works), **the channel's 10 % seller fee borne by the provider** (Ever Now's, and the same 10 % on Ever Works sales; passed through), **trial verification fees in full** ($9 per paid trial, no platform fees), **Ever One usage recharged at cost** from Ever One's signed monthly `CostStatement` only (machine, storage, egress, inference; per instance), holdback withheld / released (the same holdback for every provider, Sample Agency included), clawbacks, receivables netted, payout and Stripe transfer id, closing balance; sections per Ever Now slot, trials, direct engagements (hours only), engagement / team (**per member** for "Billed per member" teams) / agent / human, disputes; **no Ever Ops fee line** (there is none); self-hosted: `informational` |
| GET | `/usage-invoices[/{id}[/pdf]]` | `provider.payouts.read` | **at-cost Ever One usage invoices** (`CMU-`, net 15) — only when the provider's balance stayed negative for 60 days (typically a direct-only provider) or at exit; cost recovery, not buyer commerce; **netted against the next payout or paid by bank transfer** — there is no card rail |
| GET | `/usage-statements.csv` | `provider.payouts.read` | `?from&to&engagement` → engagement, instance / member, day, billable minutes, task refs, diary link — the feed a provider without Gauzy sync uses for its own tools (integrations §5) |
| GET | `/balance` | `provider.payouts.read` | payable now, holdback, receivable, next payout date (cadence = a config constant, monthly on the 15th by default, staff-editable with audit) |
| GET / POST | `/payout-accounts` · POST `/payout-accounts/stripe-connect/onboarding-link` ⚠ | `provider.payouts.manage` | Stripe Connect Express onboarding (returns a one-time link) or bank details (write-only, OpenBao); `payout_account.verified`. A self-hosted instance whose workspace owner Ever Now pays directly gets `informational` statements |
| GET | `/statements` | `provider.payouts.read` | what the channels paid for this provider: Ever Now payouts to Ever Ops (`ever_now_payout_import` lines per slot, trial fees, refunds, clawbacks) and Ever Works `settlement_statements` |
| GET | `/usage-charges` | `provider.payouts.read` | `?from&to&instance&kind=machine\|storage\|egress\|inference` → Ever One usage passed through at cost (`platform_usage_charges`), each line referencing its `CostStatement` line (the hourly cost report and the inference statement are shown as evidence, never booked) |
| GET | `/reports/{margin,hours,trials,operators}` | `provider.payouts.read` / `provider.engagements.read` | its own margin (Ever Now payouts per hour vs its operator costs and its machine/inference cost as passed through at cost), hours, trial conversion, operator load |

---

## 6. Staff endpoints (`/v1/staff`)

Ever Ops staff session (fresh-enough factor) or staff API key. Every route lists its `platform.*` scope;
denials are audited; writes audit in-transaction. 🔁 Idempotency-Key; ⚠ step-up (`factor_stale` > 5 min);
👥 two-person over the admin spec §9 thresholds. Paths relative to `/v1/staff`. Response shapes are the
admin spec §4/§6 sketches. Staff see every provider; each response names the provider of each object.

### 6.1 Staff accounts and grants

| Method | Path | Scope | Notes / events |
|---|---|---|---|
| GET | `/staff` | `platform.scope.grant` | accounts with grants and factor status |
| POST | `/staff/invitations` | `platform.scope.grant` | `{email, scopes[], reason}`; first sign-in with that verified e-mail links the account |
| POST | `/staff/{id}/grants` ⚠ (👥 for `platform.scope.grant`) | `platform.scope.grant` | `{scope, reason}`; never to oneself for `platform.scope.grant`; `staff.scope_granted` |
| DELETE | `/staff/{id}/grants/{scope}` ⚠ | `platform.scope.grant` | sets `revoked_at`; effective on the next request; `staff.scope_revoked` |
| POST | `/staff/{id}/factor-reset` ⚠ 👥 | `platform.scope.grant` | de-authenticates the account's sessions |
| GET / POST | `/pending-actions[/{id}/confirm]` | per action | two-person confirmations |
| GET / POST / DELETE | `/me/api-keys[/{id}]` | any grant | staff API keys (§1.3) |

### 6.2 Catalogue moderation and support (`/catalog/*`)

| Method | Path | Scope | Notes / events |
|---|---|---|---|
| GET | `/catalog/{agents,humans,teams}` | any grant | all providers (filter `provider`, publication, moderation, tier, featured) |
| GET | `/catalog/moderation` | `platform.catalog.moderate` | queue of `moderation = pending` entries with the diff against the last approved revision |
| POST | `/catalog/{kind}/{slug}/moderation` | `platform.catalog.moderate` | `{decision: approve\|request_changes\|hide, note}`; `catalog.moderated` → provider webhook + portal notice; `hide` unpublishes everywhere (listing feed, Ever Now, Ever Works) |
| GET / PATCH | `/catalog/{kind}/{slug}` | any / `platform.catalog.write` | edit on the provider's documented request (`reason` required, audited to the provider) |
| POST | `/catalog/releases/{id}/kill` ⚠ | `platform.catalog.moderate` | cross-provider kill switch (security incident); `release.killed` |
| GET / POST / PATCH | `/catalog/{categories,technologies,tech-categories}[/{id}]` | `platform.catalog.write` | platform facets (providers propose through support) |
| GET / POST / PATCH | `/legal/versions[/{id}]` · POST `/legal/versions/{id}/publish` ⚠ (material) | `platform.legal.publish` | Ever Ops legal documents (platform terms, customer terms, DPA, provider agreement, trial terms, operated-agents addendum, the two gate-mode waivers and the production-deploy consent text) — operations terms only; commerce terms are Ever Now's |

### 6.3 Sales, engagements, customers

| Method | Path | Scope | Notes / events |
|---|---|---|---|
| GET / PATCH | `/leads[/{id}]` | `platform.engagements.write` | all providers' leads and unassigned Ever Ops direct leads; `{status, provider_id, owner_id, notes}`; assigning a provider moves it to that provider's desk; `lead.updated` |
| GET | `/trials` | `platform.engagements.write` | all providers' trial applications (both paths; Ever Now-path rows read-only) |
| POST | `/trials/{id}/approve` · `/decline` · `/assign` | `platform.engagements.write` | direct-path applications on a provider's behalf (normally the provider's own §5A.4); Ever Now-path decisions stay in Ever Now |
| GET / POST / PATCH | `/engagements[/{id}]` | `platform.engagements.write` | `If-Match`; `{org_id, provider_id, team_id?, channel, …}`; `engagement.created/updated` |
| POST | `/engagements/{id}/send-plan` | `platform.engagements.write` | |
| POST | `/engagements/{id}/suspend` · `/resume` | `platform.engagements.suspend` | suspends all instances (kill switch per customer) |
| POST | `/engagements/{id}/end` ⚠ | `platform.engagements.suspend` | instances → `archiving`; workspace export → verify → destroy, export kept `retention_days` |
| PUT | `/engagements/{id}/team` · `/caps` | `platform.engagements.write` | team members, caps (prices and price overrides are Ever Now's; Ever Ops has no rate route) |
| GET | `/engagements/{id}/gate` | `platform.engagements.write` | gate mode, waiver, deploy envs and consents (read-only for staff: the customer owns them) |
| GET | `/clients[/{org}]` · `/clients/{org}/{members,connections,legal,requests,exports,audit,engagements}` | `platform.clients.read` (+ `platform.audit.read` for audit) | connections metadata only; engagements across providers |
| PATCH | `/clients/{org}` · `/clients/{org}/members/{user}` ⚠ | `platform.clients.write` | on a verified customer request only |
| POST | `/clients/{org}/deletion/process` ⚠ 👥 | `platform.clients.write` | executes a deletion request per retention rules (pseudonymise, never drop the ledger, usage reports or consent records) |
| POST / GET / DELETE | `/support-views` · `/support-views/{id}/client/*` | `platform.clients.support_view` ⚠ | time-boxed read-only customer-app view (admin spec §4.4.1); every request audited |

### 6.4 Provisioning health (through Ever One) and operators

| Method | Path | Scope | Notes / events |
|---|---|---|---|
| GET | `/instances` · `/instances/{id}` | `platform.provisioning.run` or `platform.console.operate` | staff DTO incl. provider, machine mirror (backend, backend ref, type, tailnet name, health, cert serial, Ever One machine id) |
| POST | `/instances` 🔁 | `platform.provisioning.run` | `{engagement_id, agent_slug, team_member?, release?, region?, size?, target?, isolation?: sandbox\|vm}` — `target` (e.g. `kubernetes`, `hetzner`, `proxmox`) and `isolation` must be allowed by the tenant's **Ever One target policy** (Ever One refuses otherwise); omitted values come from the policy (k8s default: `sandbox` = gVisor pod per instance) → `202 {instance_id, state:"requested"}`; job `instance.provision` → Ever One `POST /v1/machines` (team: `POST /v1/batches`; §8A) |
| POST | `/instances/{id}/pause` · `/resume` · `/resize` · `/upgrade` · `/retry-step` 🔁 | `platform.provisioning.run` | commands / jobs (Provisioner lifecycle calls, §8A); state via SSE. There is no snapshot action: the archive is Ever One's encrypted data export, never a VM snapshot |
| POST | `/instances/{id}/rotate-identity` | `platform.provisioning.run` | job `instance.rotate_identity` → Ever One `:rotate-identity` (certificate and OpenBao role); the inference token is rotated by the gateway itself |
| POST | `/instances/{id}/destroy` ⚠ 👥 (within retention) | `platform.provisioning.destroy` | `{confirm: "<instance id>"}`; only from `archiving`; **export → verify → destroy**: job `instance.destroy` refuses (`409 precondition_failed`) until Ever One reported `export.verified` for the workspace export, then Provisioner `:destroy {mode: archive, export_id, approval_refs[]}` — two `approval_refs` inside the retention window in prod; the export is kept in Ever One's archive storage for the engagement's `retention_days` (the same job runs automatically at engagement end / after 72 h hibernation — agent machines exemption) |
| GET | `/platform/health` | `platform.provisioning.run` | Ever One status as Ever Ops sees it: Provisioner/Inference reachability, event-stream lag (push vs `GET /v1/events` cursor), capacity per target (`GET /v1/capacity`), machines `unhealthy`/`failed`, `target.degraded` events, cost-report and cost-statement freshness |
| GET | `/base-images` | `platform.provisioning.run` | Ever One images in use and which instances run them |
| GET | `/operators[/{id}]` | `platform.operators.manage` or `platform.console.operate` | all providers' operators and load |
| POST / DELETE | `/operators/{id}/certifications[/{agent}]` ⚠ | `platform.operators.manage` | override on a provider's request or in an incident (audited to the provider) |
| POST | `/assignments` | `platform.operators.manage` | incident reassignment (to a certified operator of the same provider) |

### 6.5 Operator console (incident access)

`/v1/staff/console/*` exposes the §5A.5 handlers for Ever Ops staff with `platform.console.operate` /
`platform.instances.attach`, across providers (`?provider=` required on lists). Used for incidents and
for providers that asked Ever Ops to cover; every action names the staff member in the provider's and the
customer's audit. Day-to-day console work is the provider surface.

### 6.6 Purchases, usage reports, settlements and ledger (no commerce)

| Method | Path | Scope | Notes |
|---|---|---|---|
| GET | `/billing/{overview,pools,usage-reports,usage-statements,ever-now-payouts,settlements,provider-usage-invoices,ledger/accounts,ledger/entries,reconciliation,gauzy-sync,stripe-events}` | `platform.billing.read` | `?provider` filter everywhere; `pools` = `entitlement_pools` (Ever Now purchases imported from webhooks, trials, credits, direct); `usage-reports` with delivery/ack state; `ever-now-payouts` = `ever_now_payout_import` + lines; `settlements` = Ever Works; `gauzy-sync` only for direct engagements and only once the flag `gauzy.sync` is on (off by default); `stripe-events` = Connect only |
| POST | `/billing/adjustments` 🔁 ⚠ (👥 over threshold — a `pending_actions` row until a second holder confirms) | `platform.billing.adjust` | `{org_id, provider_id, engagement_id, minutes, kind: minutes_credit\|minutes_debit\|meter_delta, borne_by: provider\|platform, reason_code, reason}` → a goodwill credit is a `staff_credit` pool (minutes, value 0); a correction of metered minutes is a new day version (`usage.adjust`, negative `usage.split`) sent to Ever Now as an **adjustment usage report** — money effects follow from Ever Now |
| POST | `/billing/clawbacks` 🔁 ⚠ | `platform.billing.refund` | fallback when an Ever Now refund or dispute outcome (executed in Ever Now; money-back: unused hours of the first block only) is missing from the webhooks and the sweep: `{pool_id, kind: refund\|revoke\|clawback, minutes, ever_now_ref}` (the `money.refund_*` / `escrow.resolved` event that went missing) → the matching `ever.refund` / `purchase.revoke` / `ever.clawback` + `provider.clawback` entries |
| POST | `/billing/provider-usage-invoices` 🔁 ⚠ · `…/{id}/mark-paid` · `…/{id}/write-off` 👥 | `platform.billing.adjust` | issue an at-cost `CMU-` Ever One usage invoice to a provider whose balance stayed negative 60 days (or at exit; normally job `receivables.provider_statement`), record a bank payment (`receivable.settle`), write off (`receivable.writeoff`) — cost recovery, not buyer commerce |
| POST | `/billing/usage-reports/{id}/resend` · `/billing/stripe-events/{id}/replay` | `platform.billing.adjust` | idempotent re-sends / re-processing |
| POST | `/billing/reconciliation/{run}` | `platform.billing.adjust` | runs R1–R12 (metering-billing spec §6.7): usage reports vs Ever Now acks, settlements vs purchases, payout statements vs Connect transfers, ledger balance |
| GET | `/billing/usage-charges` | `platform.billing.read` | Ever One usage pass-through per provider (booked from the signed `CostStatement` only) |

Invoices, blocks, refunds and fees are Ever Now's: Ever Ops has no route, table or rule for them.

### 6.7 Website content — not in Ever Ops

Ever Ops has no staff endpoints for website content (`/content/*`, `/jobs`, `/applications`, site media: case
studies, testimonials, logos, packages, team stats, footer products, nav links, pages meta, redirects, jobs,
applications, résumés, translations of site entities); that content lives in the agency's own CMS. Ever Ops has:
catalogue media (§5A.2), catalogue translations (`/catalog/translations` in §6.8) and its own legal versions (§6.2).

### 6.8 Sync, reports, settings, flags, system, import, audit

| Method | Path | Scope | Notes |
|---|---|---|---|
| GET | `/sync/status` · `/sync/payload/{entity}/{channel}` · `/sync/inbound` | `platform.sync.run` | per provider × entity × channel (Ever Now, Ever Works) |
| POST | `/sync/push` `{entity_type, id, channel}` · `/sync/retry-errors` · `/sync/inbound/{id}/replay` | `platform.sync.run` | inbound replay = webhook inbox replay |
| GET / POST | `/catalog/translations` · `/catalog/{kind}/{slug}/translate` | `platform.catalog.write` | translation status matrix for catalogue entities; machine-translation drafts flagged (`machine_translated`) |
| GET | `/reports/{margin,tokens,trials,operators,providers,teams,receivables}` (+ `.csv`) | `platform.reports.read` | `?from&to&group&provider`; `providers` = Ever Now payouts received, hours, usage pass-through, payouts per provider; `teams` = per billing mode (admin spec §4.11); `receivables` = provider receivables and `CMU-` invoices aged |
| GET / PUT | `/settings/{tiers,slas,general,moderation}` | `platform.settings.write` | `tiers`, `slas`, `moderation` = the tables of data-model §4.13; `general` (`platform_settings`, every change audited): `trial.max_minutes` (240), `billing.increment_minutes` (6, nearest, read-only), thresholds, default `retention_days` (30; customers choose 7–180), approval expiry (24 h gated actions, 7 days plans), applicant-PII anonymisation (12 months), slot booking horizon, **payout cadence and holdback** (config constants, staff-editable with audit, identical for every provider), write freeze, auto-approve for internal providers; no captcha setting; tier labels are platform-wide, prices live in Ever Now (mirrored); admin does not moderate prices |
| GET / POST / PATCH | `/flags[/{key}]` | `platform.flags.write` (⚠ in prod) | `flags` table (data-model §4.13) |
| GET | `/system/jobs[/{id}]` · `/system/stats` · POST `/system/jobs/{id}/{retry,reschedule,cancel}` | `platform.queue.manage` (⚠ cancel a money job) | |
| POST / GET | `/imports` · `/imports/{id}` · POST `/imports/{id}/parity` · GET `/imports/{id}/parity` · POST `/parity/allowlist` | `platform.import.run` (⚠ apply to prod) | legacy catalogue import runs per provider (`legacy_import_runs`, data-model §10) |
| GET | `/audit` · `/audit/{id}` · `/audit.csv` · `/client-audit?org&…` · `/provider-audit?provider&…` | `platform.audit.read` | |

### 6.9 Providers (onboarding, moderation, suspension)

Providers apply through the public form below or arrive by a staff invitation; the onboarding checklist,
moderation and payouts are in admin spec §4A.
Applications are their own table (`provider_applications`, data-model §4.13); a provider row exists only from
"Invite to onboard" on.

| Method | Path | Scope | Notes / events |
|---|---|---|---|
| POST | `/v1/public/provider-applications` (public; honeypot + 5/day per IP + e-mail verification, no captcha) | — | `{agency_name, website_url, country, contact_name, work_email, team_size, what_you_sell (agents\|humans\|teams), integrates_via, consent}` → `202 {received:true}`; `provider.applied` → staff desk once the e-mail is confirmed; declined/withdrawn applications' contact PII is anonymised 12 months after close |
| GET | `/providers[/{slug}]` · `/providers/{slug}/{members,catalog,engagements,payout-statements,ever-now-links,ever-now-workspace,agreement,audit}` · `/provider-applications[/{id}]` | `platform.providers.read` | |
| POST | `/providers` 🔁 | `platform.providers.write` | create from an application (`{slug, display_name, legal_name, country, website_url, owner_email, kind, integrates_via, application_id?}`) → `status = onboarding`, owner invitation sent; `provider.created` |
| POST | `/providers/{slug}/activate` ⚠ | `platform.providers.write` | requires: agreement accepted, payout account verified (or `kind = internal`), ≥ 1 certified operator, one approved catalogue entry; `provider.activated` |
| POST | `/providers/{slug}/suspend` · `/reinstate` ⚠ | `platform.providers.write` | `{reason (provider-visible), internal_note}`; suspend hides listings and freezes portal writes; running engagements continue under staff control or are moved to `paused` (choice in the dialog); `provider.suspended` |
| POST | `/providers/{slug}/offboard` ⚠ 👥 | `platform.providers.write` | after every engagement ended and the final payout settled; nothing deleted |
| POST | `/provider-applications/{id}/decline` | `platform.providers.write` | `{reason}`; contact PII anonymised 12 months after close |
| POST | `/providers/{slug}/members/{user}/factor-reset` ⚠ | `platform.providers.write` | on the provider owner's request |

### 6.10 Teams (`/teams/*`)

| Method | Path | Scope | Notes / events |
|---|---|---|---|
| GET | `/teams[/{slug}]` | any grant | all providers' teams; filter `provider`, publication, moderation |
| POST / PATCH | `/teams[/{slug}]` · PUT `/teams/{slug}/members` | `platform.catalog.write` | create/edit a team for a provider on its request (normally §5A.2); same validation |
| POST | `/teams/{slug}/publish` · `/unpublish` `?channel=` · `/moderation` | `platform.catalog.moderate` | team publication across channels (site feed, Ever Now Team profile via "List on Ever Now", Ever Works entry) |
| GET | `/teams/{slug}/check` | any grant | composition guard |
| GET | `/teams/{slug}/engagements` | `platform.engagements.write` | live team engagements, concurrency use |

### 6.11 Payouts

| Method | Path | Scope | Notes |
|---|---|---|---|
| GET | `/payouts` · `/payouts/{id}` | `platform.billing.read` | payout statements per provider, period, status |
| POST | `/payouts/prepare` 🔁 | `platform.payouts.run` | `{period}` → draft **payout statements** per provider from `provider:payable:*` (billing spec §11A.2): payables from Ever Now minutes once the matching `ever.payout` is posted, Ever Works periods once settled, matured holdbacks released, receivables (Ever One usage at cost, clawback remainders) netted, trial fees in full; below $50 rolls over; negative stays a receivable (a `CMU-` invoice after 60 days); self-hosted (`statements_only`) → `informational` |
| POST | `/payouts/{id}/approve` ⚠ (👥 over threshold) · `/hold` `{reason}` · `/release` | `platform.payouts.run` | approve → job `payout.transfer` (Stripe Connect transfer or bank file) → `ops_rail_call`; `payout.paid` / `payout.failed` |
| GET | `/payout-accounts?provider=` | `platform.providers.read` | status only, never bank details |

### 6.12 Incidents

| Method | Path | Scope | Notes |
|---|---|---|---|
| GET / POST / PATCH | `/incidents[/{id}]` | `platform.incidents.manage` (read: any grant) | `{scope_kind: fleet\|backend\|region\|machine\|instance\|inference_vendor\|agency, scope_ref, provider_id?, started_at, ended_at?, billable, cause}`; non-billable incidents exclude their window from billable minutes (billing spec); declared incidents notify affected providers (webhook `incident.declared`) and customers (status banner) |
| POST | `/incidents/{id}/close` | `platform.incidents.manage` | triggers re-rollup of affected days |

---

## 7. Instance link (`/v1/instance/*` on `ops-instance.ever.co`) — Ever One's Runtime API, served by Ever Ops

**The contract is Ever One's.** The wire types are the `instance-proto` crate published from `ever-co/one`
together with its OpenAPI document; routes, frames, the error set and versioning are specified in
Ever One's instance agent spec §0A
(link frames §7.1, enrollment §3.1–§3.3, identity §3.3). This section only says how Ever Ops serves it and which
Ever Ops data each route or frame touches; where this summary and `instance-proto` differ, `instance-proto` wins and
this section is fixed. Ever Ops keeps no own enrollment, heartbeat or secret-lease protocol.

**Host and identity.** `ops-instance.ever.co` → Service `ever-ops-api`, role `instance` (deployment-spec §1): one
mTLS WebSocket `wss://ops-instance.ever.co/v1/instance/link` plus the HTTP routes below, over the tailnet; only
`POST /v1/instance/enroll` is reachable publicly. Every other call presents the instance certificate issued by
**Ever One's Instance CA** — URI SAN **`spiffe://one.ever.co/instance/<id>`** (the legacy form
`spiffe://ever.tech/instance/<id>` only when the verifier turns on `accept_legacy`). Ever Ops checks the chain, the serial
(current, or the previous one inside its overlap window, as reported by `machine.identity_issued`), that the
instance is not revoked, `archiving` (outbox flush only) or `destroyed`, and that its provider is not `offboarded`.
Ever Ops issues no certificate.

| Route | Called by | Ever Ops side |
|---|---|---|
| `POST /v1/instance/enroll` (public, 10/min per IP, no client cert) | the runtime at first boot, and after `:rejoin` | **pass-through to Ever One**: Ever Ops checks and compare-and-set-consumes its own enrollment token (bound to the machine id and source IP from `machine.running`), calls Ever One `POST /v1/machines/{id}:issue-identity` (provisioning §2A.3), adds its part (release bundle URL + signature, the signed egress policy's agent and customer sets, the initial config incl. the gate settings and `retention_days`), signs the combined response and returns it. Every failure answers the same `401 enrollment_refused`; the reason code goes to logs and a needs-a-look item (`enroll.binding_mismatch` …) |
| `POST /v1/instance/cert/renew` | runtime | relays the CSR to Ever One `:renew-identity` → `{client_cert, ca_chain}` |
| `wss://ops-instance.ever.co/v1/instance/link` | runtime | the task and control link (frames below), Valkey stream `inst:{id}:down` server-side, durable up-frames acknowledged with `uack` |
| `POST /v1/instance/meter-events` | runtime | meter events (schema `ever-tech.meter.v1`, metering spec §4) → `meter_events`, idempotent on `(instance_id, boot_id, seq)` |
| `POST /v1/instance/uploads` | runtime | presigned URLs for transcripts, recordings and diary screenshots in Ever Ops's object storage; for the archive export, the upload URLs Ever Ops obtained from Ever One (§8A) — the machine never holds bucket credentials |
| `POST /v1/instance/github/token` | runtime | a repo-scoped GitHub installation token (1 h) of the agent's App (connector-gateway spec); `403` when the repo is not routed to this instance |
| `POST /v1/instance/secrets/lease` | runtime | **Ever Ops items only**: `{item: "mcp/<server>"}` → the provider's tool secret for that MCP server (≤ 1 h; audit `secret.leased`). The inference token is never leased here: the gateway mints and rotates it in Ever One's secrets backend |

**Frame catalogue** (Ever One's instance agent spec §7.1; envelope `{v, id, seq, type, ts, payload}`, ≤ 1 MiB, larger content
through an upload URL):

| Direction | Frame | Ever Ops side |
|---|---|---|
| handshake | `hello` → `welcome` | `welcome {server_ts, resume_down_from, ack_up_to_seq, config_version, pending_commands}` |
| down | `task.assign`, `task.message`, `task.cancel` | from `tasks`, the gateway's routed events and operator messages |
| down | `action.result` | the decision on an `action.request`: `executed \| approved \| rejected \| failed` (an edited message action is `approved` with the edited payload) |
| down | `instance.command` | `pause \| resume \| drain \| upgrade_release \| upgrade_agent \| rotate \| restart_task \| resume_task \| complete_task \| fail_task \| log_level \| collect_diagnostics \| screenshot` |
| down | `config.update` (signed) | sent whenever the gate mode, the waiver, the trusted kinds, the deploy environments or consents, a one-off production-deploy approval, the retention or the release policy changes: `{config_version, managed, gate_mode, gate: {trusted_action_kinds[], deploy_envs[], production_deploy_approved, one_off_deploy_approval_id?, waiver_ref?}, retention_days, egress_allow, budget_overrides, allowed_models, toolchains}` — applied at the next task boundary; the ack raises `instance.config_applied` |
| up (durable) | `task.state` | `tasks.state`, queue items (`pr_review`, `stuck`) |
| up (durable) | `action.request` `{action_id, task_id, kind, mode, approver, gate_mode, waiver_ref?, target, payload, reason, policy_class}` | the gate of §5.2B: `kind` is an agent-repo §3.5 kind; operated instances → operator queue in every mode; automated → buyer approval per `gate_mode`, `auto_decision` (`trusted_action_kind`, `no_gate`, or `deploy_consent` for a standing-consent deploy); `deploy.production` also needs the env in `deploy_envs` and the client's explicit approval (one-off, or the standing consent of an automated instance under `no_gate`); `pr.merge` the client's one-off approval; forbidden kinds are refused |
| up (durable) | `question` | queue item or client message |
| up (durable) | `diary.upsert` | `work_diary_entries` |
| up (durable) | `usage.batch` | inference usage samples — evidence only; costs are booked from Ever One's statement |
| up (durable) | `alert` | needs-a-look item / alert |
| up (durable) | `session.event` | `sessions` (operator attach broker) |
| up | `health` (every 30 s), `task.progress`, `pong` | `last_heartbeat_at`; silence > 3 min → queue item `stuck`; > 15 min while the machine runs → `failed` |

The runtime learns `gate_mode`, `trusted_action_kinds`, `waiver_ref`, `production_deploy_approved` (+ `deploy_envs`)
and `retention_days` from the signed enrollment response and from `config.update`.
`production_deploy_approved` is `true` only while a standing deploy consent covers the production environment for an
**automated** instance under `no_gate`, or for the single deploy a one-off approval covers. Versioning: Ever Ops
serves the current and the previous `instance-proto` version; a change ships here only after its `instance-proto`
release and a runtime supporting it reached 100 % of instances (instance-agent spec §0A.4).

---

## 8. Webhooks in (`/v1/webhooks/*`)

Common: host **`ops-hooks.ever.co`** → Service `ever-ops-api`, role `hooks`; no proxy touches
body or headers; raw body ≤ 1 MB (GitHub/Slack installs ≤ 25 MB); signature verified **before** parsing,
constant-time; then one row in `webhook_inbox (source, source_event UNIQUE, provider_id?, …)` and `200`
within 300 ms; processing in the worker (`webhook.process`), so sender retries are harmless (duplicate
event id → 200, ignored). Unknown types stored as `ignored`. Bad signature → `401
webhook_signature_invalid`, nothing stored but a counter. Replays via `/v1/staff/sync/inbound/{id}/replay`
or `/billing/stripe-events/{id}/replay`. A self-hosted instance registers its own webhook host with its own Ever
Now seller workspace. There are no legacy or alias webhook paths.

| # | Path | Verification | Events | Effect |
|---|---|---|---|---|
| 8.1 | `/stripe/connect` (provider payout accounts only — buyers pay in Ever Now) | `Stripe-Signature: t=…,v1=…` HMAC-SHA256 of `"{t}.{body}"`, tolerance 300 s (Ever Now `webhook.rs`) | Connect: `account.updated`, `transfer.created`, `transfer.reversed`, `payout.failed` | payout-account status and payout-statement state; live keys need the live-mode ack. No checkout, charge, refund, dispute or invoice events — those are Ever Now's |
| 8.2 | **`/ever-now/{workspace_id}`** — one URL per seller workspace | Standard Webhooks (`webhook-id`, `webhook-timestamp` ± 5 min, `webhook-signature: v1,<base64 HMAC>`) with **the signing secret of the workspace the path names** (`providers.ever_now_webhook_secret_ref`); a delivery valid only under another workspace's secret is rejected | Ever Now's **real** event names — table below | events whose profile has `managed_by ≠ ever-ops` are stored and ignored; every delivery is a hint, read back from Ever Now's API before it changes anything; missed deliveries are swept every 15 min (§8B) |
| 8.3 | `/everworks/{connection_id}` | Ever Works webhooks v2: `X-Ever-Works-Signature: t=<unix>,v1=<hex HMAC-SHA256(secret, "<t>.<rawBody>")>` with the secret of that connection's integration key; gap fill from `GET /api/integrations/v1/events?after=<seq>` | `task.*`, `work.updated`, `kb.document.*`, `agent.*`, `inbox.item.answered` (integrations §3.6) | routed as gateway `Event`s (`provider = everworks`); the partner lifecycle (enable, disable, rename, instructions, caps) arrives through the partner API (§8C) |
| 8.4 | `/github` | `X-Hub-Signature-256: sha256=<hex HMAC-SHA256(body)>`; `X-GitHub-Delivery` = id | `installation`, `installation_repositories`, `issues`, `issue_comment`, `pull_request`, `pull_request_review`, `pull_request_review_comment`, `check_run`, `check_suite`, `push` (instance repos only) | connection lifecycle, repo lists, tasks, PR state into diary and queue |
| 8.5 | `/slack/events`, `/slack/interactivity` | `X-Slack-Signature: v0=<hex HMAC-SHA256("v0:{ts}:{body}")>`, `X-Slack-Request-Timestamp` ± 300 s; `url_verification` answered with `challenge` | `event_callback` (`message.*`, `app_mention`, `reaction_added`, `app_uninstalled`, `tokens_revoked`), block actions | gateway `Event`s routed to instances; uninstall → connection disabled |
| 8.6 | `/telegram/{bot_id}` | `X-Telegram-Bot-Api-Secret-Token` equals the per-bot `secret_token` set with `setWebhook`; `update_id` = id | `message`, `edited_message`, `my_chat_member`, `callback_query` | `/start <code>` binds a group; messages routed |
| 8.7 | `/discord/interactions` | Ed25519 `X-Signature-Ed25519` over `X-Signature-Timestamp + body` with the app public key; PING → PONG | interactions | messages arrive over the Discord **gateway** connection held by the connector service |
| 8.8 | `/linear` | `Linear-Signature: <hex HMAC-SHA256(body)>`; `webhookTimestamp` within 60 s; `Linear-Delivery` = id | `Issue`, `Comment`, `IssueLabel`, `Project`, OAuth revoked | tasks from assigned issues, comments, revocation → disabled |
| 8.9 | `/plane` | `X-Plane-Signature: <hex HMAC-SHA256(body)>`; `X-Plane-Delivery` = id | `issue`, `issue_comment`, `project` | as Linear |
| 8.10 | — | Machine events are not webhooks: they come from **Ever One** to `POST /internal/platform-events` (§8A) | — | — |
| 8.11 | `/email/inbound` | Resend inbound (Svix headers `svix-id`, `svix-timestamp`, `svix-signature` = Standard Webhooks) by default; Postmark inbound alternative with HTTPS Basic credentials + source-IP allow-list | mail to `*@ops-agents.ever.co` | parsed (text + HTML → text, quoted history stripped), SPF/DKIM/DMARC verdicts stored, attachments to Ever Ops's object storage after AV scan, routed to the org's `email` connection |

**§8.2 in detail — Ever Now events Ever Ops consumes.** Body
`{id, type, timestamp, data}` (Ever Ops dedupes on the outbox `id`); routing by `data.workspace_id`,
`data.seller_handle` → `ever_now_profile_links` → the profile and its provider (`managed_by` and `provider_id` are
cross-checks). Before acting, Ever Ops reads the record back (`GET /v1/seller-workspace/slots/{id}`). The
payloads of `time.slot_won` (schema v2) and the `trial.*` events are published as JSON Schemas in
[integrations-spec Appendix A](integrations-spec.md#appendix-a--json-schemas-of-the-ever-now-payloads-ever-ops-consumes).

| Ever Now event | Effect in Ever Ops |
|---|---|
| `time.slot_won` (`sale_type = auction \| buy_now`) | an `entitlement_pools` row of kind `ever_now_slot` keyed by **`slot_id`** (carried from schema v2 of `time.slot_won`): `pool_minutes` (a slot or block of N hours = N × 60 minutes), `expires_at` mirrored as `valid_until` (validity is Ever Now's), from `price_paid{}`: `amount_minor` as gross, `seller_fee_minor` as `channel_fee_minor`, `net_minor` — **Ever Ops adds no fee** — and `ever.import`; create or top up the engagement (`channel = ever_now`, the account's provider, `team_id` when a team was bought, `kind = human` for a human profile; `engagement_ref` when the buyer came from a "Buy more" link); on the first purchase a `pending_claim` org + `ever_now_activation` hand-off token, the activation e-mail to **`buyer_email`** (the identity hint of Ever Now's settlement reveal) and the relay copy with `https://ops-app.ever.co/activate/<token>`; a **slot booking** at `scheduled_start` (`starts_kind = operator_slot`: the operator slot Ever Now sold; `instant`: automated, at once); provisioning timed to it; provider desk notified |
| `time.slot_won` (`sale_type = trial`) | the $9 was charged after approval (`trial_application_id`, `risk{}` required): `trial_applications.fee_paid_at`, `trial.verification_fee` posted to the provider in full, `trial_grants` (source `ever_now_trial_slot`) + a `trial` pool of `pool_minutes` (≤ 240), booked at `scheduled_start` (automated: at activation), `expires_at` = Ever Now's (scheduled start + 30 days) → `trial.scheduled` to the buyer ("Your trial starts …") |
| `time.slot_started` | booking `started`, purchase window active; warn the provider if the buyer has not connected tools |
| `time.slot_ended` | close the purchase window; the next usage report finalises its minutes; usage note to the buyer |
| `time.slot_cancelled` | free cancellation before the start: booking `cancelled`, held operator slots released, the pool `revoked` (`purchase.revoke`) — Ever Now refunds the whole pool when no minutes were reported |
| `trial.applied` | `trial_applications` (path `ever_now`, `status = applied`, keyed by `application_id`) + a lead; a second application of the same company (`company_key`) at the same provider is declined through Ever Now's seller-workspace API (`duplicate_company`); the **next free operator slot** is computed and proposed back (`scheduled_start` in the decision) and held 48 h |
| `trial.approved` | mirror a decision taken in Ever Now's console (`decided_by = console`) or confirm Ever Ops's own (`workspace_api`); keep the held slot until the fee is paid (`pay_by`) |
| `trial.declined` / `trial.expired` | `trial_applications.status` → `declined` / `expired`; the held operator slot is released; no fee was taken |
| `money.refund_started` | recorded on the pool (published to the seller and workspace topics for Ever Ops profiles, with `slot_id`); nothing is frozen — Ever Ops's **hourly provisional usage reports** are the mechanism that gives Ever Now's refund decision the consumed minutes |
| `money.refund_settled` | `minutes_refunded` removed from the pool (`ever.refund` + `ever.refund_min`), pool `refunded` when nothing remains — money-back covers unused hours of the first block only and is executed by Ever Now |
| `money.refund_failed` | recorded; nothing changes in Ever Ops (a refused money-back moves no money) |
| `escrow.disputed` | pool `disputed`, instances drawing on it held (`payment_overdue`); Ever Now freezes the pool's further settlement slices |
| `escrow.resolved` | `outcome = released`: unfreeze; `refunded`: `purchase.revoke` for unused minutes, `ever.clawback` + `provider.clawback` for settled consumed ones |
| `payout.paid` (outbound from Ever Now) | `{payout_id, workspace_id, amount_minor, currency, paid_at, lines[{slot_id, report_id?, kind: usage \| trial_fee \| adjustment \| refund_clawback, minutes?, amount_minor}]}` → `ever_now_payout_import` + `ever_now_payout_lines`, `ever.payout` (rail `ever_now`); an unmatched remainder → staff item (Ever Ops as seller of record — or the workspace owner) |
| `listing.updated` | a new `ever_now_price_mirror` row (price, discounts, billing mode, member rates, trial slot, next slot) |
| `feedback.revealed` | review stored on the engagement and on the agent / team profile stats (low rating → provider desk) |

---

## 8A. Ever One client (Provisioner and Inference — Ever One's contracts)

Ever Ops is caller **`ever-ops`** of Ever One's general platform APIs and defines none of their bodies: the
**Provisioner API** is
Ever One's provisioning spec §2A.3 (events §2A.4,
Ever Ops mapping §2A.6), the **Inference API** is
Ever One's inference gateway spec §3.2
(mapping §3.3). Transport: mTLS over the tailnet as `spiffe://one.ever.co/caller/ever-ops/<env>`;
`Idempotency-Key: <ops_job id>.<step>` on every mutating call; calls are made by worker jobs only. Ever Ops never holds
a cloud-backend or LLM-vendor key. Tenancy: `tenant_id` = provider id, `client_id` = customer org id, `group_id` =
team engagement id, labels `engagement`, `team_engagement`, `agent`, `tier`, `release`.

| Ever Ops job | Ever One call (see Ever One's specs for bodies) | Ever Ops side |
|---|---|---|
| `instance.provision` | IG `PUT /control/v1/instances/{instance_id}` (registration: models, budget, `managed`, cost centre), then PS `POST /v1/machines` (`MachineSpec`: `isolation: sandbox \| vm`, `egress_allow`, `backend: auto` = the tenant's target policy, write-only `enrollment {token, expires_at}`); a team: `POST /v1/batches` | `machines` mirror; instance `provisioning` |
| `instance.pause` / `instance.resume` | `:stop` (after the runtime drained) / `:start`, or `:resume` with a fresh enrollment token after hibernation | instance state per instance-agent spec §8 |
| `instance.hibernate` | `instance.export` first, then `:hibernate {export_id}` | — |
| `instance.upgrade` / `instance.resize` | `:upgrade-image` → `:cutover` / `:resize` | — |
| `instance.export` (engagement end, hibernation) | `POST /v1/machines/{id}/exports {reason, retention_days, recipient}` → upload URLs relayed to the runtime (§7 `/uploads`) → `POST /v1/exports/{id}:complete {manifest}` → event `export.verified \| failed` (Ever One stream-decrypts and lists every export and checks it against the manifest itself); the customer copy through `:handover` (re-encrypted to `organizations.export_age_recipient`, else a 72 h audited link) | `agent_instances.workspace_export_id`, `workspace_export_verified_at` |
| `instance.destroy` | `:destroy {mode: archive, export_id, reason, approval_refs[]}` — refused (`423 protected`) without `export.verified`; two `approval_refs` inside the retention window in prod; Ever One wipes at `retention_until` + 7 days itself (`POST /v1/instances/{id}:wipe`, event `wipe.completed`) | instance `archiving` → `destroyed` on `wipe.completed` |
| enrollment and identity | `:issue-identity`, `:renew-identity`, `:rotate-identity`, `:revoke`, `:rejoin` | §7 |
| legal hold and egress | the legal-hold set / clear and egress-allowlist update routes of provisioning §2A.3 (`legal_hold` stops the retention wipe; egress changes follow `config.update`) | `engagements.legal_hold` |
| kill switches | PS `:quarantine`; IG `POST /control/v1/kill` (scope instance, group, client, tenant or label `release=<slug>@<ver>`) | release, provider and engagement kill switches |
| budget override | IG `POST /control/v1/instances/{id}/budget-override` (automated instances: approver = provider admin) | audited |
| `inference.activity` | IG `POST /control/v1/activity` (meter transitions, so waiting time accrues no budget) | from the meter fold |
| `instance.reconcile` (every 2 min) | PS `GET /v1/machines?label=engagement:<id>`, `GET /v1/machines/{id}` | `machines` mirror |
| events | pushed to Ever Ops's **`POST /internal/platform-events`**, pull fallback PS `GET /v1/events?after=` and IG `GET /control/v1/events?after=`: `machine.*`, `export.*`, `wipe.completed`, `batch.*`, `target.*`, `quota.warning`, `cost.statement_closed`, `budget.*`, `spend_cap.*`, `kill.*` | `webhook_inbox (source = ever_one)`, applied in order per machine, deduped by event id |
| `costs.book` (on `cost.statement_closed`, monthly) | PS `GET /v1/tenants/{tenant_id}/cost-statements?period=YYYY-MM` — the signed **`CostStatement`** | **the only booked Ever One cost**: `platform_usage_charges` lines mapped compute → `machine`, volume + object_storage → `storage`, ipv4 + traffic → `egress`, inference → `inference` (no `ai_credits`); `usage.recharge` at cost |
| `costs.observe` (hourly) | PS `GET /v1/cost-report?group_by=instance` and IG `GET /control/v1/usage/hourly` | evidence and margin views only (`machines.cost_minor_per_hour`, `llm_usage_hourly`, `margin_instance_hour`, all with `CostReportRow` names); never booked |
| provider onboarding | PS `PUT /v1/tenants/{id}/quota`, `…/target-policy`, client policies; IG `PUT /control/v1/tenants/{id}/policy` | tenant created with the provider |

There is no secret-role call: Ever One creates the OpenBao role with the machine (`bao_role` in `:issue-identity`)
and the gateway mints the inference token.

Failure policy: an Ever One outage (`upstream_unavailable`) never loses an Ever Ops state change —
commands stay as due jobs and are retried with backoff; customers see "Setting up" / "Interrupted — our
team is on it"; Ever Ops staff see it on `/v1/staff/platform/health` (§6.4). Metering is unaffected:
it comes from the runtime's meter events, not from machine state.

---

## 8B. Ever Now contract (outbound: usage reports, listing push, reads)

Ever Ops is a **client** of Ever Now's seller-workspace API, called by worker jobs only with the workspace's
key (hosted: the provider's linked workspace; self-hosted: the instance's own
credentials), each call idempotent. Ever Now's specs own the exact contract (seller workspace and listing
API, usage-report API and settlement, Gauzy connector, self-host edition); the paths below
are Ever Ops's expectation of it, and a mismatch is fixed on this side.

**Usage report — the canonical shape** (identical to
[metering-billing-spec §10.2](metering-billing-spec.md#102-usage-report-to-ever-now-per-engagement-per-day), which
owns the rules). `POST /v1/seller-workspace/usage-reports`:

```json
{
  "idempotency_key": "ops-usage:0192f3b0-…:2026-11-02:v1",
  "workspace_id": "0192f0aa-…",
  "engagement_ref": "0192f3b0-…",
  "profile_handle": "jolt-crane",
  "billing_day": "2026-11-02",
  "billing_tz": "Europe/Sofia",
  "status": "final",
  "version": 1,
  "previous_minutes": 0,
  "minutes": 384,
  "unit": "instance_minutes",
  "by_instance": [{ "instance_ref": "0192f3a4-…", "minutes": 384 }],
  "by_member": [],
  "drawn_from": [{ "slot_id": "0192e9c1-…", "minutes": 384 }],
  "trial_minutes": 0,
  "expired": [{ "slot_id": "0192e9c1-…", "minutes": 0 }],
  "revoked_minutes": 0,
  "overage_minutes": 0,
  "work_summary": "3 tasks, 5 commits, 2 PRs"
}
```

- `status`: `provisional` (the open day, hourly and during a money-back request; idempotency key `…:p<seq>`) |
  `final` (the closed day). `unit`: `instance_minutes` \| `team_minutes` \| `member_minutes` \| `human_minutes` —
  exactly the metering spec's list. Minutes are rounded to the **nearest 6 minutes (half-up) per instance per day**
  and summed per engagement; a team **billed as a team** reports the **union of its members' activity per day,
  rounded to the nearest 6 minutes** (`team_minutes`); a team **billed per member** reports one `by_member`
  line per member (`{member_handle, minutes}`; idle members are absent); a human engagement reports approved human
  minutes.
- Late events (meter deltas, incidents, credits, dispute outcomes) are a new final `version` carrying
  `previous_minutes` of version n−1 — never an edit. Reports never carry prices: Ever Now values minutes from its
  own slot data.
- `drawn_from` / `expired` name **Ever Now slot ids** (`slot_id`, never an order id): Ever Now draws the minute
  pool of each slot down by these reports and **settles the seller of record per usage report** against the pool,
  not at slot end; unused minutes follow the money-back rule.
- Job `usage.report` runs `USAGE_REPORT_DELAY` after the engagement's day close, retries 24 h, then raises a staff
  item; Ever Now acknowledges with `202 {report_id, version, status: accepted | provisional_recorded,
  acknowledged_at, pools[{slot_id, minutes_used, minutes_remaining, expires_at}], settlement}` and a final report's
  ack turns the covered `billing_days` `reported`; `409 version_conflict`, `422 pool_exhausted` / `pool_expired` /
  `unknown_slot` raise a staff item; R6 finds any closed day without an acknowledged final report. Direct and Ever
  Works engagements are not reported to Ever Now.

| Call | Direction | Payload / path | Ever Ops side |
|---|---|---|---|
| **Listing push** ("List on Ever Now", §5A.2a) | Ever Ops → Ever Now | `POST /v1/seller-workspace/accounts` (account + handle, kind) · `PUT …/accounts/{id}/profile` (copy, badges, members, `ever_ops_link`, `model_info`, `autonomy`, `skills`, `experience_summary`, `track_record[]`, `operated_by`, `access_*`, payout destination) · `PUT …/accounts/{id}/availability` (`operator_slots[]` for the next 14 days, or `{instant: true, capacity}`) · on the provider's behalf `PUT …/accounts/{id}/listing` (price, blocks with discounts, billing mode, member rates, `pricing_mode`, `escrow`, `paused`, `concurrency`, `trial {offered, hours ≤ 4}` = 240 minutes) | job `ever_now.listing_push`; `ever_now_profile_links.sync_state`; a `listing_push` row while a provider-entered value is pending |
| **Listing pull** | Ever Ops → Ever Now | `GET /v1/seller-workspace/accounts/{id}/listing` | job `ever_now.listing_pull` (nightly and on `listing.updated`) → a new `ever_now_price_mirror` row, `teams.billing_mode` / team rate from the next billing day, `team_members.hourly_rate_minor`, `ever_now_profile_links.listing_mirror` |
| **Trial applications** | Ever Ops → Ever Now | `GET /v1/seller-workspace/trial-applications?status=` · `POST …/trial-applications/{id}/decision {decision: approve \| decline, scheduled_start?, reason?, relayed_from: "ever_ops", relay_message?}` | the provider portal's trial queue (§5A.4); the relay message reaches the applicant through Ever Now's relay |
| **Slots and payouts reads** | Ever Ops → Ever Now | `GET /v1/seller-workspace/slots?since=<cursor>` · `GET …/slots/{id}` (the sale, its pool, accepted report versions, settlement slices, refunds) · `GET …/payouts?since=` | webhook read-back; jobs `ever_now.sweep_slots` / `ever_now.sweep_payouts` every 15 min → missed purchases, refunds and disputes imported idempotently; payouts → `ever_now_payout_import` + `ever_now_payout_lines` |

Gauzy is fed by Ever Now's own connector from these usage reports.
An Ever Ops → Gauzy push for engagements that never touched Ever Now is off by default (`gauzy.sync`).

---

## 8C. Ever Works partner API (`/v1/partners/ever-works/*`)

Ever Works enables, renames, instructs, caps, pauses and disables a provider's agents and teams for its customer through
this API (integrations-spec §3.4 owns the semantics). Every request is signed with Standard Webhooks headers and the
per-environment partner secret, replay window 5 min, `Idempotency-Key`
required on POST; no customer credential is involved.

| Method | Path | Body → result |
|---|---|---|
| POST | `/v1/partners/ever-works/engagements` | `{ew_tenant_id, ew_organization_id, ew_user_id, ever_id_sub?, provider_slug, agent_slug \| team_slug, scope, display_name?, extra_instructions?, hour_cap_per_week?, integration_key, integration_key_id, trial, terms_acceptance}` → `201 {engagement_id, instance_ids[], state: "provisioning", rate, estimated_ready_at}` (`channel = ever_works`) |
| PATCH | `/v1/partners/ever-works/engagements/{id}` | `{display_name?, extra_instructions?, hour_cap_per_week?, scope?}` → engagement |
| POST | `/v1/partners/ever-works/engagements/{id}/pause` · `/resume` | → state |
| DELETE | `/v1/partners/ever-works/engagements/{id}` | `{reason}` → `202` (soft: offboarding, archive per §0.5) |
| GET | `/v1/partners/ever-works/engagements/{id}` · `…/{id}/diary?from&to` | state, hours this period, cap, provider and operator names · customer-safe diary entries |
| POST | `/v1/partners/ever-works/integration-key` | `{engagement_id, integration_key, integration_key_id}` → `204` (rotation) |

---

## 9. Outbound calls (for completeness)

The configured OIDC issuers (Ever ID on the hosted service: OIDC and org lookup), Stripe (**Connect only**, for provider
payouts), GitHub, Slack, Telegram, Discord, Linear, Plane, Jira, Notion, Figma (all through the connector
gateway with tokens decrypted from `connection_secrets` under the OpenBao-held KEK), **Ever One** (Provisioner
and Inference as caller `ever-ops` — §8A),
OpenBao (KV for Ever Ops's own secrets, security-spec §6.3.1),
Resend (mail), **PostHog** (`analytics.forward_posthog`: from the worker to the configured PostHog host, events with
ids only, after the own-DB copy in `analytics_events`; listed on the worker's egress allowlist), Gauzy/Ever
Teams (`timesheets.sync_gauzy`, direct engagements only; **off by default**),
**Ever Now** (§8B: usage reports, "List on Ever Now" — one account per profile in the provider's seller
workspace, listing, trial-application, slot and payout reads), Ever Works (catalogue sync incl. teams and
the Operated / Automated / Team badges, usage push, settlement), provider webhook endpoints (§5A.1), GlitchTip
(error reports, DSN optional on self-host). No captcha provider. Each behind a contract crate with a
fake.

---

## 10. Realtime (`GET /rt/sse`)

`?topics=<comma list>` through the origin proxy; each topic authorised against the session (memberships
or scopes); unauthorised topics get an `event: denied` frame. Frames: `id: <ulid>`, `event: <name>`,
`data: {"topic", "at", …}`; heartbeat comment every 25 s; replay up to 5 min / 500 events per topic via
`Last-Event-ID`, else `event: reset` (client refetches). Fan-out and coalescing from `crates/realtime`
(Ever Now). Membership or grant revocation ends the affected topics with `event: denied`.

| Topic | Audience | Events |
|---|---|---|
| `org:{org}:instances` | members | `instance.state` `{instance_id, state, waiting_on?, paused_by?, at}`, `instance.task`, `instance.renamed`, `instance.instructions` |
| `org:{org}:approvals` | members | `approval.created` (`approver_kind = buyer` ones raise an in-app + e-mail notification), `approval.decided`, `approval.execution` `{id, execution_state, detail?}`, `approval.expired` |
| `engagement:{id}:time-logs` | members of the org; the provider's members | `time_log.created`, `time_log.approved`, `time_log.disputed` (human engagements) |
| `engagement:{id}:gate` | members of the org; the provider's members | `gate.mode_changed`, `gate.waiver_accepted`, `gate.deploy_consent_changed`, `retention.changed`, `schedule.changed` (booked start) |
| `org:{org}:diary`, `instance:{id}:diary` | members | `diary.hour` `{instance_id, hour_start, delta}` |
| `org:{org}:hours` | owner, member, viewer | `purchase.recorded` (an Ever Now purchase arrived), `balance.changed`, `usage_report.sent`, `usage_report.acked` |
| `org:{org}:connections` | members | `connection.status` |
| `org:{org}:trial` | members | `trial.state`, `trial.scheduled` `{scheduled_start, kind: next_operator_slot\|instant}` |
| `org:{org}:exports` | owner | `export.status` `{export_id, status, progress_pct, download_url?}` |
| `org:{org}:members` | members | `member.joined`, `member.role`, `member.removed`, `invitation.*` |
| `user:{usr}:notifications` | that user | `notification.created`, `notification.read` |
| `engagement:{id}:team` | members of the org; the provider's members | `team.member_state`, `team.hours`, `team.kickoff`, `team.member_replaced` |
| `instance:{id}:events` | `provider.console.operate` of its provider / `platform.console.operate` (full); customer members (client-safe subset) | `task.event`, `task.state`, `heartbeat` (staff/provider only) |
| `provider:{p}:queue:{operator\|all}` | `provider.console.operate` | `queue.created`, `queue.updated`, `queue.resolved` |
| `provider:{p}:catalog` · `provider:{p}:engagements` · `provider:{p}:leads` · `provider:{p}:payouts` · `provider:{p}:slots` | `provider.catalog.write` · `provider.engagements.read` · `provider.engagements.write` · `provider.payouts.read` · `provider.console.operate` | publish/moderation and "List on Ever Now" progress, engagement, lead/trial, payout-statement and slot-booking events |
| `staff:jobs` · `staff:provisioning` · `staff:sync` · `staff:billing` · `staff:moderation` · `staff:imports` · `staff:leads` · `staff:providers` · `staff:incidents` | `platform.queue.manage` · `platform.provisioning.run` · `platform.sync.run` · `platform.billing.read` · `platform.catalog.moderate` · `platform.import.run` · `platform.engagements.write` · `platform.providers.read` · `platform.incidents.manage` | job, instance, sync, billing, moderation, import, lead, provider and incident events (admin spec §8) |

---

## 11. MCP tools (`POST /mcp`)

| Tools | Set | Scope |
|---|---|---|
| `list_providers`, `get_provider`, `list_agents`, `get_agent`, `list_agent_releases`, `list_people`, `list_teams`, `get_team`, `get_provider_catalog` (no prices or availability — those are Ever Now's) | public | — |
| `queue_list`, `queue_get`, `instance_get`, `instance_events`, `diary_for_instance`, `team_view`, `daily_report_get`, `daily_report_update_draft` | provider | `provider.console.operate` (provider key holders never get console scopes — §1.3 — so these run on a provider **session-bound** MCP token minted in the portal, 1 h) |
| `catalog_get`, `catalog_update_draft`, `catalog_translation_update`, `team_update_draft` | provider | `provider.catalog.write` |
| `catalog_get`, `moderation_queue`, `catalog_translation_update` | staff | `platform.catalog.write` / `platform.catalog.moderate` (read only) |
| `leads_list`, `lead_get` | provider / staff | `provider.engagements.write` / `platform.engagements.write` |
| `audit_search` | provider / staff | `provider.audit.read` / `platform.audit.read` |

No MCP tool publishes, sends, approves, decides, moderates,
provisions, pauses, destroys, adjusts minutes, pays out, pushes to Ever Now, changes a gate mode or grants.
MCP calls are audited
with `actor.kind = api_key` and the key's owner.

---

## 12. Security notes per surface

| Surface | Threats | Controls |
|---|---|---|
| Public catalogue and read feeds | scraping, draft leaks, cache poisoning, one provider seeing another's drafts, a price Ever Now never set | published + approved revisions only; preview tokens bound to one provider, entity, revision and locale; client/public DTO denylist test (§1.10): no price or availability on any public route except the Ever Works catalogue, whose prices come only from the mirror with `source = ever_now`; ETag over the exact body; `Vary` only on `Accept-Language` |
| Ever Now link | forged purchases, a replayed `time.slot_won`, a stolen workspace key | per-workspace webhook secrets (chosen by the URL's `workspace_id`) verified before parse; every delivery read back from Ever Now before it acts; purchases and grants idempotent on `slot_id` and the outbox `id`; workspace keys only in OpenBao, rotatable, never returned; usage reports idempotent per engagement × day × version |
| Gate | an agent deploying or merging without the client, a waiver smuggled into a deploy | `deploy.production` needs the env in `deploy_envs` **and** an explicit client approval (one-off, or — automated agents under `no_gate` only — the separate standing consent) in every mode; `pr.merge` a one-off client approval; forbidden kinds refused; enforced by the gateway and mirrored into the runtime's `production_deploy_approved`; waivers and consents are versioned, owner-only, step-up, audited |
| Hand-offs | forged attribution, token theft, account takeover via a forwarded link | HMAC-signed intent links per provider key (rotatable); tokens single-use, 14 days, hash at rest; redemption needs a signed-in session and shows the masked intended e-mail; an Ever Now activation binds the `pending_claim` org only once |
| Public forms | spam, mail-bombing, enumeration | honeypot + signed form token + per-IP / per-account rate limits + e-mail verification (no captcha); no echo of submitted data; trial domain rules; on the Ever Now path the $9 verification fee is the real anti-spam gate |
| Provider API | cross-provider IDOR, over-broad keys, a provider reading customer payment data | every query scoped by `provider_id` from the membership/key (sqlx helpers require it); RLS second line (data-model §3.4); 404 for foreign ids; keys never carry console/attach/members/payout-manage scopes; provider DTO denylist + two-provider property test (§1.10); TOTP for every provider session |
| Ever One internal | spoofed machine events, replay | mTLS with pinned CA and SPIFFE ids per service; events applied in `seq` order, idempotent by `(source, seq)`; state reconciled every 2 min against `GET /machines/{id}` |
| Events beacons | log injection, PII | name/prop allow-list; keys like `email`, `name`, `phone` rejected; per-IP limits |
| Auth | session theft, CSRF, open redirect, takeover | `__Host-` HttpOnly cookies per origin; SHA-256 tokens; same-origin `next` allow-list; state + PKCE + nonce; issuer pin; origin guard on app and admin; admin `SameSite=Strict`; magic link one-shot 15 min and flag-gated |
| Client API | IDOR across orgs, key escalation | every query scoped by the membership-derived `org_id` (sqlx helpers require it); 404 for foreign ids; keys narrower than sessions; step-up for sensitive actions; last-owner rule |
| Staff API | insider misuse, stolen session | closed `platform.*` scopes, presented TOTP, step-up, two-person for the worst actions (payouts, deletions, destroy, provider offboarding), in-transaction audit visible to the affected provider and customer, support views time-boxed and read-only, no mutating MCP |
| Instance API | compromised VM, replay, impersonation | short-lived mTLS certs bound to one row; per-instance limits; no customer chat tokens or raw LLM-vendor keys on the VM; repo-scoped 1 h git tokens; ≤ 1 h leases; kill switches (instance pause, engagement suspend, release kill, provider suspend) |
| Webhooks in | forgery, replay, SSRF | signature before parse, timestamp windows, event-id dedupe; no fetching of payload URLs |
| Outbound webhooks | SSRF | https only; resolved IPs checked against private, loopback, link-local, CGNAT/Tailscale ranges at every attempt; 5 s timeout; no redirects |
| Exports | exfiltration | owner + session + step-up; signed links 24 h; client audit row |
| Logs | secret leakage | `tracing` redaction of `authorization`, `x-ops-session`, `cookie`, `*token*`, `*secret*`, `sig`; webhook bodies never logged; a CI log-scan over the e2e run fails on secret patterns |

---

## 13. Test plan

1. **Contract** — router ↔ OpenAPI parity test; `generate.mjs --check`; TS client tests against a
   booted API (Ever Now conformance fixture pattern); DTO denylist test.
2. **Fuzz** — schema-driven fuzzing of public and client operations against seed data: no 5xx; every
   4xx is problem+json with a catalogued `code`.
3. **Auth matrix** — generated from the route registry: every operation × {anonymous, viewer, member,
   owner, owner of another org, customer API key with/without scope, provider member of the owning
   provider per role (owner, admin, operator, billing) with and without a presented factor, member of
   **another provider**, provider key with/without scope, staff session without factor, with stale
   factor, without scope, with scope, staff key, another instance's cert, revoked cert, Ever One
   cert of the wrong service} → the exact expected status and `code`. A route without a matrix row fails CI.
4. **Idempotency** — replay, different body, concurrency, 24 h expiry.
5. **State machines** — instance, task, approval, trial, engagement, publication: every allowed
   transition once and idempotent; every disallowed one → `409 invalid_state {state}`.
6. **Webhooks** — per sender: valid fixture, bad signature, stale timestamp, duplicate, unknown type,
   replay idempotency; Ever Now: `managed_by = ever-ops` with `team_id` creates one team engagement and
   provisions every agent member; `managed_by = null` is ignored; a second `time.slot_won` from the same buyer
   tops up instead of creating; a delivery signed with another workspace's secret is rejected; recorded fixtures
   validate against the Ever Now JSON Schemas (integrations Appendix A).
7. **Instance flow** (real Postgres, **fake Ever One** built from `instance-proto` and the Provisioner / Inference
   OpenAPI documents, fake gateway) — provision → `machine.running` / `machine.ready` events → enroll through the
   `:issue-identity` pass-through, token reuse → `401 enrollment_refused`, renew via `:renew-identity`, link
   `hello`/`welcome` and resume, `config.update` acked, meter gaps, diary frames, an `action.request` needing
   approval → customer decision → `action.result`, disallowed repo 403, revoked cert 401, kill switch; Provisioner
   outage → jobs retry, no state lost; out-of-order `machine.*` events applied per machine; a destroy without
   `export.verified` is refused.
8. **Purchases and usage** — no hours before a verified Ever Now `time.slot_won`; a duplicate is a
   no-op (`ever_now_slot_id` unique, outbox `id` dedupe, ledger idempotency); one final usage report per
   engagement per day in the §8B shape, nearest-6-minute rounding per instance per day, late events as new
   versions; `money.refund_settled` and `escrow.disputed` → `escrow.resolved` move the pool and post the billing
   spec's entries; a `money.refund_failed` changes nothing; ledger balances (double-entry invariant from Ever Now
   `crates/ledger`); only `CostStatement` lines are booked as Ever One usage.
9. **Forms** — anti-spam matrix (honeypot, form token, rate limits, e-mail verification; no captcha),
   `duplicate_recent`, trial-per-domain, mail outbox written in the same transaction.
10. **Realtime** — topic authorisation, mid-stream revocation, replay window, `reset`.
11. **Security** — outbound-webhook SSRF guard, upload sniffing, log redaction scan.
12. **Load** — public catalogue and read feeds p95 < 50 ms at 200 rps with ETag hits; forms p95 < 300 ms;
    2 000 SSE subscribers per pod.
13. **Tenancy** — two providers × two customers seeded; every client, provider and listing endpoint
    asserted to leak nothing across providers or orgs (API level, in addition to the RLS suite).
14. **Read-feed contract** — the feed schema (`feed_version: 1`) snapshot-tested; an additive change passes,
    a removal or rename fails CI; ETag changes on publish and link change, and only then; no public schema except
    the Ever Works catalogue carries a price or availability field.
15. **Teams** — composition guard (operated ⇒ certified operator, automated ⇒ accepted, **no floor**),
    concurrency (`team_at_capacity`), member replacement keeps the hours balance, both billing modes against the
    data-model golden fixtures: `team_rate` = the day's union rounded to the nearest 6 minutes, one team line;
    `per_member` = each member's minutes, one line per member, idle members 0; billing mode and rates only from
    the mirror.
16. **No commerce** — no route creates a checkout, quote, invoice, refund or fee, and no retired or alias commerce
    path exists (router scan); every client "buy" is a `buy_more_url`; a client DTO never carries a price without
    `source = ever_now`; Sample Agency and a demo provider are treated alike.
17. **Payouts** — statement = Ever Now settlement for the provider's profiles − Ever One usage at cost ±
    adjustments; trial fees as their own lines; per-member lines for per_member teams; Connect transfer
    success/failure; clawback after an Ever Now refund; self-hosted workspace owner → `informational`; ledger
    balanced per provider.
18. **Gate modes and deploys** — under `buyer_approves` an automated instance's `branch.delete` creates an
    `approver_kind = buyer` approval, never a console item; under `provider_decides` a trusted kind passes
    (`auto_decision = trusted_action_kind`) and an untrusted one goes to the buyer; under `no_gate` it executes and is
    logged; an operated instance's same action goes to the operator queue in every mode; `deploy.production`
    never executes without the client's explicit approval in **any** mode — one-off, or the standing consent of an
    **automated** instance under `no_gate` given as a separate opt-in (a waiver alone, or an operated instance →
    `409 deploy_approval_required`); `pr.merge` needs a one-off approval every time; a forbidden kind
    (`branch.force_push`, `repo.delete` …) is refused in every mode; a trusted list containing `deploy.*` or
    `pr.merge` is refused; `config.update` reaches the runtime with `gate_mode`, `trusted_action_kinds`,
    `waiver_ref`, `production_deploy_approved`, `retention_days`.
19. **"List on Ever Now"** — the push creates exactly one account per profile in the workspace (fake Ever Now),
    retries on error, never twice for the same profile; prices pushed on the provider's behalf come back only
    through the mirror; workspace webhook secret verifies its events; self-hosted with its own credentials passes
    the same suite.
19a. **Trials** — Ever Now path: `trial.applied` creates the application and proposes the next
    free operator slot; approval in the portal reaches Ever Now through its trial-application decision endpoint; `trial.declined` /
    `trial.expired` release the slot; `time.slot_won` with `sale_type = trial`
    creates exactly one grant, posts `trial.verification_fee` to the provider in full and books the start (automated:
    at activation), valid 30 days from it; no grant and no provisioning before the paid fee (`verification_required`);
    direct path: provider grant, no money; a second application from the same company at the same provider →
    `duplicate_company`.
20. **Human engagements** — time log → buyer approval (or 72 h auto) → usage report line (Ever Now channel) or
    record (direct, Upwork); overlap refused; dispute reaches the provider desk.
20a. **Slots** — next free slot of an operated agent / a team (lead ∩ operators, concurrency), booking, reschedule
    with customer notice, availability pushed to Ever Now.
21. **Identity** — Ever, Ever ID and magic-link sign-ins of the same verified e-mail land on one user with
    three `identities` when the e-mail's domain is verified for the org; otherwise (and on a conflict) →
    `409 identity_link_conflict` (staff confirmation is not built); TOTP is demanded of `provider_owner`, `provider_admin`,
    `provider_billing` and staff, of operators only where the provider requires it, never of customers unless
    `require_mfa`.
22. **Self-host** — the router with `EVER_OPS_MODE=selfhost` and hosted flags off: disabled routes answer
    `404 feature_disabled` and are absent from `openapi.json`; the contract and auth-matrix suites pass in
    both modes.

---

## 14. Acceptance criteria

1. Every endpoint in §3–§8C exists, appears in `openapi.json` (the `/v1/instance/*` routes conform to Ever One's
   `instance-proto` OpenAPI document), passes the auth matrix and contract tests;
   the committed TS client has no drift; customer app spec §12.1 and admin spec §10 lists are fully covered.
2. A **directly integrating agency** (the demo provider `northwind`) renders its operational facts from the read
   feed (§4.4) and its prices from Ever Now's embed API (fake in CI); its "Try / Hire" buttons hand off into
   `ops-app.ever.co` with the provider attributed; a lead posted by its server reaches its desk. **Sample Agency**
   is checked the other way round: its catalogue, imported from its roster, is listed on Ever Now from
   Ever Ops ("List on Ever Now", one account per profile in its seller workspace), and an Ever Now purchase of a
   Sample Agency profile reaches Ever Ops as an activation — sample-agency.example.com itself makes no call to Ever Ops.
3. Trial end to end: an Ever Now trial slot (`trial.applied` → approval through Ever Now's seller-workspace API → `time.slot_won` with `sale_type = trial`, fake Ever Now) — or a directly
   integrating agency's lead token approved in the portal — → grant → booked at the next free operator slot →
   provisioned on the fake Ever One in CI and on the dev tenant's Ever One target (per its target policy) →
   customer sees "Your trial starts …", then the instance, "operated by <provider>".
4. A fake Ever Now `time.slot_won` creates exactly one purchase (minute pool keyed by `slot_id`), engagement and booking for the right provider; a
   duplicate webhook changes nothing; the next day's usage report is sent, acked and reduces the balance; at 0
   the customer sees "Buy more on Ever Now".
5. An instance enrolls, heartbeats, meters, writes diary entries and receives tasks; an action that
   needs approval waits for the operator/customer decision; the provider's console queue shows and
   resolves it.
6. Every webhook fixture verifies, dedupes and processes; a forged signature stores nothing. An Ever Now
   `time.slot_won` for a team creates one engagement, provisions all agent members, and e-mails an
   activation link that a new buyer can redeem.
7. No handler hard-deletes a row (CI grep for `DELETE FROM` outside session/idempotency cleanup and the
   retention jobs passes).
8. No secret appears in logs during the full e2e run.
9. Two providers and two customers coexist with no data crossing (tenancy suite green); a customer with
   engagements at both providers sees both, each labelled with its provider.
10. A monthly payout run produces balanced ledger entries and a payout statement the provider sees in its
    portal: Ever Now's payout for its profiles (incl. trial verification fee lines), Ever One usage at cost,
    adjustments, net — no Ever Ops fee.
11. Ever Ops exposes no checkout, price list, invoice, refund or fee route and no public price outside the Ever Works
    catalogue; every price it shows is an Ever Now mirror; the gate (all three modes; `deploy.production` and
    `pr.merge` with explicit client approval in every mode) is enforced by the gateway and reflected in the runtime
    config.
12. A self-hosted instance (`docker compose up`) boots, migrates, signs in with a magic link, runs the
    demo seed and passes the self-host smoke (testing strategy §6.6).
