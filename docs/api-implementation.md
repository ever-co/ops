# API — how it is implemented

The contract is [`specs/api-spec.md`](specs/api-spec.md). This page says what the API serves, where it does something else
than the specs say, and how the contract and the isolation between tenants are proven. "🔁" marks an operation that takes
an `Idempotency-Key`; a section number without a document is api-spec's; migration numbers are files under
`crates/db/migrations/`.

## How an operation is built

- Every operation is a handler with `#[utoipa::path]` (method, path, tag = surface, parameters, request body, every
  answer with its schema). The `api` router and `/v1/openapi.json` are both built from those declarations
  (`utoipa-axum`'s `OpenApiRouter` → `split_for_parts`): **a route cannot exist without its operation, nor an
  operation without its route**. Hooks are declared the same way; a hook whose flag is off is absent from the
  document and answers `404 feature_disabled`.
- Every operation also gets the `default` answer `application/problem+json` → `Problem` (any operation may answer a
  catalogued problem, api-spec §1.5) and `x-ever-ops-role` (`api` | `hooks`). `?surface=<tag>` narrows the document.
- Request bodies go through `routes::Body<T>` (`deny_unknown_fields` DTOs): malformed JSON `400 bad_request`, a body
  that does not fit — **including a price where none is accepted** — `422 validation`, wrong media type `415`.
- One middleware on every role: `X-Request-Id` (the proxy's when well-formed, else a ULID) on every answer and inside
  every problem (`request_id`, `instance`); strong `ETag` on 200 JSON GETs with `If-None-Match` → `304`;
  `Cache-Control: public, max-age=60, stale-while-revalidate=300` on `/v1/public/*` GETs, `private, no-store`
  everywhere else.
- Writes: `Idempotency-Key` (16–64 url-safe characters) is claimed **in the handler's own transaction**
  (`api_idempotency`, kept 24 h) before the domain change and the answer stored before commit: replay →
  the stored answer + `Idempotent-Replayed: true`; other body → `422 idempotency_key_reused`; a concurrent duplicate
  waits on the key's row and then replays. Revisioned rows (organizations, provider profiles) take `If-Match` with the
  `rev` they were read with (`updated_at` in µs): missing `428 precondition_required`, stale `409 stale {current_rev}`.
- Every state change writes an `audit_events` row and an `ops_outbox` event in the same transaction
  (`ever_ops_db::events`); staff reads of provider data are audited too.

## Callers per surface (`crates/api/src/caller.rs`)

| Surface | Credential | Tenant scope of the request |
|---|---|---|
| `/v1/client/*` | `web` session, or a customer key `ops_live_` / `ops_test_` (one org, scopes of §1.3.3) | the person's organizations (or the key's one) and **no provider** |
| `/v1/provider/{provider}/*` | `web` session of a member of `{provider}` — with a TOTP presented on this session in the last 12 h when a role needs it (owner, admin, billing; operators when `providers.operator_totp_required`) — or that provider's key `ops_prov_` (scopes ⊆ §1.3.2 minus members, payouts, console, attach) | **exactly that provider** and no organization (security-spec §6.2.4: one provider per session context) |
| `/v1/staff/*` | `admin` session holding ≥ 1 `platform.*` scope, a TOTP enrolled and presented on this session, the route's scope | system pool (BYPASSRLS), audited |

Provider scopes derive from roles by the fixed table of api-spec §1.3.2 (`caller::PROVIDER_SCOPES`). The customer-org
role `staff` (provider or Ever Ops staff shown in a customer org) grants nothing on the customer surface: those orgs are
left out of the scope. Changing who reaches a provider or how its operators sign in (`operator_totp_required`,
`site_origins`, contact e-mails, `integrates_via`) needs a person with a factor presented in the last 5 minutes —
never a key (`factor_stale` / `key_not_allowed`). A staff session
is refused on the customer and provider surfaces, a `web` session on the staff surface (`not_staff`). An unknown
provider slug answers like a foreign one (`403 not_provider_member`) so nothing about other providers leaks.

## Second factor

Magic links are bound to the origin they were requested for (`login_tokens.origin`): a link mailed for `web` cannot
open an `admin` session. RFC 6238 (HMAC-SHA1, 6 digits, 30 s, ±1 step), seeds sealed with XChaCha20-Poly1305 under `EVER_OPS_TOTP_KEY` (the user
id is the associated data), one acceptance per step (compare-and-set on `user_totp.last_accepted_step`), ten one-time
recovery codes (SHA-256 only) at confirmation — earlier unused codes are spent, and the check, the codes, the session
stamp and the audit row are one transaction with the factor row locked (no seed swap under a check, no double
confirmation) — five wrong codes in 15 minutes → `423 locked` (in-process counter, the
§1.8 self-host fallback). `EVER_OPS_TOTP_KEY` is required in hosted mode (boot fails without it) and optional on
self-host (without it the provider portal and staff admin stay closed: `503` on enrolment).

## OIDC sign-in (Ever ID, Rauthy)

- **Switch.** `EVER_OPS_OIDC_ISSUERS` lists the web origin's issuers as `<id>|<issuer url>|<client id>`, comma-separated,
  in button order; `<id>` is `ever_id` or `rauthy`, and each listed issuer needs `EVER_OPS_OIDC_<ID>_CLIENT_SECRET`
  (boot fails without it, or on an unknown or repeated id, or on a plain-http issuer in hosted mode). The admin
  origin has its own list and clients, `EVER_OPS_OIDC_ADMIN_ISSUERS` + `EVER_OPS_OIDC_ADMIN_<ID>_CLIENT_SECRET`
  (admin-spec §2.1). Unset = magic link only. The magic link stays on beside OIDC. `/v1/meta` lists both
  (`auth.oidc`, `auth.oidc_admin`) and the sign-in pages show one button per issuer.
- **Hops.** The browser hops are served by the origin's own web server (it keeps the cookies, [architecture §12 P2](architecture.md#12-engineering-principles-p1p16)):
  `GET <origin>/v1/auth/oidc/<id>/start[?return_to&reauth=1]` and `GET <origin>/v1/auth/oidc/<id>/callback` — the
  redirect URI registered at the issuer is `<EVER_OPS_PUBLIC_URL | EVER_OPS_ADMIN_URL>/v1/auth/oidc/<id>/callback`.
  Behind them the API answers `POST /v1/auth/oidc/{issuer}/authorize` (the sealed attempt for an HttpOnly cookie,
  `__Host-ops_oidc` / `__Host-ops_admin_oidc`, 10 minutes) and `POST /v1/auth/oidc/{issuer}/exchange` (a session).
- **Validation** (`crates/auth/src/oidc.rs`): PKCE S256, `state` and `nonce` (constant-time), the attempt sealed per
  origin and issuer id; the code is redeemed with `client_secret_basic`; the ID token is verified against the
  issuer's JWKS (RS256 / ES256 on P-256 / EdDSA only; ZITADEL signs ES256), `iss` = the configured issuer, `aud` ∋ client id (`azp` = it when present),
  `exp` / `iat` (60 s leeway); `email_verified` must be true (claims missing from the ID token come from userinfo,
  same `sub`). Refusals: `401 oidc_state_invalid`, `401 oidc_rejected`, `403 email_unverified`, `503
  upstream_unavailable`.
- **Linking.** `(issuer, sub)` already bound → that user. Otherwise by verified e-mail: no user → a new one
  (web only); an existing user → linked only when the e-mail's domain is verified for one of their organizations
  (web) or they hold a staff scope (admin); anything else, or a second subject of the same issuer, is `409
  identity_link_conflict` (a staff member links it). The admin origin also needs a live staff scope (`403
  not_staff`), never creates a user and always sends `prompt=login`.
- **Session.** The same sessions as the magic link (web 30 days, admin 12 hours), `issuer` = the issuer id,
  `amr` from the ID token, `auth_time` from the ID token (clamped to now) so the 15-minute step-up holds
  (`start?reauth=1` sends `prompt=login`). The second factor is still presented per session.

## Endpoints served

`/v1/openapi.json` is the complete list. `{p}` is the provider's slug. Every path is under the host and role of
[`specs/deployment-spec.md`](specs/deployment-spec.md) §1.1.

| Area | Operations |
|---|---|
| sign-in and meta | `GET /healthz`, `/healthz/version`, `/v1/meta`, `/v1/openapi.json`; `POST /v1/auth/magic-link`, `/v1/auth/magic-link/redeem`, `/v1/auth/sign-out`; `POST /v1/auth/oidc/{issuer}/{authorize,exchange}`; `GET /v1/me` |
| customer organizations | `GET /v1/client/me`; `GET POST /v1/client/orgs`; `GET PATCH /v1/client/orgs/{org}`; `GET …/{org}/members`; `GET POST …/{org}/api-keys`, `DELETE …/api-keys/{id}` |
| provider team | `GET /v1/provider/me`; `POST /v1/provider/2fa/{enrol,confirm,present,recovery}`; `GET PATCH /v1/provider/{p}/profile`; `GET …/members`; `GET POST …/api-keys`, `DELETE …/api-keys/{id}` |
| Ever Ops staff | `GET /v1/staff/me`; `POST /v1/staff/2fa/{enrol,confirm,present,recovery}`; `GET POST /v1/staff/providers`; `GET /v1/staff/providers/{slug}`, `…/members` |
| provider onboarding | `POST /v1/public/provider-applications`, `…/verify`; `GET /v1/staff/provider-applications[/{id}]`, `POST …/{id}/decline`; `GET /v1/staff/providers/{slug}/onboarding`, `POST …/payout-accounts/{id}/verify`, `POST …/activate`; `GET /v1/provider/{p}/onboarding`; `GET /v1/provider/{p}/legal/requirements`, `POST …/legal/acceptances`; `GET POST /v1/provider/{p}/payout-accounts`; `POST /v1/provider/{p}/invitations`, `POST /v1/provider/invitations/accept`; `GET /v1/provider/{p}/operators`, `POST …/operators/{person}/certifications`, `DELETE …/certifications/{agent}` ([`catalogue-implementation.md`](catalogue-implementation.md)) |
| releases | `GET POST /v1/provider/{p}/releases`; `GET /v1/provider/{p}/catalog/agents/{slug}/releases` |
| catalogue | `GET POST /v1/provider/{p}/catalog/{agents,humans,teams}`; `GET PATCH …/{agents,humans,teams}/{slug}`; `POST …/agents/{slug}/managed`; `PUT …/teams/{slug}/members`; `GET …/teams/{slug}/check`; `POST …/{kind}/{slug}/{publish,unpublish}?channel=provider_site\|ever_now\|ever_works`; `GET …/{kind}/{slug}/price-mirror`; `GET …/catalog/ever-now-links`; `GET /v1/staff/catalog/{kind}`; `POST /v1/staff/catalog/{kind}/{slug}/moderation`; `GET /v1/public/{providers,agents,people,teams}[/{slug}]`; `GET /v1/public/providers/{slug}/catalog` (the read feed) |
| Ever Now | `GET PUT /v1/provider/{p}/ever-now/workspace`; `GET POST /v1/provider/{p}/ever-now/listings/{kind}/{slug}`, `POST …/pull`; `GET /v1/provider/{p}/ever-now/sales`; `GET /v1/staff/ever-now/sales`, `POST …/sales/{slot}/activation-link`; `POST /v1/webhooks/ever-now/{workspace_id}` (role `hooks`, Standard Webhooks). Behind the flag `ever_now.seller_workspace`, with `EVER_OPS_EVER_NOW_URL` and `EVER_OPS_CONNECTORS_KEK` ([`specs/now-sync-spec.md`](specs/now-sync-spec.md)) |
| activation | `GET /v1/activate/{token}` (no session: who operates what, the start, the hours), `POST …/redeem` ([`specs/now-sync-spec.md`](specs/now-sync-spec.md) §4) |
| engagements and instances | `GET POST /v1/client/orgs/{org}/engagements` (POST = the direct door); `GET /v1/client/engagements/{id}`, `…/{id}/gate`; `GET /v1/client/orgs/{org}/instances`; `GET /v1/client/instances/{id}`; `GET /v1/provider/{p}/engagements`, `…/{id}`, `…/{id}/gate`; `GET POST /v1/staff/engagements`; `GET PATCH /v1/staff/engagements/{id}`; `GET /v1/staff/engagements/{id}/gate`; `GET POST /v1/staff/instances`; `GET /v1/staff/instances/{id}`, `POST …/{id}/retry-step` |
| gate, deploys, retention | `PUT /v1/client/engagements/{id}/gate` (🔁, `If-Match`); `PUT …/deploy-envs`; `POST …/deploy-consents` (🔁), `DELETE …/deploy-consents/{env}`; `GET PUT …/retention`; `GET PATCH …/settings`; `PUT /v1/provider/{p}/engagements/{id}/trusted-actions`. `GateSettings` also carries `waiver_texts`, `deploy_consent_text`, `provider_trusted_action_kinds`, `trusted_actions_proposal`, `has_automated_agent` and `rev` |
| approvals | `GET /v1/client/orgs/{org}/approvals`; `GET /v1/client/approvals/{id}`; `POST …/{id}/decision` (🔁); `GET /v1/provider/{p}/engagements/{id}/approvals`; `POST …/{id}/send-plan` (🔁); `GET /v1/provider/{p}/console/queue[/{id}]`; `POST …/queue/{id}/{claim,approve,edit,reject}` (approve / edit 🔁) |
| lifecycle | `POST /v1/staff/engagements/{id}/{suspend,resume,end}` (🔁); `POST /v1/provider/{p}/engagements/{id}/end-request`; `POST /v1/client/instances/{id}/{pause,resume}` (🔁); `PATCH /v1/client/instances/{id}` |
| offboarding | `GET /v1/client/engagements/{id}/offboarding`; `GET /v1/provider/{p}/engagements/{id}/offboarding`, `POST …/offboarding/{step}`; `POST /v1/staff/engagements/{id}/offboarding/{step}` ([`specs/offboarding-spec.md`](specs/offboarding-spec.md)) |
| work | `GET /v1/client/orgs/{org}/tasks`; `GET /v1/client/tasks/{id}`; `GET /v1/client/instances/{id}/diary`; `GET /v1/client/orgs/{org}/daily-reports`; `GET /v1/provider/{p}/engagements/{id}/tasks`; `GET /v1/provider/{p}/tasks/{id}`; `GET /v1/provider/{p}/instances/{id}/diary`; `GET /v1/provider/{p}/console/daily-reports[/{id}]`; `PATCH …/daily-reports/{id}` (`If-Match`); `POST …/daily-reports/{id}/send` (`If-Match`) |
| human time logs | `GET /v1/client/engagements/{id}/time-logs`, `…/human-summary`; `POST /v1/client/time-logs/{id}/{approve,dispute}` (🔁); `GET POST /v1/provider/{p}/engagements/{id}/time-logs`; `PATCH /v1/provider/{p}/time-logs/{id}` |
| hours and payouts | `GET /v1/client/engagements/{id}/{hours,balance}`; `GET /v1/provider/{p}/engagements/{id}/{hours,balance}`; `GET /v1/provider/{p}/balance`; `GET /v1/provider/{p}/payout-statements[/{id}]` |
| connections | `GET /v1/client/orgs/{org}/connections`, `POST …/connections/start`; `POST /v1/client/connections/complete`; `GET PUT /v1/client/engagements/{id}/routes`; `GET POST /v1/staff/gateway/apps` |
| outbound webhooks | `GET POST /v1/client/orgs/{org}/webhook-endpoints` (POST 🔁), `DELETE …/{id}`, `POST …/{id}/test`, `GET …/{id}/deliveries`; `GET POST /v1/provider/{p}/webhook-endpoints` (POST 🔁), `DELETE …/{id}`, `POST …/{id}/test`, `GET …/{id}/deliveries` |
| realtime | `GET /rt/sse?topics=…` (session; `Last-Event-ID`) |
| MCP | `POST /mcp` (JSON-RPC 2.0, Streamable HTTP; no credential or a provider API key) |
| agent machines | `POST /v1/instance/meter-events` (role `instance`, mutual TLS) |
| Ever One events | `POST /internal/platform-events` (role `api`, cluster only) |
| other webhooks in | `POST /v1/webhooks/{tool}/{app_key}[/…]` and `POST /hooks/{tool}/{app_key}[/…]` in the role `gateway`. `POST /v1/webhooks/everworks` (flag `everworks.door`) and `POST /v1/webhooks/stripe/connect` (flag `payouts.stripe_connect`) are in the role `hooks` and not built: `501 not_implemented` with their flag on, `404 feature_disabled` without |

## Where the API differs from the specs

Sections are api-spec's unless another spec is named. "Not served" means the operation is not in `/v1/openapi.json`.

| Where | What the API does | What the spec says | Why |
|---|---|---|---|
| §3 sign-in paths | `/v1/auth/magic-link`, `/v1/auth/magic-link/redeem` and `/v1/auth/sign-out`, with `origin: web \| admin` in the body | `/v1/client/auth/magic/{login,verify}`, `/v1/staff/auth/{login,verify}` | one sign-in surface serves both origins; there are no alias routes |
| §1.3 session transport | `Authorization: Bearer <session>`, forwarded by the app's web server | an `x-ops-session` header and an `x-ops-proxy-auth` HMAC | who reaches `ever-ops-api` is limited by the cluster's NetworkPolicy; the HMAC is not implemented |
| §1.3 staff sign-in | staff sign in by magic link on the `admin` origin, and by OpenID Connect when `EVER_OPS_OIDC_ADMIN_ISSUERS` lists an issuer | a magic link for staff only with the flag `auth.staff_magic_link` (off) | without an admin issuer the magic link is the only way in; the flag does not exist |
| §1.6 pagination | `{items}`: one page, no `next_cursor` | `?limit&cursor` → `{items, next_cursor?, total?}` | the lists served are bounded by one tenant or cut at a stated maximum |
| §5.1 `POST /orgs` | `{name, slug?, website?}` | `{name, country, timezone, website?, size?}` | `organizations` has no `country`, `timezone` or `size` column; the billing time zone lives in `billing_profiles` |
| §5.1 `require_mfa` | the organization's setting is stored and shown; nothing enforces it | members of an organization that sets it need a factor | customers have no second factor (`/v1/client/2fa/*` is not served) |
| §5A.2 `GET /catalog/{kind}/{slug}/prices` | the last segment is `price-mirror` | `prices` | the no-commerce gate refuses any route segment named `prices`; the mirror is read-only and labelled `source: ever_now` + `read_at` |
| §1.5 `invalid_email` | sign-in answers the code `invalid_email` (plus `errors[]`) | `validation` with the field code `email_invalid` | `@ever-ops/messages` maps `signin.error.invalid_email` |
| §1.3.2 TOTP lockout | a counter per user in each API process; every attempt **reserves** a slot before its code is checked (a success gives it back), so parallel guesses get at most 5 checks | 5 failures → 15 minutes | the in-process limiter is §1.8's fallback without Valkey; it is per replica |
| security-spec §6.2.4 item 3 | the staff surface takes `admin` sessions only, which never carry a provider; a person may be staff and a provider member | `/v1/staff/*` refuses a principal with a `provider_id` | the owner of a self-hosted instance is both; a provider principal (a `web` session or an `ops_prov_` key) is refused on `/v1/staff/*` |
| gateway spec §1.3, deployment-spec §1.1: tool webhook path | the `gateway` role serves both forms with one handler: `/v1/webhooks/{tool}/{app_key}[/…]` and `/hooks/{tool}/{app_key}[/…]` | the two specs name one form each | a tool's app manifest works with either; on `ops-hooks.ever.co` only `/hooks/*` is routed to the gateway |
| §5.3 connect flow | the tool redirects to the customer app (`{public_url}/connections/callback/{tool}`), which calls `POST /v1/client/connections/complete` with the owner's session and `{state, code}` | the tool redirects to Ever Ops's callback | the owner who started the flow must complete it (the `state` is bound to that person). `apps/web` has no callback page yet |
| gateway spec §5.2 `tracker.label` | adds only; a non-empty `remove` is refused (`payload_invalid`). Removals go through `tracker.update_issue` `fields.remove_labels` (`issue.update`) | `{issue_ref, add[], remove[]}` → `label.add` | removing a label is not "add a label": as `label.add` (class A) an auto-approved kind could change an issue |
| gateway spec §5.2 `tracker.agent_activity` | Linear posts only a `response` (as a comment on the routed issue); other types are refused (`activity_unsupported`) | `message.progress` for types other than `response` | a progress note posted as a plain comment is stronger than `message.progress` (class A): on another team's issue it would skip `comment.issue`'s review |
| §5.6 direct door answer | `202 {engagement_id, kind, state: "draft", code, next: "provider_review"}`, with `direct_source = provider_site` | `202 {engagement_id, kind, state: "draft", starts_at?, next}` | there is no slot calendar to book into (§5A.3 is not built), so a request always lands on the provider's desk; the customer sees the code at once |
| §5.2B waiver and consent text | `url: /legal/<kind>/<version>` (relative to the customer app); `waiver_text_sha256` / `consent_text_sha256` is the SHA-256 of `"<kind> <version> <package_ref>"` | the legal text's URL and hash | the texts live in the legal package; `legal_versions` carries no hash of the text itself, so the hash binds the version and its package path |
| §5.2B `PUT …/gate` body | also takes `trusted_action_kinds` (required for `provider_decides`: the list the owner was shown, else `409 trusted_list_changed {current}`) and `If-Match` (the gate's `rev`; not checked when going back to `buyer_approves`) | `{gate_mode, waiver_version?}` | the waiver must record the list the owner read: a proposal can lapse or change without the owner seeing it |
| §1.3 step-up | only where the change widens the gate: `provider_decides` / `no_gate`, enabling an environment, giving a consent, retention, letting members approve. Going back to `buyer_approves`, removing an environment and withdrawing a consent need an owner in person but no fresh sign-in | ⤴ on `PUT …/gate`, `…/deploy-envs`, `DELETE …/deploy-consents` | a stale sign-in must never keep an owner from tightening the gate |
| §5.2 decision `422 comment_required` | a rejection needs a comment | the code is listed without its rule | the agent reads the comment; a rejection without a reason leaves it guessing |
| §5.2 decision of a `trusted_actions` approval | `approve` answers `409 waiver_required` (accept with `PUT …/gate`); `reject` works | silent | only a waiver makes a list trusted |
| §5A.5 console queue | the queue, its items, and claim, approve, edit, reject on approval items | also snooze, resolve, ask-client, messages, sessions and the `buyer_approval_pending` lane | the API serves the operator's side of the approvals; the rest of the console is not built |
| §5A.5 `…/daily-reports/{id}/regenerate` | not served | listed | the job that drafts reports is not built; the operator edits and sends a draft that exists |
| §5A.5 supervised operators | a `supervised` operator's approval counts like any other | held as "pending co-sign" | co-signing is not built |
| §5.2 diary | `?from&to&task&billable_only`, one page of at most 31 days (744 hours) | `?kind&has_note&cursor&limit` | the hour buckets are bounded by the window; notes are the provider's, so a customer has nothing to filter by note |
| §5A.4 `…/engagements/{id}/diary`, `…/daily-reports` | per instance (`/v1/provider/{p}/instances/{id}/diary`), and the console's report list filtered by `?engagement` | per engagement | the diary is one bucket per instance per hour; the console owns the report drafts |
| §7 one-off production-deploy approval | the approval reaches the runtime as its `action.result` (`approved`, the payload as `result`); `config.update` carries only the standing consent | an approved `deploy.production` sets `production_deploy_approved` for that one deploy (`config.update`) | the vendored `GateSettings` has no id for a one-off approval; `action.result` answers exactly the deploy the runtime asked for |
| §5.2B `DELETE …/deploy-consents/{env}` | no idempotency key; idempotent by state: an already withdrawn consent answers `204` again, an environment that never had one `404` | 🔁 | a retry after a lost answer gets the same `204` |
| §5A.4 `PUT …/trusted-actions` | the same list as the pending proposal changes nothing (no new approval, no new `rev`); at most 10 proposals per engagement per day (`429 rate_limited`) | silent | a provider must not be able to keep the customer's `If-Match` stale or flood the inbox |
| §7 `config.update` delivery | queued on the outbox topic `instance:<id>:config` (the vendored `ConfigUpdate`, `config_version` = the topic's sequence from 1, `signature: null`). The gate changes fill the gate fields, `managed` and `retention_days`; `egress_allow`, `budget_overrides` and `toolchains` are `{}` and `allowed_models` is `null`, meaning **unchanged** | sent over the link, signed | the instance link (WebSocket) and its signing key are not built; the link merges these frames into the instance's current config and treats "no frame yet" as version 0 |
| §7 the rest of the instance surface | `POST /v1/instance/meter-events` only | `/enroll`, `/link`, `/uploads`, `/github/token`, `/secrets/lease` | not built |
| metering-billing-spec §4.1 event schema id | `ever-tech.meter.v1` only, the one id of the vendored contract | `ever.meter.v1`, with `ever-tech.meter.v1` as an alias | the runtime's contract (`vendor/ever-one/instance-proto`) makes the check |
| §7 instance serial | the current serial only (`agent_instances.cert_serial`), recorded from Ever One's `machine.identity_issued` (the machine view first, else the event's `data.serial`); an instance whose serial was never recorded is refused | the current serial **or the previous one inside its overlap window** | an overlap window needs an identity renewal, which Ever One does not offer; there is one serial per instance |
| §6.4 `POST /v1/staff/instances` | `{engagement_id, agent_slug, team_member?, release?, isolation?, size?, trial?}` | `{…, region?, target?}` | region and target come from the tenant's Ever One target policy (`backend: auto`) |
| §8A `release` label | `release=<slug>_<ver>` | `release=<slug>@<ver>` | Ever One's label values are `[A-Za-z0-9._-]{0,63}`; `_` never occurs in a slug, so the value stays unambiguous. A kill switch by release selects with this form |
| §8A quota at onboarding | `instance.provision` registers an unknown tenant with Ever One's default quota (`GET` → `404` → `PUT {}`) and never overwrites a quota Ever One holds | `PUT /v1/tenants/{id}/quota`, target policy and client policies at provider onboarding | onboarding does not call Ever One |
| §8A pushed events | `POST /internal/platform-events` takes Ever One's **service token** as a bearer (`EVER_OPS_EVER_ONE_EVENTS_TOKEN`, `…_TOKEN_PREVIOUS` during a rotation; constant time) **and** an Ed25519 signature by one of `EVER_OPS_EVER_ONE_EVENTS_KEYS`: `Ever-One-Timestamp` (± 300 s) and `Ever-One-Signature: ed25519=<base64>` over `"<timestamp>.<raw body>"`. Without both variables the route does not exist; one event per push | mutual TLS with Ever One's caller identity, the body signed with the provisioner's Ed25519 key (no header named). deployment-spec §1.1 writes the path as `/v1/internal/platform/events` | a path under `/v1` would be forwarded by the web servers' public proxy. The header names are Ever Ops's own choice; the worker's **pull** by cursor needs none of this |
| §5.2 `…/hours` | `?from&to` → `{unit, total_min, days[], by_instance[]}` (unit by mode: instance, team, member or human minutes) | `?from&to&group=day\|week\|instance\|member` → series by mode | the per-week and per-member series need the fold (working intervals → billable minutes), which is not built; the day series comes from `engagement_day_minutes`, the view the usage reports are defined on |
| §5.2 `usage-reports`, `schedule`; §5A.6 `statement.pdf/.csv`, `usage-statements.csv`, `statements`, `usage-charges`, `reports/*` | not served | listed | the API serves the minute pools, the day series, the ledger balance and the payout statement rows |
| §5.2A `…/time-logs`, `…/human-summary` | `person: {slug, name}`, the newest 500 (`?from&to&status`); summary `{week, pending, disputed}` | `person: {name, photo}`, `?cursor`; summary `{week, balance_min?, next_report_at}` | a photo is the catalogue's (by slug); the balance is `GET …/balance`; there is no usage-report job to take a next time from |
| §5A.4 `POST /time-logs/timer/{start,stop}` | not served: the portal's timer posts the start and the stop at once (`logged_via: portal_timer`) | a server-side timer | an open log without an end breaks the overlap guard and the summary |
| §5.5, §5A.1 webhook endpoints | the spec's routes plus the provider's `GET …/{id}/deliveries`; `test` answers `202 {event_id}`, at most once per 30 s (`429`); at most 10 active endpoints per owner (`409 limit_reached`); 5 dead deliveries disable an endpoint | `DELETE …/{id}` disables; `POST …/{id}/test`; the customer's `GET …/{id}/deliveries` | a provider reads its delivery log like a customer; the limits bound the fan-out and the traffic one owner can cause |
| §10 frame `id` | a cursor of the connection's positions (`c1.<digest of its topics>.<seq per topic>`). Topics as in the table, plus `staff:engagements` (`platform.engagements.write`: the providers' end requests); `instance:{id}:events` for the provider's console only | `id: <ulid>` | a cursor replays every topic by sequence, nothing missed or repeated; the customer's client-safe subset of an instance's events needs the instance link, which would write them |
| §11 MCP tools | the public read tools except `list_agent_releases`, and `catalog_list` / `catalog_get` for a provider key with `provider.catalog.write` | also the drafts, the provider console, leads and audit tools, and the staff tools | an edit is live at once, so there are no draft revisions to write; the other tools belong to surfaces that are not served |
| role health probes | `/healthz` of the `hooks`, `instance` and `gateway` roles are plain routes, not API operations | silent | probes are not part of the contract |

## Catalogue (linked profiles + operational definitions)

- **No price in Ever Ops.** Humans, agents and teams carry no rate field; a body with one is refused (`422`). The only
  prices are rows of `ever_now_price_mirror` read through `ever_now_listing_current`, served read-only at
  `…/{kind}/{slug}/price-mirror` as one `listing` object with `source: ever_now`, `source_version` and `read_at` — every
  price-like field sits inside it. Team `billing_mode` is shown with its label and sentence and refused on PATCH
  (the Ever Now listing sets it; a database trigger keeps it equal to the newest mirror row).
- **Operated / Automated**: an operated agent names a default operator of the same provider; switching to
  Automated needs `accept_responsibility: true` from a person (never a key) and answers the consequences sentence on
  refusal; switching back to Operated needs an operator **certified** for that agent.
- **Teams**: one provider (`422 provider_mismatch` from the same-provider triggers), operated agent members name an
  operator **certified** for that agent (`422 validation`, `not_certified`), automated members carry the provider's
  acceptance; a list naming a member twice is refused (`422`, `duplicate`; partial unique indexes keep one live seat
  per person / agent per team); members that stay keep their row (matched by id), members that leave get
  `active_during` closed — no row is deleted. The guard runs on `…/check` and, under the team row lock, before a team
  is published (`409 team_incomplete`): the structural rules of `teams_publishable()` **plus** "the lead and every
  current member are published and approved themselves" (every name and photo on a public card went through
  moderation; a `team_only` member is published but not sold alone). On a **published** team, member and lead changes
  must keep the structural rules (else `409 team_incomplete`, nothing is written) — so changing a published team's
  lead means unpublish, change, publish. A member whose own profile stops being public (unpublished, hidden) is left
  off the public card rather than failing the read.
