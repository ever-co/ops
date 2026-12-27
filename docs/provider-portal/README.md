# Provider portal — `ops-app.ever.co/provider`

The spec is [`../specs/admin-spec.md`](../specs/admin-spec.md) §4A (provider portal),
§5 (editing model) and §6.1 / §6.2 / §6.15 (agent, human and team forms), with
[`../specs/catalogue-spec.md`](../specs/catalogue-spec.md) and [`../specs/teams-spec.md`](../specs/teams-spec.md). This
page records what the portal serves, where it deviates and how it is proven.

The portal is a role-scoped area of the `ops-app.ever.co` app (`apps/web/src/routes/provider/**`). It has the same session as
the customer area. It is gated by a provider membership and, for owners, admins and billing members, a presented TOTP.
Every read and write goes through the Ever Ops API (`/v1/provider/{provider}/*`) with the person's session as the
bearer. The API's provider scope and row-level security decide what a person sees; the portal never widens them.

## Routes

| Route | What it does |
|---|---|
| `/provider` | One provider: its desk. Several providers: pick one. None: says how to get an invitation. |
| `/provider/2fa?next=` | Enrol an authenticator (key + `otpauth://` link, ten recovery codes shown once), or present it (code or recovery code). The portal sends people here whenever the API answers `factor_not_enrolled`, `factor_not_presented` or `factor_stale`, then back to `next` (portal paths only). |
| `/provider/:slug` | Desk: counts, what needs attention (moderation, drafts, "List on Ever Now" errors), the onboarding checklist. |
| `/provider/:slug/catalog/agents[/:agent \| /new]` | Agents. The editor has Profile, **Mode** (Operated "Ops" / Automated; switching to Automated opens the consequences dialog with a required checkbox; back to Operated needs a certified default operator), Operators, Releases, **Pricing (read-only Ever Now mirror + Edit in Ever Now)** and Publication (provider site feed + List on Ever Now). |
| `/provider/:slug/catalog/humans[/:person \| /new]` | People: profile, the Upwork link and the Ever Now human profile, sold alone, Rates (read-only mirror), Publication. |
| `/provider/:slug/catalog/teams[/:team \| /new]` | Teams: profile and lead, the **member editor** (a human or an agent of this provider; an operated agent seat names an operator certified for it, an automated seat needs the acceptance of responsibility; the seat's mode is the agent's own), the **billing mode as mirrored** from Ever Now (never edited here), the composition check, Pricing (read-only) and Publication. |
| `/provider/:slug/catalog/prices` | Every listing of the provider as Ever Now holds it — price, block discounts, billing mode, member rates — with its read time and **Edit in Ever Now**. No input on the page. |
| `/provider/:slug/releases` | Releases across the provider's agents (registered by each agent repo's CI from `agent.lock.json`). Read-only. |
| `/provider/:slug/operators` | Operators with their live certifications per agent: certify (with an evidence link) and revoke; what each person drives; invite an operator (the invitee accepts in their own session). |

Not built in the portal: operator availability calendars and slots, customers and engagements, gate-mode defaults,
trials, payout statements, provider API keys and self-service onboarding.

## No price is editable in Ever Ops

Prices, block discounts, the trial slot, availability and a team's billing mode are Ever Now listing values (Ever Now is
the commerce master). The portal shows them **only** as the mirror the API serves (`source: ever_now`, `read_at`). Every
place that shows one also links **Edit in Ever Now**, the seller console page of that profile. Four layers keep it so,
each with a known-bad control:

1. **API** — no request body accepts a price (`deny_unknown_fields`; `tools/check-no-commerce.mjs` on the OpenAPI
   document). The portal e2e also sends an agent rate and a team billing mode from the portal's own origin: both `422`.
2. **Source** — `tools/check-ui-kit.mjs` rule `price-input`: the apps never render a `MoneyInput` or a form field named
   with price vocabulary (`price`, `rate`, `fee`, `discount`, `billing_mode`, `*_minor` …). The known-bad fixture
   `tools/fixtures/ui-kit/bad/bad.tsx` must trip it.
3. **DOM** — `tools/e2e/provider-portal.mjs` searches every portal page it visits for an editable control (input,
   textarea, select, contenteditable, ARIA textbox / spinbutton / combobox / slider, and hidden form fields) whose name,
   id, label or placeholder is price vocabulary. It must find none. The same check runs first on a planted page and
   must find all four planted controls and not `concurrency`.
