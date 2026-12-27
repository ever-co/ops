# Spec — `@ever-ops/ui` and `@ever-ops/tokens` (SolidJS component kit, Ever Now design system)

The kit is the **Ever Now** design system as code for Ever Ops's two apps (`ops-app.ever.co`, `ops-admin.ever.co`):
a greenfield package built on `@kobalte/core` primitives with Tailwind v4 CSS-first and the Ever Now tokens (Ever
Now's own UI is one hand-written `app.css`; its `packages/kit/ui` is a stub). Locale/RTL and marketing-page components
that only an agency site needs are marked *(site)* and are not built for Ever Ops.

## 1. Packages

| Package | Contents | Consumers |
|---|---|---|
| `@ever-ops/tokens` (`packages/kit/tokens`) | `tokens.css` (custom properties, dark + light), `index.ts` (typed names), `tailwind.css` (`@theme inline` mapping), `theme.ts` (pre-paint theme script, **dark default — an absent choice is dark, `prefers-color-scheme` is not read**, Solid signal, the user's choice stored per user server-side and mirrored in localStorage, guarded for private mode; technique from Ever Now `apps/web/src/shell/theme.ts`; the per-user record is not built in the API, so the choice is kept per browser) | both Ever Ops apps, the kit |
| `@ever-ops/ui` (`packages/kit/ui`) | components below, `styles.css` (component layer), `icons` re-export of `lucide-solid`, `lib/cn.ts` | apps |
| `@ever-ops/ui-gallery` (dev only) | a SolidStart gallery route per component with all states, both themes, axe run | CI + designers |

Tooling: workspace packages consumed from source (no library build), `solid-js` 1.9.x peer, `@kobalte/core` latest,
Tailwind v4 (`@tailwindcss/vite`), `cva` for variants, `vitest` + `@solidjs/testing-library`, `axe-core` on the
gallery; Storybook not used (gallery route instead; one toolchain). The packages are private to this repository and
published to no registry; dependencies stay on their latest versions.

## 2. Token contract (names from Ever Now, values from the Ever Now design system)

**Names** follow the structure of Ever Now's `apps/web/src/app.css` (`ever-co/now`) so the two products can share one
file:

| Group | Tokens |
|---|---|
| Surfaces and ink | `--bg`, `--surface`, `--surface-2`, `--fg`, `--muted`, `--faint`, `--faint-glyph` |
| Lines | `--line`, `--line-strong`, `--line-control`, `--line-hover`, `--line-control-hover` |
| Brand and accents | `--accent`, `--accent-ink`, `--brand`, `--brand-hl`, `--brand-util`, `--brand-grad`, `--link`, `--signal`, `--signal-ink` (the one "live" colour; never on a money button) |
| Status | `--ok`, `--warn-fg`, `--warn-bg`, `--danger-fg`, `--danger-bg` |
| Elevation | `--shadow-1`, `--shadow-2`, `--popover`, `--shadow-pop`, `--focus-ring` |
| Type | `--font-sans`, `--font-serif`, `--font-mono` (all **system font stacks**), `--text-xs … --text-3xl`, `--leading-tight`, `--leading`, `--leading-loose` |
| Space and shape | `--space-1 … --space-8` (0.25 rem → 4 rem), `--radius-sm`, `--radius`, `--radius-md`, `--radius-lg`, `--radius-pill` |
| Layout | `--frame-max`, `--frame-gutter`, `--sidebar-w`, `--sidebar-rail`, `--topbar-h`, `--head-h`, `--measure`, `--canvas-max` |
| **Ever Ops's own** | `--kind-human`, `--kind-agent`, `--kind-team`, `--badge-operated`, `--badge-automated`, `--state-working`, `--state-waiting`, `--state-paused`, `--state-failed` (instance states), `--gate-buyer`, `--gate-provider`, `--gate-none` (gate-mode chips) |

**Values** are a palette in the **Ever Now design language** (ink on paper, one red signal colour), **not** Ever
Works'. **Type uses the system font stack everywhere**:
`--font-sans: system-ui, -apple-system, "Segoe UI", Roboto, "Helvetica Neue", Arial, "Noto Sans", sans-serif`,
`--font-mono: ui-monospace, SFMono-Regular, Menlo, Consolas, "Liberation Mono", monospace` — no webfont files are
shipped or preloaded. Each colour is written once as `light-dark(light, dark)` (Lightning CSS compiles it), as in
Ever Now. The contrast of every token is checked in both themes by the token package's tests.

**Default theme: dark, same as Ever Now** (one look across Ever products): **an absent
choice is dark** and the OS setting (`prefers-color-scheme`) is **not** consulted, exactly like Ever Now's `resolveTheme`
(architecture §12 P12); light only by the explicit toggle. `:root[data-theme="light"|"dark"]` pins as in Ever Now. **Both themes are fully supported**: every component,
state and gallery snapshot exists in dark and light, and both pass the contrast script.

Tailwind mapping via `@theme inline` so utilities like `bg-surface`, `text-muted`, `border-line`,
`rounded-md`, `h-topbar` resolve to tokens. Rules, held by `tools/check-ui-kit.mjs` over the kit and the apps: **no raw
hex past `tokens.css`**; logical properties only (`ms-`, `me-`, `ps-`, `text-start`; the checker refuses
`ml-/mr-/pl-/pr-/left-/right-`), which keeps i18n/RTL possible although Ever Ops ships English only.

## 3. Components (props, variants, a11y, notes)

All components: `class` passthrough, `ref`, forward DOM attrs, controlled + uncontrolled where stateful,
keyboard complete via Kobalte, visible focus ring (`--focus-ring`), `prefers-reduced-motion` respected, no
fixed widths, logical properties.

| Component | Base | Props / variants | A11y notes |
|---|---|---|---|
| `Button` | Kobalte Button | `variant: primary \| secondary \| ghost \| danger \| link`, `size: sm \| md \| lg \| icon`, `loading`, `leadingIcon`, `trailingIcon`, `as` (a/button) | `aria-busy` when loading; icon-only requires `aria-label`; money actions never use `--signal` |
| `IconButton` | Button | size icon, required label | |
| `Input`, `Textarea` | Kobalte TextField | `size`, `invalid`, `description`, `error`, `prefix/suffix` slots, `autoResize` (textarea) | label + description + error wired via Kobalte ids |
| `MoneyInput`, `HoursInput` | Input | integer minor units / minutes in, formatted out (port of Ever Now `money-input.ts`) | announces the formatted value |
| `Select`, `Combobox` | Kobalte Select/Combobox | `options`, `multiple`, `searchable`, `placeholder`, `renderOption` | listbox semantics; typeahead |
| `Checkbox`, `RadioGroup`, `Switch` | Kobalte | `label`, `description`, `invalid` | |
| `Dialog`, `Sheet` (side), `Drawer` (bottom, mobile) | Kobalte Dialog | `size`, `dismissible`, `title`, `description`, footer slot | focus trap, `aria-labelledby`; Sheet uses logical side (`start/end`) |
| `Popover`, `Tooltip`, `HoverCard` | Kobalte | `placement`, `offset` | tooltip delay 300 ms; never only-hover for essential info |
| `DropdownMenu`, `ContextMenu` | Kobalte Menu | items, groups, checkbox/radio items, shortcuts | |
| `Command` (palette) | Kobalte Combobox + Dialog | `items`, `groups`, `onSelect`, hotkey `mod+k` | |
| `Tabs` | Kobalte Tabs | `orientation`, `variant: line \| pill` | |
| `Accordion` | Kobalte Accordion | `multiple`, `collapsible` | heading level prop (`as="h3"`) |
| `Card` | div | `padding: none \| sm \| md \| lg`, `interactive` (hover lift), header/footer slots | |
| `Badge` / `Chip` | span | `variant: neutral \| human \| agent \| team \| operated \| automated \| success \| warning \| danger \| info`, `size` | kind variants use `--kind-*`; visible labels exactly **Human**, **Operated**, **Automated**, **Team** (never "Managed Agents"); text always present (colour is never the only signal) |
| `Avatar` | Kobalte Image | `kind: human \| agent \| team`, `src`, `name` (initials fallback), `size: 32 \| 48 \| 64 \| 96`, `ring` auto by kind; `AvatarStack` for team members | `alt` = name |
| `RateChip` | Badge | `amount`, `currency`, `unit` ("per operated agent-hour" / "per agent-hour" (automated) / "per team-hour" / "per hour" (humans)), `source: "ever_now"` (required), `readAt` | renders only a value read from Ever Now; without `readAt` it renders nothing (Ever Ops never shows a price it did not get from Ever Now) |
| **`ListedPrice`** | dl | `price`, `blockDiscounts?[]`, `billingMode?`, `profileUrl`, `readAt` | read-only mirror of the Ever Now listing, labelled "on Ever Now" with a link to the profile; no subtotal, fee, tax or total lines — those exist only in Ever Now's checkout |
| **`HoursBalance`** | div + `HoursMeter` | `used`, `bought`, `startsAt?`, `profileUrl?` | hours remaining of the engagement's Ever Now purchases; the button **"Buy more hours on Ever Now"** is a plain external link to `profileUrl` (Ever Now's checkout); a direct engagement (no Ever Now profile) shows hours only, no button |
| **`StartsBadge`** | Badge | `startsAt`, `kind: operated \| automated` | "Starts: <date, org timezone>" for operated agents and teams (the next free operator slot); "Starts: in minutes" for automated agents |
| **`GateModePicker`** | RadioGroup + Dialog | `value: buyer_approves \| provider_decides \| no_gate`, `waiverText` per mode, `trustedKinds?` (from the provider), `onAccept` | owner-only, step-up; `buyer_approves` is the default and needs no waiver; choosing the other two opens the full waiver text, which must be scrolled and accepted (the acceptance stores the text version); each option has one plain sentence of what happens |
| **`DeployPermission`** | Switch list | environments per repo, `noGateOptIn?`, `agentMode: operated \| automated` | default off per environment; enabling explains "each deploy will ask for your approval"; only for an **automated** agent under `no_gate` a separate opt-in "deploy without asking me each time" with its own consent text — never rendered for operated agents; a sibling switch "agent may merge" (each merge still asks) |
| **`AgentIdentityPreview`** | Card | `agentName`, `providerName`, `operatorName?`, `mode`, `tool: slack \| github \| telegram \| discord \| email` | shows how the agent appears in the buyer's tool: the name "<Agent> · Ever" and the disclosure "Hi, I'm {agent}, an AI agent operated by {provider} via Ever. {operator} supervises my work." (automated: "…a fully automated AI agent by {provider} via Ever…"); strings come from the gateway's template file, never typed in the app |
| `StateDot` / `InstanceState` | span | `state: provisioning \| ready \| working \| waiting \| paused \| suspended \| failed \| archived` | label text beside the dot |
| **`OperatedBadge`** (the "Ops" label) | Badge | `size`, `surface: ever_now \| provider_site \| ever_ops`, `href?` | renders the **small label "Ops" as the mark with the word "Operated"** beside it (the word always visible — never colour or the label alone); tooltip by surface: Ever Now — "Operated — a human operator runs this agent through Ever Ops"; provider sites such as sample-agency.example.com — "Operated — a human engineer operates this agent" (no Ever Ops wording); Ever Ops's own UI — "A human operator drives this agent and reviews its work before it reaches you". Never rendered inside buyers' tools (§5 copy check) |
| **`AgentModeBadge`** | Badge | `mode: operated \| automated`, `size`, `href?` (to "what this means"), `surface` | `operated` renders `OperatedBadge`; `automated` renders the visible text **Automated** with the tooltip "Fully automated: no operator. You choose how its irreversible steps are approved." |
| **`TeamBadge`** | Badge | `size`, `count?` (members) | visible text "Team" |
| **`BillingModeBadge`** | Badge + p | `mode: per_member \| team_rate`, `explain: boolean` (default true) | visible text **"Billed per member"** / **"Billed as a team"**; when `explain`, the fixed sentence underneath: per_member — "You pay each member's own hourly rate, only for the minutes that member actually works. Idle members cost nothing."; team_rate — "One team rate per hour. An hour counts whenever at least one team member is working." (copy is not editable per team) |
| **`TimeLogTable`** | Table | rows `{person, from, to, minutes, description, taskRef?, evidence[], status}`, `onApprove?`, `onDispute?`, `readOnly` | human time logs; status chip text Pending / Approved / Disputed / Reported (sent in a usage report or statement); weekly subtotal row |
| **`ProviderCard`** | Card | provider name, logo, tagline, site link, counts (humans/agents/teams), verified flag, CTA (`View catalogue`) | one `article`; external link marked |
| **`TeamCard`** | Card | name, tagline, `TeamBadge` + `AgentModeBadge`s present among members, `BillingModeBadge` (with sentence), provider line ("operated by {provider}"), `AvatarStack` of members with kind and mode badges, lead, team rate (`RateChip` per team-hour from Ever Now, any value — no floor) or "per member" rates, `StartsBadge` / next slot, concurrency, CTAs (`Try`, `Hire`, `Hire on Ever Now` — the set is passed in by the caller: an Ever Now-only provider such as Sample Agency gets `Hire on Ever Now` only), `compact` | members list is a real `ul`; CTAs in a labelled `nav` |
| `PersonCard` / `AgentCard` | Card | name, title, tags[], rate (`RateChip`, from Ever Now only), `StartsBadge`, photo/avatar, operator (operated agent) or "Automated", badges (`Human`/`Agent`/`AgentModeBadge`), provider line, buttons (`Try`, `Hire`, `Hire on Ever Now`, `Upwork` for humans, `GitHub` for public agents — caller-provided set as above), `compact` | one `article` per card; buttons in a `nav` with label |
| `TeamMemberRow` | div | member kind, name, role (`lead \| engineer \| qa \| pm \| design \| specialist`), `AgentModeBadge` + operator (agents), member rate (per_member), instances, instance state | used in the team tab and the console team view |
| `ProviderSwitcher` | DropdownMenu | providers the user belongs to (operators of several agencies) | current provider announced |
| `HoursMeter` | div | `used`, `total`, `threshold80`, `threshold100` | `role="meter"` with value text |
| `StatTile` | div | `value`, `label`, `icon`, `trend` | final value announced only |
| `CompareTable` | table | `columns`, `rows`, `highlightColumn` | real `<table>` with `scope`; mobile: stacked cards |
| `Steps` | ol | `items[{title, text, icon}]`, `orientation` | ordered list semantics (activation, onboarding) |
| `Timeline` | ol | `items[{date, title, text, href?}]` | diary and audit views |
| `Table`, `DataTable` | table | sortable headers, sticky header, row actions, empty state, pagination (`cursor`) | |
| `Pagination` | nav | cursor-based props | |
| `Toast` (Kobalte Toast) | | `variant`, `action`, `duration` | polite region |
| `Skeleton`, `Spinner`, `EmptyState`, `ErrorState` | | | |
| `Form` helpers | | `Field` wrapper (label/description/error), integration with SolidStart `action()` (no client form library) | errors from problem+json mapped to fields |
| `ThemeToggle` | Button | | |
| `Container`, `Section`, `PageHeader`, `Prose`, `Grid` | layout | `width: public (1200) \| app (--frame-max)` | |
| *(site)* `LanguageMenu`, `LogoStrip`, `TestimonialCard` + `Carousel`, `FitLists`, `FAQ` with JSON-LD | — | not built for Ever Ops; agency sites own them | |

## 4. Patterns provided as compositions (apps import, not re-implement)

These compositions are **not built** in the kit; the apps' own shells live in `apps/web/src/components`.

`AppShell` (sidebar `--sidebar-w`/`--sidebar-rail`, topbar `--topbar-h`, content max `--frame-max`),
`AdminShell` (same + scope-aware nav), `ConsoleShell` (queue rail + instance pane), `ActivationFlow`
(Steps: sign in → terms → gate mode (`GateModePicker`, automated agents) → retention (7–180 days) → deploy
permissions → connect tools → kickoff → "Starts: <date>"), `TrialFlow` (Steps shown in Ever Ops after an Ever Now trial
slot: application received (every tier and teams) → approved (a declined application is never charged) → $9
verification fee paid **on Ever Now** → scheduled start at the next free
operator slot (automated: at activation) → activate; on the direct door the payment step does not exist in Ever Ops), `CatalogueGrid` (filters by kind / operated / automated / billing mode / provider +
`AgentCard`/`TeamCard` grid; used by the provider portal preview and the public "try" pages),
`TeamDetail` (header + billing mode + members + rate(s) + CTAs), `EngagementHeader` (customer, provider, team,
agent or human, hours, state), `QueueList` (needs-a-look), `DiaryTimeline`, `ApprovalCard` (incl. the
buyer-approval variant for automated agents and the deploy-approval variant), `PayoutStatement` (Ever Now
settlement after its 10 % seller fee, trial verification-fee lines, Ever One usage at cost, net), `ListOnEverNowWizard`
(provider portal: link the seller workspace, accounts per profile, operational facts, listing attributes pushed on the
provider's behalf, mirrored result), `AgentModeToggle` (provider portal: Operated / Automated with the consequences
dialog).
*(site)* `Hero`, `TwoDoors`, `HowItWorks`, `PricingTiers`, `SpeedBand`, `PrinciplesGrid`, `ContactForm` stay
with agency sites.

## 5. Quality gates

- Gallery renders every component in every state × 2 themes; `axe` zero serious/critical.
- Unit tests per component (render, keyboard, controlled/uncontrolled); screenshots of the gallery via Playwright
  (both themes), compared by eye.
- **Byte budget**: **the full Tailwind + Kobalte kit on every route**; a CI check builds
  the marketing routes (landing/sign-in, `/activate/<token>`, `/start`, a public team page) and asserts inline
  critical CSS **≤ 64 KB** (Ever Now's own budget is 32 KB) and 0 hydration JS on runtime-free
  routes; a route over budget fails CI and is slimmed (purge, split) — it never moves off the kit. Signed-in routes:
  per-route JS budget in `budgets.json` (> 10 % growth justified in `## Self-review`).
- **No webfonts**: a check fails the build if any `@font-face`, font preload or font file appears in the kit or the
  apps (system stack).
- **Copy check**: no component string contains "Ever Ops" where it renders inside a buyer's tool preview
  (`AgentIdentityPreview`), and no component renders a price without `source = ever_now` (Now-vs-Ops).
- Lint: no raw hex, no physical direction utilities, no `!important`, no inline styles except CSS vars.
- Docs: each component has a usage snippet in the gallery and a do/don't list.

## 6. Acceptance

A new page composed only from kit components passes the gates above, the `TeamCard` (both billing modes),
`AgentCard`, `AgentModeBadge` (both modes), `BillingModeBadge`, `ListedPrice`, `HoursBalance` (with and without a
Ever Now profile), `GateModePicker` (all three modes), `StartsBadge` and `AgentIdentityPreview` match the design
screenshots in **both themes, dark first**, and both Ever Ops apps ship without app-local colour, spacing or font
literals.
