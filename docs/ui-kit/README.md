# `@ever-ops/ui` + `@ever-ops/tokens` — the Ever Now design system in Ever Ops

The contract is [`../specs/ui-kit-spec.md`](../specs/ui-kit-spec.md); this page says what is built, how to use it,
which gates guard it, and where the build deviates from the spec and why.

## Packages

| Package | Path | What |
|---|---|---|
| `@ever-ops/tokens` | `packages/kit/tokens` | `tokens.css` (custom properties, every colour one `light-dark()` pair), `tailwind.css` (`@theme inline reference` mapping: `bg-surface`, `text-kind-agent`, `ring-kind-human`, …), `theme.ts` (dark default, cookie + localStorage mirror, pre-paint script, `applyTheme`) |
| `@ever-ops/ui` | `packages/kit/ui` | the components (`src/components`), the fixed kit copy (`src/lib/copy.ts`), the only money formatter (`src/lib/price.ts`), `styles.css` (the `focus-ring` and `nums` utilities), `@ever-ops/ui/icons` (lucide-solid), `@ever-ops/ui/testing` (fixtures: Sample Agency's launch teams with mirrored prices) |
| `@ever-ops/ui-gallery` | `packages/kit/gallery` | **dev only, never deployed**: every component and state, `/` (all) and `/c/<component>`, dark by default, `?theme=light` pins light; served by `@ever-ops/serve` like the apps |

An app wires the kit in its stylesheet (both apps do):

```css
@import "tailwindcss";
@import "@ever-ops/tokens/tokens.css";
@import "@ever-ops/tokens/tailwind.css";
@import "@ever-ops/ui/styles.css";
@source "../../../packages/kit/ui/src";
@layer base { body { background: var(--bg); color: var(--fg); } a { color: var(--link); } }
```

Base element rules go in `@layer base`: an unlayered rule beats every Tailwind utility (an unlayered `a { color }`
would turn a primary link-button's ink text red).

## Components

Badges: `Badge`/`Chip` (variants neutral · human · agent · team · operated · automated · success · warning ·
danger · info), `KindBadge`, `HumanBadge`, `AgentBadge`, `TeamBadge` (+ member count), **`OperatedBadge`** (the
small label **"Ops"** with the word **"Operated"**), `AutomatedBadge`, **`AgentModeBadge`**,
**`ProviderBadge`** / `ProviderChip` ("operated by Sample Agency", verified, site link), **`BillingModeBadge`** (the
[teams spec](../specs/teams-spec.md) §3 sentences), **`StartsBadge`**, `StateDot` / `InstanceState`.
Prices and hours: **`RateChip`**, **`ListedPrice`**, `HoursMeter`, **`HoursBalance`**.
Cards: **`TeamCard`**, **`AgentCard`**, **`PersonCard`** / `HumanCard`, `ProviderCard`, `TeamMemberRow`, `Avatar`,
`AvatarStack`. Basics: `Button`, `IconButton`, `ButtonLink`, `Card`, `Spinner`, `Field`, **`ThemeToggle`**,
`Container`, `Section`, `PageHeader`, `Prose`, `Grid`, `Heading`, `VisuallyHidden`.
Forms (Kobalte): `TextField`, `Input`, `Textarea` (auto-resize), `MoneyInput` (minor units), `HoursInput` (minutes),
`Select`, `Combobox`, `Checkbox`, `RadioGroup` (plain or radio cards), `Switch`; `problemToFormErrors` maps the
API's problem+json onto fields. Overlays: `Dialog`, `Sheet` (logical start/end), `Drawer`, `Popover`, `Tooltip`,
`HoverCard`. `DropdownMenu`, `ContextMenu` (data-driven: items, checkbox / radio items, groups, shortcuts), `Tabs`
(line / pill, vertical), `Accordion` (real headings), `Toaster` + `showToast`.
Engagement controls: **`GateModePicker`** (You approve · The provider decides · No gate; the latter two open
the full versioned waiver, which must be scrolled to the end and ticked before "Accept and switch"),
**`DeployPermission`** ("Agent may merge", "Agent may deploy to <env>", off by default, each asks; the
standing approval of production deploys only for an automated agent under No gate), **`AgentIdentityPreview`**
("<Agent> · Ever" + the "via Ever" disclosure from `src/lib/disclosure.ts`, kept equal to the canonical template in
`crates/core/src/disclosure.rs` by a test).

Data display: `DataTable` / `Table` (caption, scoped headers, row headers, sortable headers with `aria-sort`, row
actions, empty state, a keyboard-reachable scroll region), `Pagination` (cursor: "Load more" + a polite count),
**`TimeLogTable`** (status text Pending / Approved / Disputed / Reported, a subtotal row per week, approve /
dispute on pending rows unless read-only), `CompareTable` (table on wide screens, stacked cards on narrow),
`Steps` (`aria-current="step"`), `Timeline`, `StatTile`, `Skeleton`, `EmptyState`, `ErrorState` (`role="alert"`,
request ID), `Command` (Ctrl/⌘ K palette) and `ProviderSwitcher`.

The compositions of the spec's §4 (`ConsoleShell`, `ActivationFlow`, `TrialFlow`, `CatalogueGrid`, `TeamDetail`,
`EngagementHeader`, `ApprovalCard`, `PayoutStatement`, `ListOnEverNowWizard`, …) are **not built**. The customer app's
shell (`AppShell`) and the provider portal's shell live in `apps/web/src/components`. A component a page misses is
added to the kit, not to the app.

### The rules the components enforce

- **Badge labels are exactly** Human · Agent · Team · Operated · Automated; the copy lives once in
  `src/lib/copy.ts` and is not editable per team or app. Never "Managed Agents" as a brand.
- **The Operated mark** renders the small label "Ops" (hidden from assistive technology) with the visible word
  "Operated"; assistive technology reads **"Operated — a human operator runs this agent"** (on Ever Ops). The
  description and tooltip follow `surface`: `ever_now` adds "through Ever Ops"; `provider_site`
  (sample-agency.example.com) says "a human engineer operates this agent" — no Ever Ops wording. Colour is never the
  only signal.
- **No price without Ever Now.** `RateChip`, `ListedPrice` and the cards render a price only when it is a
  `MirroredPrice` (`source: "ever_now"`, a valid `readAt`, positive integer minor units, a known unit) — the row of
  `ever_now_listing_current`. Anything else renders nothing. The read time is the chip's tooltip and spoken text,
  and shown under `ListedPrice` with "View on Ever Now". No subtotal, fee, tax or total exists in the kit;
  `HoursBalance`'s "Buy more hours on Ever Now" is a plain external link (a direct engagement shows hours only).
- **Billing mode** sentences are the [teams spec](../specs/teams-spec.md) §3 text verbatim; `explain={false}` moves the sentence into the tooltip
  and keeps it spoken.
- **Card actions are the caller's** (`actions: CardAction[]`): Sample Agency's cards get "Hire on Ever Now" only;
 humans may add "Hire Us on Upwork". External links get `rel="noopener noreferrer"` and a spoken
  hint; CTAs sit in a `nav` labelled "<name>: actions"; team members are a real `ul`.

## Theme

Dark is the default: an absent, empty or unknown choice is dark, and **nothing reads `prefers-color-scheme`**
(tested in `theme.test.ts` and proven in a real browser by the a11y gate, which runs the dark pass with the OS set
to light). Light only by the explicit `ThemeToggle`:

1. **without JavaScript** the toggle is a form `POST /theme` → the app server sets the `ops_theme` cookie
   (read during SSR, so the first paint is right) and redirects back (same-origin paths only);
2. **with JavaScript** the page flips at once (`<html data-theme>` + the localStorage mirror) and the same POST is
   sent in the background;
3. **per user**: for a signed-in person the app server forwards the choice to `PATCH /v1/me {theme}` (api-spec
   §5.1) and, at sign-in, copies `user.theme` from `/v1/me` back into the cookie, so the choice follows the person
   to another device (`packages/runtime/serve/src/theme-store.mjs`).

**The per-user record is not built in the API:** the `users` table has no `theme` column and the API serves only
`GET /v1/me`. The forward is refused (405) and ignored, and `/v1/me` carries no `theme`, so the cookie and the
localStorage mirror keep the choice per browser.

## Gates (each with a known-bad control)

| Gate | Command | Control | Where |
|---|---|---|---|
| a11y: axe on every gallery route and the apps' public routes, both themes, **0 serious/critical**; console errors (failed hydration) fail the route; dark-by-default with the OS on light; toggle end to end | `node tools/check-a11y.mjs --self-test [--screenshots <dir>]` | `tools/fixtures/a11y/bad.html` must report `button-name`, `color-contrast`, `image-alt`, `link-name` | CI job `a11y` (required via `ci-complete`); uploads the screenshots artifact |
| Inline critical CSS ≤ 64 KB on marketing routes, the full kit on every route | `node tools/check-css-budget.mjs --self-test` | a 65 KB stylesheet must be rejected | `gates` |
| Kit source rules: tokens only, logical properties, no `!important`, CSS-variable inline styles only, money formatted only in `price.ts`, no checkout wording, no "Managed Agents", "via Ever" in buyer-tool previews | `node tools/check-ui-kit.mjs --self-test` | `tools/fixtures/ui-kit/bad/` must trip all eight rules | `gates` |
| Per-component JS byte budgets: each module bundled alone (minified, Kobalte included, solid-js external), gzip ≤ baseline + 10 % in `packages/kit/ui/budgets.json`; a module without a budget fails | `node tools/check-kit-budgets.mjs --self-test` (`--update` re-records; justify growth in the PR's Self-review) | an over-budget and a missing-budget verdict must be rejected | `gates` |
| No webfonts | `node tools/check-no-webfonts.mjs --self-test` | a planted `@font-face` | `gates` |
| Token contrast, both themes (text ≥ 4.5:1, body ≥ 7:1, control boundaries ≥ 3:1) | `pnpm --filter @ever-ops/tokens test` | — | `gates` |
| Components (behaviour, a11y attributes, the price guard with eight not-mirrored controls) + SSR snapshots of the key views | `pnpm --filter @ever-ops/ui test` | — | `gates` |

`pnpm a11y` runs the a11y gate locally after `pnpm build` (Playwright's Chromium: `pnpm exec playwright install
chromium`).

## Decisions and deviations from the spec

- **Token values** are Ever Ops's own palette (ink on paper, one red signal); the token names follow Ever Now's. The
  kit tightened two of the values for WCAG: `--faint`
  (now ≥ 4.5:1 for text) and `--line-control` / `--line-control-hover` (≥ 3:1 control boundaries, WCAG 1.4.11).
- **Variants: `cva`** (`class-variance-authority`), no `tailwind-merge`: a caller's `class` is appended; the kit
  avoids conflicting utilities instead of resolving them at runtime.
- **`Avatar` is a native `<img>`** with an initials fallback, not Kobalte's `Image`, which renders the picture only
  after hydration (no photo on runtime-free pages).
- **`HoursMeter` is a `div role="meter"`** (value as text, an 80 % tick) — the native `<meter>` cannot be styled
  alike across browsers.
- **Badge tooltips are the native `title`** (supplementary only; the essential word is always visible and the
  description is spoken); the kit's `Tooltip` (Kobalte) is for focusable triggers.
- **Primary buttons are monochrome ink** (`--accent`), as the customer-app spec draws them; `--signal` is never on a
  money action.
- **JSX props are resolved once** (`children()`): reading a JSX prop twice in Solid creates its nodes twice and
  breaks hydration (the a11y gate's console check on the gallery catches it). Slots that live inside a portal (a
  dialog's footer) are resolved only inside the portal: resolving them while the dialog is closed creates nodes
  SSR never rendered.
- **Select / Combobox carry their form value in a `type="hidden"` input**, not Kobalte's hidden native select (a
  focusable element under `aria-hidden`, which axe rejects). `multiple` is not offered: several values are a
  group of `Checkbox`es.
- **Menus are non-modal** (`DropdownMenu`, `ContextMenu`): focus moves into the menu and back, Escape closes, but the
  page is not hidden from assistive technology — Kobalte's modal menu puts focus-trap sentinels inside `role="menu"`
  and `aria-hidden` on focusable page content, both rejected by axe. Dialogs, sheets and drawers stay modal.
- **Kobalte inline styles**: Kobalte's visually hidden native inputs carry their own inline style; the kit's own code
  sets CSS variables only (`check-ui-kit` + the SSR snapshot test, which exempts those inputs explicitly).
- **`Command` is a hand-built WAI-ARIA combobox** (input + listbox, `aria-activedescendant`) inside a `Dialog`:
  Kobalte's Combobox renders its list in a positioned popover, which does not fit inside a dialog.
- **Labels hold all visible text** (WCAG 2.5.3): a menu item's shortcut and a select option's description sit inside
  the item's label element.
- **The a11y gate opens every popup trigger** (`button[aria-haspopup]`: selects, comboboxes, menus, the palette,
  dialogs) **and what the gallery marks** (`data-gallery-open`: dialog, sheet, drawer, popover, menu) and the
  No-gate waiver, and runs axe on each open state in both themes.

## Screenshots

`just a11y` writes every gallery route at 375 px, full page, both themes (dark first), plus a 1280 px overview, to
`gallery-screenshots/` (build output, not committed). Each CI run of the `a11y` job uploads the same set as the
`gallery-screenshots` artifact. There are no visual-regression baselines (`toHaveScreenshot`): the screenshots are
compared by eye.