- **Managed switch carries to team seats**: switching an agent Operated ↔ Automated updates its live team seats (an
  operated seat gets the new default operator, an automated one the acceptance just given) and sends approved teams
  of a non-internal provider back to moderation; running instances keep their frozen mode (`agent_instances.managed`).
  The switch is absolute (sets a state), so it takes the row lock instead of `If-Match`.
- **Publication + moderation** (catalogue-spec §9.3): `channel=provider_site` (the default) is the provider's own feed,
  `ever_now` is "List on Ever Now" (the same act as `POST …/ever-now/listings/{kind}/{slug}`), and `ever_works` only
  records the wish on the profile's sync row: nothing is sent to Ever Works. Unpublishing pauses every channel. An
  external provider's first publication waits in `pending` until Ever Ops staff approve
  (`/v1/staff/catalog/{kind}/{slug}/moderation`); internal providers are auto-approved. A material change of
  an approved entry of a non-internal provider goes back to `pending` **whether or not it is published** (so
  unpublish → edit → publish cannot skip moderation): anything the public profile shows — agents: name, title, tier,
  avatars, bio, card blurb, good-at, skills, experience, track record, tech list; people: names, title, bio, Upwork
  link; teams: name, lead, tagline, description, what-we-do, members; a managed switch. Publishing never undoes a staff
  decision: `hidden` stays hidden, `changes_requested` goes back to `pending`. Track-record operators must be persons
  of the same provider (`422 provider_mismatch`). A unique value other than a slug answers `409 taken` naming the
  field (`repo_full_name`), never the row that holds it.