4. **Types** — `@ever-ops/ui`'s `ListedPrice` / `RateChip` render nothing without `source: "ever_now"` and a `readAt`.

## Seller console links

`GET …/catalog/{kind}/{slug}/price-mirror` and `GET …/ever-now/listings/{kind}/{slug}` carry `console_url`:
`<EVER_OPS_EVER_NOW_URL>/console/accounts/<handle>` once the profile is listed, `<EVER_OPS_EVER_NOW_URL>/console` before
that, and nothing when the instance has no Ever Now (a self-host running operations only). **Assumption:** Ever Now's
seller-workspace API names no console path, so this path is Ever Ops's own default, set in one function
(`routes::ever_now::console_url`). `ever-now-fake` serves `GET /console` and `GET /console/accounts/{handle}` as a
stand-in, so the link works on the local stack.

## API additions for the portal

| Operation | What |
|---|---|
| `GET /v1/provider/{p}/operators` | The provider's operators — people with an operator membership **or** a live certification (the roster import certifies catalogue operators before their first sign-in; `member: false` until then) — with live certifications, the agents they are default operator of and their live team seats. api-spec §5A.3 `GET /operators`; it carries no load figures. |
| `GET /v1/provider/{p}/releases` | Every release of the provider's agents, newest first (admin-spec §4A.3 `/releases`). |
| `console_url` on `PriceMirrorView` and `ListingView` | See above. |

Both reads are covered by the generated provider × customer isolation suite (they take `{provider}` only).

## Decisions and deviations (defaults applied)

- **Server functions, plain forms.** Pages read through SolidStart queries and write through SolidStart actions
  (`apps/web/src/server/portal.ts`). Forms are plain HTML forms with the kit's components, so they also post without
  JavaScript. Revisioned writes send `If-Match` with the revision the page was read with; a stale save answers the API's
  `409 stale` in the form.
- **The portal never trusts its own hidden fields.** The provider slug and profile slug of a form are hidden fields; the
  API decides whether the person may use them. The e2e forges them to another provider's agent: `403
  not_provider_member`, nothing written.
- **A seat's mode is the agent's.** The member editor has no Operated / Automated switch per seat: the API derives the
  seat's mode from the agent. The switch lives on the agent (Mode section).
- **Release actions** (approve, set default, deprecate, kill switch) are not built in the API, so the portal shows
  releases read-only.
- **Workspace link** ("List on Ever Now" step 1, owner + fresh factor) is an API call (as in
  `tools/e2e/list-on-ever-now.mjs`); the portal lists profiles once the workspace is linked. The full wizard is not
  built.
- **The kit's `Select` has `disallowEmpty`**: choosing the selected option again keeps it, so a choice that always has
  a value (tier, lead, role, operator) cannot be emptied by a second click.
- **No QR code** on the enrolment page: the key and the `otpauth://` link are shown; the kit has no QR renderer.

## Proof

`tools/e2e/provider-portal.mjs` drives a real Chromium on a running stack (the all-in-one compose image with
`ever-now-fake` and Mailpit): sign-in by magic link, the second factor in the portal, the desk, an agent's profile
edited and restored, Automated through the dialog and back, a team member added with its operator and removed, a
certification granted and revoked, List on Ever Now, a console price shown read-only, Edit in Ever Now opening the
console stand-in, then the isolation checks against a second agency onboarded with `tools/e2e/onboard-agency.mjs`.
Every page passes axe (WCAG 2.2 AA, no serious or critical finding) in both themes, with no browser console error.

```bash
node tools/e2e/onboard-agency.mjs --base http://127.0.0.1:3000 --mailpit http://127.0.0.1:8025 \
     --staff owner@smoke.example.test --slug northwind-agents --owner owner@northwind.example
node tools/e2e/provider-portal.mjs --base http://127.0.0.1:3000 --mailpit http://127.0.0.1:8025 \
     --now http://127.0.0.1:18090 --owner <sample-agency owner e-mail> \
     --other northwind-agents --other-owner owner@northwind.example \
     --screenshots provider-portal-screenshots
```

`--screenshots <dir>` writes the portal's screens to `<dir>/dark/` (the default) and `<dir>/light/`, at 1280 px plus
one at 375 px. They are build output, not committed.