- **Mirror provenance is a type**: `ListingMirror.source` is the closed enum `MirrorSource` (`ever_now`), and the
  no-commerce gate only treats an object as a mirror when its `source` schema is pinned (`const` / `enum`) to mirror
  channels — a free-text `source` + `read_at` exempts nothing (control in `tools/check-no-commerce.mjs --self-test`).
- **Public reads** show published + approved entries of active providers only (explicit filters on top of the catalogue
  RLS), with their active Ever Now link and no price / availability; the feed's `updated_at` is the newest change among
  the provider's published profiles and links, so its strong `ETag` moves on a publish or a link change and `If-None-Match`
  answers `304` otherwise.

## Engagements and instances

- **Reads per surface.** Customer and provider handlers run in their tenant transaction: an engagement or instance of
  another org / provider answers `404` (RLS + explicit tenant keys). The names of the other party come from
  `engagement_parties()` / `instance_agent()` (migration `20261101002100`), `SECURITY DEFINER` functions that answer
  only a **party** of the engagement — a provider never reads its customer's org row, a customer never reads an
  unpublished agent, yet the DTOs carry exactly the names they need. The customer instance DTO has no machine, runtime
  or model data; machines are on the staff DTO only.
- **Direct door** (`POST /v1/client/orgs/{org}/engagements`, owner in person, 🔁): exactly one of agent / team /
  person, published + approved and sold by the public catalogue (a listed agent or team; a person with a sellable
  role), of the named active provider (`422 provider_mismatch` otherwise); `intent: hire` only
  (trials apply through `/v1/client/trials`); a profile with an active Ever Now link — or any profile of a
  `ever_now_only` provider — answers `409 buy_on_ever_now {buy_more_url}`; a person not `sold_alone_in_ops` `409
  invalid_state`; a team running as many trial / active engagements as its concurrency `409 team_at_capacity` (counted
  across customers on the system pool: a count, no rows). The result is a `draft` with channel `direct` on the
  provider's desk (event and audit row to both parties), **no money in Ever Ops**, and a body that names a price is
  `422`. Codes are taken under a per-org advisory lock.
- **Staff** (`platform.engagements.write`, system pool, audited + outbox to both parties): create on a provider's
  behalf (any channel; a direct engagement names its source; a team engagement freezes the team's mirrored billing
  mode), `PATCH` with `If-Match` for the booking, lead operator, outside contract and the start (`draft → trial |
  active`, `trial → active`; team capacity checked first under the team row lock; a guard that only fires at `COMMIT`
  answers `409`, never `500`). Suspend / resume / end, gate mode, deploy permissions and retention are not here (their
  own commands, or the customer's).
- **Instances through Ever One** (`POST /v1/staff/instances`, `platform.provisioning.run`, 🔁 → `202 requested`): the
  agent must be the engagement's provider's, the engagement agent or team (never human) and not paused / ended, the
  release `available` (current by default), a team engagement fills a seat of the agent **with room**
  (`team_members.instances` live instances per seat), the agent's `max_instances` is respected; the ordinal, the cap
  and the seats are read under one advisory lock per agent. In the same transaction: the instance, its first state
  transition and the job `instance.provision`. The worker job (`crates/worker/src/jobs.rs`, claimed `FOR UPDATE SKIP
  LOCKED`, stale claims re-taken after 10 min, backoff `30 s · 2^n`, then hourly **without end** — a command never
  expires, §8A) registers the tenant if Ever One does not know it, mints the enrollment token **once per job** (SHA-256
  in `enrollment_tokens`, the token itself in the worker-only job payload until the machine is mirrored, so every retry
  sends the byte-identical body under the same idempotency key), then `POST /v1/machines` as caller `ever-ops` with
  tenant = provider, client = customer org, labels `engagement`, `agent`, `tier`, `release` (+ `team_engagement`),
  key `<job>.create`, and mirrors the machine (`machines`) while moving the instance `requested → provisioning` in one
  transaction. Ever One unavailable → retry. Ever One refuses the **request** (policy, quota, invalid) → instance
  `failed`, job parked with the reason. Ever One refuses the **caller** (`401` / `403`, a key replayed with another body,
  a bad client configuration) → job parked, instance left `requested`; `POST /v1/staff/instances/{id}/retry-step` 🔁
  makes it due again once fixed (`/v1/staff/instances/{id}` shows `provisioning.state` and `last_error`).
- **Transport.** `ever-ops-plugin-platform-ever-one` wraps the vendored client: `EVER_OPS_EVER_ONE_URL` + caller certificate
  (`EVER_OPS_EVER_ONE_CLIENT_CERT`, `_CLIENT_KEY`, optional `EVER_OPS_EVER_ONE_API_CA`; each the PEM or a file path; the older
  `EVER_OPS_PLATFORM_*` names still work while the current one is unset, with a warning at start) — required on a hosted
  instance; `EVER_OPS_EVER_ONE_FAKE_CALLER`
  (Ever One's `platform-fake`) is refused hosted. `EVER_OPS_EVER_ONE=fake` runs the in-memory `platform-fake` plugin on a
  self-hosted test stack. Without any, `instance.provision` jobs stay due (§8A failure policy). `EVER_OPS_EVER_ONE_RESIDENCY`
  (default `eu`) is sent with every machine: organizations carry no residency of their own.

## Instance identity and meter ingest

- **mTLS on the `instance` role** (`ever_ops_api::instance::serve_mtls`): the listener demands a client certificate that
  chains to **Ever One's Instance CA** (`EVER_OPS_EVER_ONE_CA_BUNDLE`; listener certificate `EVER_OPS_INSTANCE_TLS_CERT`
  + `EVER_OPS_INSTANCE_TLS_KEY`; the older `*_FILE` / `EVER_OPS_INSTANCE_CA_FILE` names still work while the current one is
  unset, with a warning at start) during the TLS handshake — no certificate, or another CA's, never reaches a handler.
  Without the three variables the role answers `503`. The verified leaf reaches `InstanceCaller`, which reads its URI SAN
  `spiffe://one.ever.co/instance/<id>` (the legacy `ever.tech` domain is not accepted), and refuses (`403
  instance_refused`) an unknown instance, a serial that is not the one Ever Ops recorded, a `destroyed` / `failed`
  instance or an `offboarded` provider, and a certificate outside its validity (an HTTP/2 connection may outlive it).
  Ever Ops issues no certificate. A peer that does not authenticate cannot hold the listener: the handshake and the
  request headers must finish within 10 s, at most 1 024 connections are open at once (the role shares the process
  with `api`), and an accept error backs off. Without mTLS configured the role still runs, and every instance call
  answers `401 instance_unauthenticated` (only the mTLS listener attaches a certificate).
- **`POST /v1/instance/meter-events`** (the vendored `ever-one-instance-proto` types; > 500 events or > 512 KiB → `413`):
  each event is checked by the contract's own rules (`MeterEvent::check`) and Ever Ops's storage rules (ULID event id,
  UUID boot / task ids, bounded text, no NUL), must name the **calling** instance (else an `identity_mismatch`
  anomaly), is stored append-only with `ON CONFLICT DO NOTHING` — a replay of the same event is acknowledged again,
  another event on the same `(boot_id, seq)` is a `payload_conflict` (the first stands) — and marks the instance dirty
  for the fold (the VM clock clamped to the last 7 days). Every refused event is recorded as an anomaly with its `seq`
  (`event_rejected` for rule failures): the runtime never retries it, so it counts as settled. `acked[boot_id]` is the
  highest `seq` up to which **every** `seq` of that boot is settled — a gap holds the acknowledgement, so the runtime
  never drops an event Ever Ops did not store (metering spec §4.1). A replay with the same event id and another payload
  is acknowledged as the stored one (first wins).
  `meter_reason` includes the contract's `billing_suspend`, and `meter_anomalies.kind` includes `event_rejected`.
- The operation is in `/v1/openapi.json` (tag `instance`, security `instance_mtls`, `x-ever-ops-role: instance`) with the
  contract's schemas, and the mTLS test validates its answers against it.

## Hours, balances and payouts

- **Minutes only on the buyer side.** `…/engagements/{id}/hours` (`billing:read` for keys): the day series from
  `engagement_day_minutes` and minutes per instance, in the engagement's unit (by billing mode); `…/balance`: the minute
  pools (no money fields — what Ever Now charged stays Ever Now's), purchased / used / refunded / expired / remaining
  minutes, `buy_more_url` = the profile on Ever Now for Ever Now engagements, and for a direct engagement no remaining
  balance but `note: "billed by <provider> outside Ever Ops"`. Pools count when they are the engagement's, the
  organization's, or one of its instances'. A limit of the view `engagement_day_minutes`: its human and per-member parts
  do not tie a person's minutes to the engagement's organization, so on the provider side the minutes of a person who
  works on several engagements are summed into each.
- **Provider money is pass-through, read-only.** `/v1/provider/{p}/balance` sums the provider's ledger accounts
  (`provider:payable|holdback|receivable:<id>`, liabilities shown positive); `/payout-statements[/{id}]` lists the
  statements under RLS (the app role holds `SELECT` on `payout_statements`, whose policy is `provider_isolation`). The no-commerce gate allows exactly two pass-through response fields — `channel_fees_minor` (the channel's
  seller fee the provider bears) and `trial_fees_minor` (trial fees in full) — and only on the payout-statement routes
  (`API_PASS_THROUGH` in `tools/check-no-commerce.mjs`, mirroring the column allowlist), with a control that the same
  field anywhere else is refused (and only for `GET`).

## How the contract is proven

- `crates/integration-tests/src/contract.rs` loads the document this build generates and checks **every answer every
  API test receives**: the operation exists (method + template), the status is declared (or `default`), the media
  type is declared, the body validates against the declared JSON Schema (2020-12, `$ref`s resolved in the document);
  it records coverage, and each surface's suite demands that every operation of its tags was exercised. Its own
  known-bad controls (`the_checker_bites`): a body off its schema, an undeclared media type, a problem off `Problem`,
  an operation not in the document.
- `crates/integration-tests/src/isolation.rs` **generates** the provider × customer isolation cases from the
  document: every customer operation with `{org}` called by org A's owner and org A's key with org B's ids (→ `404
  not_found`), every provider operation with `{provider}` called by provider A's owner and key with provider B's slug
  (→ `403 not_provider_member`), every staff operation called with customer and provider `web` sessions (→ `403
  not_staff`). A case leaks on any success, any other answer, or any answer that names a tenant-B identifier. A route
  whose path parameter the suite cannot fill fails the suite. **Known-bad control:** the same cases against a planted
  router that serves B's data to anybody — every case must be reported.
- `tools/check-no-commerce.mjs` (preflight) reads the generated document: no commerce path segment, **no request body
  property or query parameter in the price / fee / charge vocabulary**, a price in a response only inside a mirror (an
  object with `source` + `read_at`, at any depth below it), and none on `/v1/public/*` except the Ever Works catalogue
  route — each rule with a known-bad control (`tools/fixtures/no-commerce/openapi-bad-api.json`). Property names that
  only look like commerce are listed with a reason in the gate (`card_blurb`: a catalogue card, not a payment card).
- Customer routes addressed by a resource's own id (`/v1/client/engagements/{id}`, `/v1/client/instances/{id}`) get
  tenant B's ids from buyer A's session and org A's key (→ `404`); tenant B's engagement and instance ids and codes are
  secrets no answer may name.
- `crates/integration-tests/tests/schema_names.rs`: every `ToSchema` type name is unique across Ever Ops's crates —
  `utoipa` keys components by the bare name, so a collision would silently describe one type under both uses. Known-bad
  control: a planted duplicate is found.
- The isolation suite also generates **own tenant, foreign resource** cases (provider A's slug with provider B's agent,
  person or team slug → `404`; org A with org B's key id → `404`) and **public** cases (tenant B's unpublished entities →
  `404`); a refusal for a missing key scope or a key on a session-only route counts as safe.

## Gate modes, waivers, deploys, retention

- **Who.** Gate mode, waivers, deploy environments, deploy consents, retention and settings are an **owner's, in
  person**: a key answers `403 key_not_allowed`, a member or viewer `403 forbidden`. Every change that widens the
  gate also needs a sign-in from the last 15 minutes (`403 reauth_required {reauth_url}`, api-spec §1.3):
  `provider_decides` / `no_gate`, enabling an environment, giving a consent, retention, letting members approve.
  Tightening never does (back to `buyer_approves`, removing an environment, withdrawing a consent). Reads are any
  member's, or a key's with `engagements:read`. OIDC sessions take `auth_time` from the identity provider's ID token
  (`…/oidc/<id>/start?reauth=1` sends `prompt=login`), so the step-up holds for those users too.
- **Gate mode** (`PUT …/gate`, `If-Match` = `GateSettings.rev`): `provider_decides` / `no_gate` need
  `waiver_version` = the newest *published* `gate_waiver_<mode>` text (else `409 waiver_required
  {current_version}`); the current waiver is withdrawn and a new `waiver_acceptances` row records the mode, the text
  version and — for `provider_decides` — the trusted list the owner was shown, sent back as `trusted_action_kinds`
  and checked against `provider_trusted_action_kinds` (the provider's pending proposal, else the list of the newest
  `provider_decides` waiver; `409 trusted_list_changed {current}` when it moved). Only a waiver makes a list
  trusted. The pending proposal becomes `approved` (decided by the owner).
  `buyer_approves` withdraws the waiver and clears the trusted kinds; leaving `no_gate` withdraws every standing
  deploy consent (database trigger). A repeat of the current state changes nothing (no audit, no frame). The
  database re-checks it all at commit (`engagements_waiver_guard`).
- **Deploys**: `PUT …/deploy-envs` sets the environments (lower-case names, ≤ 10, no duplicates); a
  consent for an environment no longer enabled is withdrawn. `POST …/deploy-consents {env, consent_version}` only
  under `no_gate` (`409 invalid_state`), only with an automated agent on the engagement (`409 invalid_state`), only
  for an enabled environment (`403 deploy_not_enabled`), only with the current `deploy_consent` text (`409
  consent_required`); `201` when recorded, `200` when the same consent is already current. `DELETE …/{env}`
  withdraws it (`404` when there is none).
- **Trusted kinds** (`PUT /v1/provider/{p}/engagements/{id}/trusted-actions`, `provider.engagements.write`, a person
  with a factor presented in the last 5 minutes): class R / G kinds of the closed vocabulary of agent-repo-spec §3.5 only (`422
  not_trustable` for `deploy.*`, `pr.merge`, class A or F; `422 enum_invalid` outside the vocabulary). The proposal
  is a buyer approval (`subject = trusted_actions`, 7 days — `approvals.expiry.plan_days`) superseding an older
  pending one; the same list again changes nothing; at most 10 a day per engagement (`429 rate_limited`). Nothing
  changes for the runtime until the owner accepts a waiver listing it.
- **Retention**: 7–180 days (`422 out_of_range`); refused once the engagement ended (`409 invalid_state`: the
  export's retention went to Ever One at offboarding).
- **Runtime config** (§7): every change queues the vendored `instance-proto` `config.update` for each live
  instance (not `destroyed` / `failed` / archived) on the outbox topic `instance:<id>:config`; `config_version` is
  that topic's sequence. An **operated** instance never carries the standing consent (`production_deploy_approved:
  false`, no `deploy_consents`) — its deploys are approved one by one. Audit rows name both the customer and the
  provider; events go to `org:<org>`, `provider:<provider>` and the realtime topic `engagement:<id>:gate`
  (`gate.mode_changed`, `gate.waiver_accepted`, `gate.deploy_envs_changed`, `gate.deploy_consent_changed`,
  `retention.changed`, `gate.trusted_actions_proposed`).

## Approvals

- **Who decides.** A **buyer** approval (`approver_kind = buyer`): an owner; a member only where the engagement lets
  members approve (`members_can_approve`); a customer key with `approvals:decide` (it decides as its creator, checked
  to be an owner still: `403` otherwise); a viewer never. A **production deploy or a merge** only an owner in person — and for an operated agent only after its operator's review (`409 operator_review_pending`). An
  **operator** approval (an operated agent's R / G action) is decided from the provider's console queue by an operator
  of the provider (`provider.console.operate`, a person of the provider: `403 not_an_operator` otherwise) — the
  operator assigned to the instance, the engagement's lead operator or the operator the item names; owners and admins
  decide any item (`403 not_assigned` otherwise). A claim holds an item for its operator 10 minutes (`409` for the
  others meanwhile). The customer sees operator approvals for the record and gets `403` deciding one. The database re-checks every decision
  (`approvals_guard`, `approvals_client_decides_class_c`).
- **Decision rules.** `approve` | `reject` (a reject needs a comment: `422 comment_required`); an edit (the buyer's
  `edited_payload`, the operator's `body`) only on a message / comment action (`message.*`, `comment.*`,
  `email.send`), and it changes the proposed content fields only (`text`, `body`, `subject`, `title`, `message`,
  `comment`) — never a recipient, a channel or a repository, never an added field (`422`); a decided approval answers
  `409 already_decided {state}`; a lapsed one becomes `expired` (audit row, `approval.expired`), its action is
  dropped and the answer is `410 expired` — stored under the request's `Idempotency-Key`, so a retry replays it.
  When an approval leaves `pending` anywhere, its open console items close (database trigger, migration
  `20261101002700`), which also re-checks two rules at the database: an operated agent's merge — not only its
  deploy — is reviewed first, and a deploy or a merge is decided by an owner, never a member.
  The operator's review of a deploy or a merge keeps the approval pending (the queue item moves to `waiting_client`,
  event `approval.forwarded_to_client`); the operator's refusal withdraws it (`withdrawn`) before it reaches the
  customer.
- **Frames.** Every decision of an **action** approval queues the runtime's `action.result` (vendored
  `instance-proto`; `approved` — an edited message is `approved` with the edited payload — or `rejected`, the comment
  as `note`, the final payload as `result`) on `instance:<id>:link`, with the
  runtime's `action_id` / `task_id` from the proposed payload (the approval id when absent). Delivery belongs to the instance
  link. A lapsed approval becomes `expired` when somebody tries to decide it; no job expires it earlier.
- **Plans.** `POST /v1/provider/{p}/engagements/{id}/send-plan {title, plan_md}` (`provider.engagements.write`)
  (🔁) creates a buyer approval `subject = plan` (7 days) superseding an older pending plan
  (`approval.superseded`); approved, the plan is stored on the engagement (`plan.accepted_plan`, `accepted_at`,
  `accepted_approval_id`). A plan is scope only — never a commercial term (prices are Ever Now's).
- **Events.** The customer's topic `org:<org>:approvals` carries the approval only; the console item, its
  resolution and the operator's note stay on the provider's topic and in the audit row.
- **Who raises them.** Plans and trusted-action proposals are raised by the provider through the API. Action approvals
  and their console items answer a runtime's `action.request`, which arrives over the instance link: the link is not
  built, so only the demo seed and the tests create them.

## Tasks, diary, daily reports

- **Customer reads** (any member; keys: `tasks:read`, `diary:read`): the org's tasks (`?instance&engagement&state&from&to`,
  newest first, at most 200) and one task with its **client-safe** events — the kinds `message.received`,
  `mention.received`, `ticket.*`, `pr.*`, `ci.status`, `task.created`, `task.state_changed` (never an operator note, a
  budget threshold, the approval or action plumbing, an instance state), each payload projected to allow-listed keys
  (`task.state_changed`: `from`, `to` — never a reason) and the actor reduced to its kind (`agent`, `connector`,
  `operator`, `system`; no ids); the newest 500 events, oldest first. An instance's diary hour buckets
  (`?from&to&task&billable_only`, at most 31 days, `from` rounded down to its hour; summary, tasks, commits, PRs,
  messages, files, screenshots, `worked_minutes`, and `billable_minutes` only for an instance billed on its own —
  a team billed as a team bills the union of its members' time per hour, so its hours show worked minutes only —
  never the operator notes); the **sent** daily reports only (their `rev` is the sent text's).
- **Provider reads** (`provider.engagements.read`): an engagement's tasks, one task, an instance's diary — the
  **console** (`provider.console.operate`, which keys never hold) sees every event and the operator notes; billing
  members and keys see the client-safe view.
- **Daily reports** (`provider.console.operate`): the console lists drafts and sent reports (`?state=draft|sent`).
  Who writes: an owner or admin of the provider, the engagement's lead operator, or an operator assigned to one of its
  instances; a **team** report is sent by its lead or an admin (operator-console spec §2.3, §7.4; `403 not_assigned`,
  `403 not_an_operator` for a member without a person). An edit takes `If-Match` (`rev` = the draft's MD5; `409
  stale`) and is audited (`report.edited`); sending takes the `If-Match` of the version previewed (a draft changed
  meanwhile is `409 stale`) and stores it as `final_md` with `sent_by_person_id`. A sent report never changes — the
  API refuses and the database refuses (migration `20261101002800`). The delivery to the customer's channels and the
  e-mail digest, the job that drafts a report and its lint (no tokens, model names, internal notes or
  prices in a report) belong to the worker and are not built: sending puts `daily_report.sent` on the outbox.
- Tasks and diary rows come from the instance link (`task.state`, `diary.upsert`), which is not built; the API reads
  them and stores the operator's report edits.

## Lifecycle

- **Staff kill switch** (`platform.engagements.suspend` or `platform.kill_switch`, §1.3.1; 🔁): `suspend` holds the
  **running** instances (`ready`, `working`, `waiting` → `suspended`, reason `staff_suspend`) with a `pause` command and
  an Ever One `instance.stop` job (power-off), and the engagement → `paused`, remembering the state it left. The worker
  has no handler for `instance.stop` and `instance.start` yet: the jobs stay due and the machine is not powered off. A paused instance (the customer's or the operator's pause) stays paused; an instance
  not running yet is held by its provisioning job, which waits while the engagement is paused. `resume` brings back
  exactly what the kill switch held (`ready`, a `resume` command, an `instance.start` job) and the engagement's state; a
  team's concurrency is re-checked at commit. Each changed instance is announced on `org:<org>:instances` and the
  provider's topic.
- **End** (`platform.engagements.suspend` with a factor presented in the last 5 minutes — `403 factor_stale`; 🔁):
  the engagement → `ended` (`retention_until` set by trigger), every instance not yet archived or destroyed — a
  `failed` one too — → `archiving` with a `drain` command, and the job `engagement.offboard` queued once: it opens the
  offboarding record ([`specs/offboarding-spec.md`](specs/offboarding-spec.md)). Nothing is deleted.
- **End request** (`provider.engagements.write`, keys allowed): recorded on the engagement (`plan.end_request`) and
  announced on `staff:engagements`; archiving starts only with the staff `end`.
- **Customer controls** (owner, member / `instances:control`; 🔁): `pause` a running instance (`client_pause`);
  `resume` only what the customer paused — `409 paused_by_staff` while staff hold the engagement or its provider is
  not active, `409 no_hours` / `cap_reached` / `payment_overdue` while the meter or the worker hold the instance for
  its balance, a cap or a dispute (those reasons are theirs to set), `409 invalid_state` otherwise. `PATCH
  /instances/{id}` `{display_name}` (required; `null` clears) — unique per org among live instances, case-insensitive
  (a database index too: `409 name_taken`).
- **Transitions** record the actor (`user:<id>` — a key's creator) and a reason only for moves into `paused` /
  `suspended` (Ever One's rule for the runtime).

## Human time logs

- **What they are** (api-spec §5.2A): the hours a provider's people log on an engagement. Operations
  only: approved minutes go into the usage report on the Ever Now channel or stay a record (Upwork,
  `billing = upwork_record` from the person's engagement membership or the Upwork door; otherwise `pool`). No price,
  no invoice.
- **Who and where** (writes need a writable provider; provider keys are refused, `key_not_allowed`): own time with
  `provider.console.operate` and a person of the provider (`403 not_an_operator` without one), anyone's — `person` by
  slug, a live (not archived) person of this provider (`422` otherwise) — with `provider.engagements.write`. The person
  must be on the engagement (`403 not_assigned`): a human engagement's member; on a team or agent engagement a team
  seat, a membership, the lead operator or an operator assigned to one of its instances. The `kind` follows the
  data model: `human_engagement`; on a `team_rate` team the lead's time is `team_lead` (it joins the team-hour union);
  a `per_member` team's seated human is `team_member`; anything else is `extra_operator`.
- **Rules**: a `trial` or `active` engagement; at least a minute, at most 16 hours, never in the future, never before
  the engagement started; one person never logs overlapping time (the exclusion constraint, `422 validation`, code
  `overlap`). The person's display name is recorded with the log (a guard trigger), so the buyer reads who worked even
  when the profile is not published. Evidence links are stored as `[{kind: "link", value}]`.
- **Corrections** (`PATCH`; own: console, anyone's: engagements.write): a `pending` log, or a `disputed` one whose
  correction changes its span without adding minutes (`422 correction_required`; an empty correction is `422
  unchanged`). The log is `pending` again, its dispute and any earlier approval cleared (the dispute stays in the audit
  row's `before`), and its 72-hour auto-approval and 14-day dispute window restart from the correction (`corrected_at`).
  An approved or reported log is `409 already_decided` (a reported one's correction is a usage-report adjustment).
  `task_ref: ""` clears the reference. Corrections are allowed after the engagement ended (the dispute may come late).
- **Customer** (any member reads; keys `billing:read`): the engagement's logs (`?from&to&status`, newest first, at most
  500) and the week's summary (Monday 00:00 UTC to now: logged, approved-or-reported and reported minutes; pending and
  disputed counts). **Decisions** (🔁): an owner, a member where the engagement lets members approve
  (`members_can_approve`), a key with `approvals:decide` whose creator is still an owner; a viewer never decides.
  `approve` takes a pending log (`409 already_decided` otherwise, with its `state`). `dispute` takes a pending or
  approved log with a reason (20–2 000 characters) and the minutes disputed (1 – the log's minutes) within 14 days of
  the latest of its end, its writing and its last correction (`410 expired` after) — a backdated or re-corrected log
  stays disputable; a disputed log goes to the provider's desk.
- **Auto-approval**: `auto_approves_at` (72 hours after the log was written or last corrected) is shown on a pending
  log; a log written more than 7 days after it ended waits for the buyer's explicit approval (metering-billing-spec
  §4B) and has none. No job approves the log when that time passes yet, and nobody is notified.
- **Events and audit**: `time_log.created` / `.approved` / `.disputed` / `.corrected` on
  `engagement:<id>:time-logs` (decisions also on `provider:<id>`); audit rows name the org and the provider, a dispute
  carries its reason, a key's decision its scope (`approvals:decide`). Database refusals answer fixed messages.

## Outbound webhooks

- **Endpoints** (customer: an owner in person, or a key with `webhooks:manage` while its creator is still an owner;
  provider: `provider.settings.write`, keys allowed, writes and tests on a writable provider): `{url, events[]}` →
  `201` with the signing secret `whsec_…`, shown once — an idempotent replay answers without it, a list never shows
  it. The secret is sealed under `EVER_OPS_CONNECTORS_KEK` (XChaCha20-Poly1305, bound to the endpoint's id);
  without the key, registration answers `503 not_configured` and the worker delivers nothing. Events come from the
  owner's vocabulary (customer, §5.5: `instance.state_changed`, `task.done`, `approval.requested`, `approval.decided`,
  `diary.hour_closed`, `daily_report.sent`, `hours.threshold_reached`, `usage_report.sent`,
  `engagement.gate_mode_changed`; provider, §5A.1: `catalog.changed`, `catalog.moderated`, `engagement.created`,
  `engagement.state_changed`, `lead.created`, `trial.submitted`, `payout.paid`, `incident.declared`). At most 10
  active endpoints per owner (registrations of one owner are serialised, `409 limit_reached`). `DELETE` disables
  (idempotent; the row stays, `disabled_reason: owner`); 5 dead deliveries in a row disable an endpoint too
  (`dead_deliveries`, integrations-spec §2A.4). `POST …/test` sends `webhook.test` to that endpoint, at most once per
  30 seconds (`429 rate_limited`). The audit row records the URL's host and SHA-256, never the URL (a path may carry a
  token).
- **SSRF guard** (§12): `https` only, no credentials in the URL, at most 2 000 characters; the host must be a public
  address or a name that is not local (`localhost`, `*.local`, `*.internal`, `*.home.arpa`, `*.lan`, single labels);
  a trailing dot and upper case are normalised and the request goes to the name that was checked. Blocked: private,
  loopback, link-local (cloud metadata), CGNAT / Tailscale (`100.64/10`, `fd7a:…` inside `fc00::/7`), documentation
  (incl. `3fff::/20`), benchmarking, multicast and reserved ranges, and IPv6 forms that embed an IPv4 address (mapped,
  translated, NAT64, 6to4). Names are looked up as absolute (no search domain), 5 s at most. At registration — before
  any transaction opens — a name that resolves must resolve to public addresses only (one that does not resolve yet
  is accepted); **every attempt** resolves again, refuses the set if any address is internal, and the HTTP client's
  only resolver answers that checked address for whatever name it is asked (no second lookup: DNS rebinding cannot
  reach inside), with no proxy, no redirects and 5 s for the request. Error messages never echo an internal address.
  `EVER_OPS_WEBHOOKS_ALLOW_HOSTS` (self-host only; a hosted instance refuses to start with it) names hosts a self-hosted
  instance may deliver to inside its own network.
- **Publishing**: a state change calls `ever_ops_db::events::webhook` in its own transaction. Only when an active
  endpoint of the owner is subscribed to the event (`webhook_subscribed`, a `SECURITY DEFINER` boolean) does it write
  a curated, client-safe payload on `webhooks:org:<id>` / `webhooks:provider:<id>` and a `webhook.fan_out` job; the
  API never sends a request. Published: `approval.decided` (the buyer's and the operator's decisions),
  `approval.requested` (a plan sent, trusted kinds proposed, a deploy or merge forwarded to the buyer:
  `forwarded_by: operator`), `engagement.gate_mode_changed`, `daily_report.sent`, `instance.state_changed` (the
  customer's pause / resume, staff suspend / resume / end per instance, an Ever One event; never the staff reason) for
  customers; `engagement.state_changed` (staff suspend / resume / end), `engagement.created` (a direct-door request, an Ever
  Now purchase) and `catalog.moderated` for providers. An endpoint may subscribe to the other events of the vocabulary; nothing publishes
  them, because the features they announce are not built.
- **Delivery** (worker, system pool): `webhook.fan_out` creates one delivery per active subscribed endpoint (the test
  event only for its endpoint; idempotent per endpoint × event) and a `webhook.deliver` job numbered `attempt: 0`.
  Deliveries run in their own lane (up to 16 at once after the other jobs of a run), each attempt bounded by its
  timeouts, so a slow endpoint never holds the queue. The body is `{type, timestamp, data}` from the outbox row — the
  same bytes on every attempt — with the provider's slug as `data.provider` (never its id). Headers: `webhook-id` (the
  event id, stable across retries), `webhook-timestamp`, `webhook-signature: v1,<base64 HMAC-SHA256("{id}.{ts}.{body}")>`
  (Standard Webhooks). A 2xx answer delivers; anything else — another status, no answer, the guard's refusal —
  schedules the next attempt after 5 m, 30 m, 2 h, 6 h and 24 h (a job numbered after it), and the sixth failure gives
  up. Every attempt is recorded only if it is the delivery's next one, so a re-run or duplicated job does nothing and a
  delivery never runs two retry chains. The log (`GET …/deliveries`, newest 100) shows each delivery's state
  (`pending`, `retrying`, `delivered`, `given_up`), attempts, last status or error and next attempt; it is read on the
  system pool after the endpoint was found in the caller's tenant transaction.

## Realtime

- **`GET /rt/sse?topics=a,b`** (a session — customer, provider or staff; keys `403 key_not_allowed`; at most 20
  topics, `422` when missing or malformed; ids are canonicalised, so an upper-case id names the same topic). Through
  the web app's same-origin proxy (`/rt/*`), which streams the answer and closes the API's side as soon as the browser
  goes away. At most 5 streams per person
  (`429 too_many_streams`) and 1 000 per process (`503`).
- **Authorisation per topic** against the session, the spec table only: `org:{org}:{instances,approvals,diary,hours,
  connections,trial,members}` — a member of the org (`exports`: the owner); `user:{usr}:notifications` — that user;
  `engagement:{id}:{time-logs,gate,team}` — a member of its org or a provider member with `provider.engagements.read`;
  `instance:{id}:diary` — a member of its org; `instance:{id}:events` — the provider's console
  (`provider.console.operate`); `provider:{p}:{queue:all,slots}` — console, `catalog` — catalog.write,
  `engagements` — engagements.read, `leads` — engagements.write, `payouts` — payouts.read, each with the provider's
  second factor where the role needs it; `staff:{stream}` — a staff session with a factor and the stream's scope. The
  bare `org:{org}` and `provider:{p}` topics (keys, payout accounts, settings, provisioning detail) are never
  streamed. A refused topic gets `event: denied {topic, reason}` (`not_allowed` never says whether the subject
  exists; `unknown_topic`) and is not followed; when nothing is left the stream ends.
- **Frames**: one hub per process polls the outbox once a second for every followed topic (the lowest position any
  connection holds) and fans the events out — a bounded queue per connection; one that cannot keep up gets
  `event: reset` and reconnects. Each topic is followed by its gap-free sequence (the writer holds the topic's counter
  until it commits). `id` is a cursor of the connection's positions; `Last-Event-ID` replays every topic after its
  position (at most 5 minutes old, 500 a topic, 1 000 in all), else `event: reset` (the client refetches) — a cursor
  made for other topics, or ahead of them, resets too. `data` is the payload with `topic` (and `at` unless the payload
  has its own). A heartbeat comment every 25 s; `retry: 3000`; a connection lasts at most an hour.
- **Revocation**: every 30 s (`EVER_OPS_RT_REAUTH_SECS`) the session is checked again **without touching it** (a stream
  never keeps an idle session alive) and every topic re-authorised: a sign-out or an expired session denies all
  topics (`signed_out`) and ends the stream; a removed membership or a lost scope denies the topics it covered; a
  database error keeps everything until the next check.

## MCP

- **`POST /mcp`** — Model Context Protocol over Streamable HTTP: one JSON-RPC 2.0 request per POST (a batch, a body
  that is not JSON-RPC: `400 -32600`; unparsable: `400 -32700`), answered `application/json`; a notification is
  `202`; `GET /mcp` (a server-initiated stream) is `405`. Methods: `initialize` (protocol `2025-06-18` or `2024-11-05`, neither with
  JSON-RPC batches; an unknown version gets the newest; capabilities `tools`), `ping`, `tools/list`, `tools/call`
  (unknown method `-32601`; an unknown tool, a tool the credential is not offered, bad arguments `-32602`). Through
  the web app's same-origin proxy (`/mcp`).
- **Every tool is a REST call** through this instance's own router — one code path, one authorisation: the public
  tools are sent without any credential (they read exactly what an anonymous caller reads: published, approved
  entries of active providers; no price, no availability), the provider tools with the caller's key. Arguments are
  checked before they reach a path (slugs `^[a-z0-9-]{1,80}$`, `kind` of `agents`, `humans`, `teams`). The result
  carries the REST answer as `structuredContent` and as text; a REST refusal is `isError: true`.
- **Credentials**: none — the public read tools (`list_providers`, `get_provider`, `list_agents`, `get_agent`,
  `list_people`, `list_teams`, `get_team`, `get_provider_catalog`); a provider API key — those and the tools its
  scopes allow (`catalog_list`, `catalog_get` with `provider.catalog.write`), each call audited
  (`mcp.tool_called`, actor `key:<id>`); a customer key or a session — `403 mcp_credential`. Every tool is read-only
  (`readOnlyHint`); no tool publishes, sends, approves, decides, moderates, provisions, pauses, destroys, adjusts
  minutes, pays out, pushes to Ever Now, changes a gate mode or grants. A provider tool asks for its own
  scope even where the REST read needs none (stricter, never looser). The audit row's actor is
  `provider_member` / `key:<id>` (§11 says `api_key`; the audit vocabulary has no such kind).
- **Transport limits**: the REST router the tools go through is built once (beside the served one, so a tool can
  never reach `/mcp` again); at most 120 calls a minute per client address or key (`429 rate_limited`); an `Origin`
  other than this instance's is `403 origin_refused` (DNS rebinding); an unknown `MCP-Protocol-Version` is `400`; an
  `Authorization` that is not `Bearer <key>` is `401`; ids are strings or integers (`null` is `400 -32600`); a
  notification runs nothing; the request id is carried into the REST call and the audit row.

## Ever One's events in

- **Two paths, one inbox.** Ever One pushes each event to `POST /internal/platform-events` (cluster only — the route
  is outside `/v1`, so no public origin reaches it; its service token **and** its Ed25519 signature, so a leaked token
  alone forges nothing) and the worker **pulls** both streams by cursor every `EVER_OPS_EVER_ONE_EVENTS_PULL_SECS` (30 s)
  when an Ever One Provisioner is configured (`GET /v1/events?after=`, `GET /control/v1/events?after=`; cursors in
  `ever_one_event_cursors`). Both store into `webhook_inbox` (source `ever_one`, `ever_one:<event id>`): a redelivery
  or the same event from the other path is stored once (`{stored: false}`). NUL in an event is replaced (Postgres
  refuses it).
- **The pull never stalls.** Each stream is pulled on its own (one worker at a time: a session advisory lock); each
  event is stored in its own savepoint — one that cannot be stored is recorded as a failed inbox row and the cursor
  moves on; a cursor Ever One refuses (`400`/`410`/`422`) is dropped and the stream re-read from the start (stored
  events dedupe). `ever_ops_ever_one_event_pulls_total{stream, outcome}` shows a stream that only fails.
- **Tenancy before storage.** `tenant_id` must be a provider; the event's instance must be that provider's, a mirrored
  machine must belong to that instance, and `client_id` the instance's (or the mirrored machine's) org — else
  `422 tenant_mismatch` and nothing is stored (a pulled event of another tenant is skipped with a warning); the tenant
  is checked again when the event is applied.
- **In order per instance.** The job `platform.handle_event` takes an advisory lock on the event's instance (else its
  machine, else its tenant) and applies every pending event of it in `(at, id)` order, each in its own savepoint.
  Writes an older event could overwrite are guarded by the event's time (`at`, at most now + 5 min): the mirror's state,
  the certificate serial (`cert_issued_at`), the verified export — a late event never rolls a newer fact back. An event
  that must wait (its machine not mirrored yet while the instance is provisioning; Ever One's machine view not read yet)
  or fails stops its instance there and the job retries; after 12 attempts it is acknowledged with its reason and a
  needs-a-look item (`platform_event_stuck` / `platform_event_failed`). An event that needs Ever One's machine view on a
  Ever Ops without an Ever One Provisioner parks its job.
- **Only the current machine moves the instance.** A `machine.*` event of a machine that is not the instance's current
  one (the old machine after a resume, a new one before its cutover) changes the mirror only (`not_current_machine`).
- **Effects.** `machine.creating / running / started / ready / stopped / hibernated`: the mirror's state (`running`
  keeps `provider_server_id` and `ipv4`, the enrollment binding); `machine.identity_issued`: the certificate serial (Ever
  One's machine view first, else the event's `data.serial`) and its expiry — the instance role accepts only that
  certificate — and `provisioning → enrolling`; `machine.failed`: mirror `failed`, an instance being set up → `failed` +
  needs-a-look `provision_failed`, a live one an item `machine_failed`; `machine.unhealthy | quarantined | image_drift`:
  the mirror and an item; `machine.resumed`: the instance's machine becomes the new one (mirrored from Ever One's view);
  `machine.destroyed`: mirror `deleted`, instance → `archiving`; `export.verified`: the verified export on the instance;
  `export.failed`: a critical item; `wipe.completed`: → `destroyed` only with an export verified after the instance last
  worked, else a critical `wipe_without_export` item; `budget.hard`, `budget.soft`, `spend_cap.reached`,
  `usage.anomaly`: an item for the instance's provider (its operators for an operated instance, its admins for an
  automated one — never the buyer). Every state change writes its transition row (actor `platform`), the customer's
  `instance.state_changed` webhook and the realtime events. Anything else (`batch.*`, `quota.warning`, `target.*`,
  `cost.statement_closed`, `kill.*`, …) is stored and acknowledged as `recorded`.

## Connector gateway

- **Tool apps (staff).** `GET` / `POST /v1/staff/gateway/apps` (`platform.settings.write`): the shared "· Ever" apps —
  one per agent for Linear, GitHub and Telegram, one Slack app for all — with the agent they speak for, the name buyers
  see (never "Ever Ops") and their credentials. Credentials are write-only: sealed under the connectors key
  (`EVER_OPS_CONNECTORS_KEK`) bound to `tool | app_key`, never returned (`has_secrets` only); the app role may read an
  app's public face only (a column grant on `id, tool, app_key, display_name`). An app somebody connected keeps its
  agent (`422 validation` on `agent_slug`; a trigger also keeps its tool, key, identity mode and owning provider).
- **Connect (customer owner, in person).** `POST /v1/client/orgs/{org}/connections/start {tool, app_key}` mints a
  single-use `state` (32 random bytes; the row keeps its SHA-256, the owner, the app; 10 minutes) and the tool's consent
  URL (Linear: `actor=app`, the agent's own app user). `POST /v1/client/connections/complete {state, code}` — the same
  owner: the state is consumed first (compare-and-set, single use even if the exchange fails), the plugin exchanges the
  code and checks the granted scopes (Linear: `write`, `app:assignable` and `app:mentionable`, else
  `502 connection_failed`), the credential is sealed in `connection_secrets` (a data key per row under the connectors
  key, bound to the connection, the tool and the owning provider — the app's, copied by a trigger; none for a shared
  app) and the connection is `active` (`201`). A used, expired or another person's state is `422 state_invalid`. An app's active install in a tool workspace belongs to one organization (a
  unique index; ingress resolves an event's org from the app and the workspace): another organization completing it is
  `409 workspace_connected`, which names nobody. `GET /v1/client/orgs/{org}/connections` lists them (never a
  credential).
- **Routes.** `GET` / `PUT /v1/client/engagements/{id}/routes` (`PUT`: an owner, the whole list; left out =
  deactivated, never deleted): which of the engagement's instances may use which resource (a Linear team id, a channel,
  `owner/repo`) of which active connection of the same org; `listen` is `addressed` (default) or `ambient`. The route
  copies the instance's engagement, provider and team (database trigger). A connection through a provider's branded app
  is routed to that provider's instances only (`422 connection_refused`).
- **Ingress (gateway role).** `POST /v1/webhooks/{tool}/{app_key}[/…]` (and `/hooks/…`): the app's plugin verifies the
  signature over the raw bytes first (Linear: `Linear-Signature` = HMAC-SHA256 hex, `webhookTimestamp` within 60 s) —
  before anything but the app itself is read — then the raw body is sealed for 72 h (`raw_payloads`, the only place an
  unredacted secret exists; the worker sweeps it after, with lapsed connect states, every 5 minutes through the definer
  function `gateway_sweep()`), normalised to the
  canonical `Event`, matched to the active connection of that app and workspace (none: not stored, `unconnected`),
  redacted (`[REDACTED:<pattern>]`, gateway spec §11.1) and stored once per `(tool, idempotency key)` in `gw_events`. Answers:
  `200 {stored, duplicates, unconnected, ignored}`, `401 signature_invalid` (a bad or stale signature),
  `400 bad_request`, `404 not_found` (unknown app) / `feature_disabled` (tool off), `503 not_configured` (no connectors
  key) / `unavailable` (database: the tool retries). Our own app user's changes are echoes (ignored). Linear's dedupe
  id is `Linear-Delivery` (hashed when over 64 characters or unusual; the body's SHA-256 without it — never
  `webhookId`, which names the webhook). A Linear agent session on an issue (`created`, `prompted`) is
  `tracker.agent_session`, addressed to the app user it belongs to; its actor is the follow-up's author, or the person
  responsible for the session.
- **Executing on Linear.** Every write stays inside the action's target: the issue is the target's item (a payload
  `issue_ref` that differs is refused, never followed) and Linear must confirm it is in the target's team (issue ids
  span the workspace; a route names a team) — else `target_outside_route`; `tracker.create_issue` goes to the target's
  team. Each operation runs exactly what its kind was derived from (`KindFacts::with_payload` reads the executed
  fields): a transition's state is of exactly `to_state_type` and in the team; `tracker.label` only adds. Linear answers
  over 10 MiB are refused (gateway spec §11.4).
- **Valkey streams.** Each stored event's id is appended to `gw:norm:{shard}` (`xxhash64(conversation key) % 16`, so a
  conversation stays in order) under `EVER_OPS_VALKEY_PREFIX`; Postgres is the truth — the router routes an
  event once by locking its `gw_events` row, and polls Postgres when Valkey is absent or down
  (`ever_ops_gw_degraded_mode{component="valkey"}` = 1). `EVER_OPS_VALKEY_URL` (one node) or `EVER_OPS_VALKEY_SENTINELS` +
  `EVER_OPS_VALKEY_MASTER` (the master asked of the sentinels on every connect), `EVER_OPS_VALKEY_PASSWORD`.
- **Plugins.** `EVER_OPS_GW_LINEAR_ENABLED=true` turns the Linear connector on (api role: connect; gateway role:
  webhooks). A self-hosted test stack may point it at a local double (`EVER_OPS_GW_LINEAR_API_URL`,
  `EVER_OPS_GW_LINEAR_OAUTH_URL`, `http://` allowed only in self-host mode); `connector-fake` is that double (never a
  service). Linear is the only connector with code: a staff app for GitHub, Slack or Telegram can be registered, but
  nothing connects through it.
- **The policy gate** (`ever_ops_domain_gateway::policy`) is one pure function over agent-repo-spec §3.5 kinds. No
  request path calls it, or a connector's `execute`, yet: an agent's actions arrive over the instance link, which is not
  built. The kinds are derived by
  the gateway from the operation and its target (`ever_ops_connector_api::action::kind_of`) — never what a machine
  claims: an edit has the kind of the message it rewrites, from the gateway's own record of it. Hard blocks (secrets
  first, so a leak is reported whatever else is wrong; connection, routes, support, the release's `forbidden` and the
  class-F floor, merge switch, edits and deletions of anything but our own messages, suspended, frozen, foreign branded
  connection, deploy environment, an operator posting as an automated agent, a system post that is not one of the
  gateway's fixed templates), class C
  (`pr.merge`, `deploy.production`: the client's approval every time; an operated agent's operator first; the one
  exception an automated agent under a current `no_gate` waiver with a standing consent for that environment), then the
  gate modes with their waivers (`provider_decides` trusts only R/G kinds, never a deploy or a merge; operated agents
  always go to their operator). Property tests sweep every operation × target × agent × poster × gate configuration.
- **What the database keeps** (migration `…003700`): an action names an operator only for an operated agent, and one of
  the instance's provider (a `blocked` action may name one for an automated agent: the record of the refusal); the task
  of a binding, a delivery or an action is the instance's own, and the event it names its customer's; an action moves
  only along the state machine of gateway spec §5.3, a final one never changes, and its operator, task, origin and
  approval are fixed when it is stored; a tool user linked to a customer member is a member of the connection's
  organization.
