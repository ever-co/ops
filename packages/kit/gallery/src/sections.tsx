// SPDX-License-Identifier: Apache-2.0
// Every kit component in every state (ui-kit-spec §5): one section per component family, each with a
// usage snippet and a do / don't list. The index renders them all; /c/<slug> renders one.
import {
  AgentBadge,
  AgentCard,
  AgentModeBadge,
  AutomatedBadge,
  Avatar,
  AvatarStack,
  Badge,
  BillingModeBadge,
  Button,
  ButtonLink,
  Card,
  Field,
  Grid,
  HoursBalance,
  HoursMeter,
  HumanBadge,
  IconButton,
  INSTANCE_STATE_LABEL,
  type InstanceStateName,
  ListedPrice,
  Logo,
  OperatedBadge,
  PageHeader,
  PersonCard,
  ProviderBadge,
  ProviderCard,
  RateChip,
  Section,
  Spinner,
  StartsBadge,
  StateDot,
  TeamBadge,
  TeamCard,
  TeamMemberRow,
  ThemeToggle,
} from "@ever-ops/ui";
import { AUTO_POD, JIGSAW_SQUAD, mirrored, NIGHT_SHIFT } from "@ever-ops/ui/testing";
import type { JSX } from "solid-js";
import { For } from "solid-js";
import { DATA_SECTIONS } from "./sections-data.tsx";
import { FORM_SECTIONS } from "./sections-forms.tsx";

export interface GallerySection {
  slug: string;
  title: string;
  summary: string;
  usage: string;
  dos: string[];
  donts: string[];
  Demo: () => JSX.Element;
}

const SAMPLE_AGENCY = { name: "Sample Agency", website: "https://sample-agency.example.com", verified: true };
const HIRE_JIGSAW_SQUAD = [
  {
    label: "Hire on Ever Now",
    href: "https://now.ever.co/@jigsaw-squad",
    external: true,
    variant: "primary" as const,
  },
];

/** A labelled specimen inside a section. */
function Specimen(props: { label: string; children: JSX.Element; wide?: boolean }) {
  return (
    <figure class="m-0 flex flex-col gap-2">
      <figcaption class="text-xs font-medium tracking-wide text-muted uppercase">{props.label}</figcaption>
      <div class="flex flex-wrap items-start gap-3">{props.children}</div>
    </figure>
  );
}

const SWATCHES: Array<[string, string]> = [
  ["bg", "bg-bg"],
  ["surface", "bg-surface"],
  ["surface-2", "bg-surface-2"],
  ["fg", "bg-fg"],
  ["muted", "bg-muted"],
  ["accent", "bg-accent"],
  ["signal", "bg-signal"],
  ["link", "bg-link"],
  ["ok", "bg-ok"],
  ["warn-fg", "bg-warn-fg"],
  ["danger-fg", "bg-danger-fg"],
  ["kind-human", "bg-kind-human"],
  ["kind-agent", "bg-kind-agent"],
  ["kind-team", "bg-kind-team"],
  ["badge-operated", "bg-badge-operated"],
  ["badge-automated", "bg-badge-automated"],
  ["gate-buyer", "bg-gate-buyer"],
  ["gate-provider", "bg-gate-provider"],
  ["gate-none", "bg-gate-none"],
];

export const SECTIONS: GallerySection[] = [
  {
    slug: "tokens",
    title: "Tokens",
    summary:
      "The Ever Now design system's colours (dark by default, light by the toggle), the system font stack and the Ever Ops kind, badge, state and gate tokens. Text tokens pass 4.5:1 in both themes (tested).",
    usage: `@import "@ever-ops/tokens/tokens.css";\n@import "@ever-ops/tokens/tailwind.css";\n<p class="text-muted bg-surface">…</p>`,
    dos: ["Use token utilities (bg-surface, text-kind-agent).", "Check both themes."],
    donts: ["No raw hex outside tokens.css.", "Never read prefers-color-scheme: an absent choice is dark."],
    Demo: () => (
      <ul class="m-0 grid list-none grid-cols-[repeat(auto-fill,minmax(9rem,1fr))] gap-3 p-0">
        <For each={SWATCHES}>
          {([name, cls]) => (
            <li class="flex items-center gap-2 text-sm">
              <span
                aria-hidden="true"
                class={`size-8 shrink-0 rounded-md border border-line-strong ${cls}`}
              />
              <code class="font-mono text-xs">--{name}</code>
            </li>
          )}
        </For>
      </ul>
    ),
  },
  {
    slug: "badges",
    title: "Badges",
    summary:
      "Human · Agent · Team · Operated · Automated. The Operated mark is the small label Ops with the word Operated; its spoken description and tooltip depend on the surface. Colour is never the only signal.",
    usage: `<AgentModeBadge mode="operated" />\n<AgentModeBadge mode="automated" />\n<OperatedBadge surface="provider_site" />\n<TeamBadge count={4} />\n<ProviderBadge name="Sample Agency" verified />`,
    dos: [
      'Pass surface="provider_site" on agency sites (no Ever Ops wording).',
      "Keep the word Operated visible next to the Ops label.",
    ],
    donts: [
      "Never show the Ops label alone or rely on colour.",
      'Never brand anything "Managed Agents".',
      "Never render the Operated badge inside a buyer's tool.",
    ],
    Demo: () => (
      <div class="flex flex-col gap-4">
        <Specimen label="Kinds">
          <HumanBadge />
          <AgentBadge />
          <TeamBadge />
          <TeamBadge count={4} />
        </Specimen>
        <Specimen label="Operated (the Ops label) per surface · Automated">
          <OperatedBadge />
          <OperatedBadge surface="ever_now" />
          <OperatedBadge surface="provider_site" />
          <AutomatedBadge />
          <AgentModeBadge mode="operated" size="md" />
          <AgentModeBadge mode="automated" size="md" />
        </Specimen>
        <Specimen label="Provider">
          <ProviderBadge name="Sample Agency" verified />
          <ProviderBadge name="Demo Agency" website="https://example.com" />
        </Specimen>
        <Specimen label="Status">
          <Badge>Neutral</Badge>
          <Badge variant="success">Approved</Badge>
          <Badge variant="warning">Pending</Badge>
          <Badge variant="danger">Disputed</Badge>
          <Badge variant="info">Reported</Badge>
        </Specimen>
      </div>
    ),
  },
  {
    slug: "billing-mode",
    title: "Billing mode",
    summary:
      '"Billed per member" / "Billed as a team" with the fixed one-sentence explanation under the rate on every surface. The copy is not editable per team.',
    usage: `<BillingModeBadge mode="per_member" />\n<BillingModeBadge mode="team_rate" explain={false} />`,
    dos: ["Show the sentence wherever a team rate is shown."],
    donts: ["Never paraphrase the sentence.", "Never let a team edit it."],
    Demo: () => (
      <div class="grid gap-4 sm:grid-cols-2">
        <Specimen label="Per member">
          <BillingModeBadge mode="per_member" />
        </Specimen>
        <Specimen label="As a team">
          <BillingModeBadge mode="team_rate" />
        </Specimen>
        <Specimen label="Compact (sentence as tooltip, still spoken)">
          <BillingModeBadge mode="per_member" explain={false} />
          <BillingModeBadge mode="team_rate" explain={false} />
        </Specimen>
      </div>
    ),
  },
  {
    slug: "starts",
    title: "Starts badge",
    summary:
      "Operated agents and teams start at the next free operator slot, in the organization's time zone; automated agents start in minutes.",
    usage: `<StartsBadge kind="operated" startsAt={slot} timeZone="Europe/Sofia" />\n<StartsBadge kind="automated" />`,
    dos: ["Pass the organization's time zone."],
    donts: ["Never promise an instant start for an operated agent."],
    Demo: () => (
      <Specimen label="Operated · Automated">
        <StartsBadge kind="operated" startsAt="2026-11-10T08:00:00Z" timeZone="Europe/Sofia" />
        <StartsBadge kind="automated" />
      </Specimen>
    ),
  },
  {
    slug: "states",
    title: "Instance states",
    summary: "A dot with the state's word beside it — colour is never the only signal.",
    usage: `<StateDot state="working" />\n<StateDot state="paused" label="Paused by Sample Agency" />`,
    dos: ['Use the label prop for the reason ("Suspended — out of hours").'],
    donts: ["Never show the dot without text."],
    Demo: () => (
      <ul class="m-0 flex list-none flex-wrap gap-4 p-0">
        <For each={Object.keys(INSTANCE_STATE_LABEL) as InstanceStateName[]}>
          {(s) => (
            <li>
              <StateDot state={s} />
            </li>
          )}
        </For>
      </ul>
    ),
  },
  {
    slug: "prices",
    title: "Prices (mirrored from Ever Now)",
    summary:
      'Ever Ops has no commerce: a price renders only when it was read from Ever Now (source ever_now + read time). RateChip shows the read time as tooltip and spoken text; ListedPrice labels it "on Ever Now" and links the profile. No subtotal, fee, tax or total.',
    usage: `<RateChip price={{ amountMinor: 2900, currency: "USD", unit: "operated_agent_hour", source: "ever_now", readAt }} />\n<ListedPrice price={…} billingMode="team_rate" profileUrl="https://now.ever.co/@jigsaw-squad" />`,
    dos: ["Pass the mirror row of ever_now_listing_current as is."],
    donts: ["Never type a price into Ever Ops.", "Never compute totals or fees — checkout is Ever Now's."],
    Demo: () => (
      <div class="flex flex-col gap-4">
        <Specimen label="Units">
          <RateChip price={mirrored(39, "operated_agent_hour")} />
          <RateChip price={mirrored(29, "agent_hour")} />
          <RateChip price={mirrored(85, "team_hour")} />
          <RateChip price={mirrored(49, "hour")} />
        </Specimen>
        <Specimen label="Listed price">
          <Card padding="md" class="w-full max-w-sm">
            <ListedPrice
              price={mirrored(85, "team_hour")}
              billingMode="team_rate"
              blockDiscounts={[
                { minHours: 40, percentOff: 5 },
                { minHours: 160, percentOff: 10 },
              ]}
              profileUrl="https://now.ever.co/@jigsaw-squad"
            />
          </Card>
        </Specimen>
        <Specimen label="Not from Ever Now (no read time): renders nothing">
          <div class="rounded-md border border-dashed border-line-strong px-3 py-2 text-sm text-muted">
            [<RateChip price={{ ...mirrored(29, "hour"), readAt: "" }} />] — empty by design
          </div>
        </Specimen>
      </div>
    ),
  },
  {
    slug: "hours",
    title: "Hours",
    summary:
      "HoursMeter (role meter, value as text, 80 % tick) and HoursBalance. Buying more is a plain link to Ever Now; a direct engagement shows hours only.",
    usage: `<HoursBalance used={300} bought={600} profileUrl="https://now.ever.co/@eider-dune" />\n<HoursBalance used={300} bought={600} />`,
    dos: ["Pass profileUrl only when the engagement has an Ever Now profile."],
    donts: ["Never render a checkout or a buy button that posts to Ever Ops."],
    Demo: () => (
      <div class="flex flex-col gap-4">
        <Specimen label="Meter at 30 %, 85 %, 100 %">
          <div class="flex w-full max-w-sm flex-col gap-3">
            <HoursMeter used={180} total={600} label="Hours used, Eider Dune" />
            <HoursMeter used={510} total={600} label="Hours used, Jigsaw Squad" />
            <HoursMeter used={600} total={600} label="Hours used, Quill Mara" />
          </div>
        </Specimen>
        <Grid min="18rem">
          <Card padding="md">
            <HoursBalance
              used={300}
              bought={600}
              profileUrl="https://now.ever.co/@eider-dune"
              startsAt="2026-11-10T08:00:00Z"
            />
          </Card>
          <Card padding="md">
            <HoursBalance used={540} bought={600} profileUrl="https://now.ever.co/@jigsaw-squad" />
          </Card>
          <Card padding="md">
            <HoursBalance used={300} bought={600} />
          </Card>
        </Grid>
      </div>
    ),
  },
  {
    slug: "team-card",
    title: "TeamCard",
    summary:
      'A team as one thing: Team badge + the Operated / Automated badges present among its agents, the billing-mode badge with its sentence, "operated by" the provider, members as a real list, lead (or the accountable admin of an all-automated team), rate(s) from Ever Now only, next start, concurrency, and the caller\'s actions (Sample Agency: "Hire on Ever Now" only).',
    usage: `<TeamCard name="Jigsaw Squad" billingMode="team_rate" teamRate={mirror} members={members}\n  provider={{ name: "Sample Agency" }} actions={[{ label: "Hire on Ever Now", href, external: true }]} />`,
    dos: ["Pass the CTA set that fits the provider's channel.", "Use headingLevel to fit the page outline."],
    donts: [
      "Never pass a team rate that did not come from the mirror.",
      "Never add a buy action that stays in Ever Ops.",
    ],
    Demo: () => (
      <Grid min="22rem" list>
        <li>
          <TeamCard
            name="Jigsaw Squad"
            tagline="A senior TypeScript pod: one lead, two engineers, one QA"
            billingMode="team_rate"
            teamRate={mirrored(85, "team_hour")}
            members={JIGSAW_SQUAD}
            provider={SAMPLE_AGENCY}
            startsAt="2026-11-10T08:00:00Z"
            actions={HIRE_JIGSAW_SQUAD}
          />
        </li>
        <li>
          <TeamCard
            name="Jigsaw Squad (per member)"
            tagline="The same team, billed per member"
            billingMode="per_member"
            members={JIGSAW_SQUAD}
            provider={SAMPLE_AGENCY}
            startsAt="2026-11-10T08:00:00Z"
            actions={HIRE_JIGSAW_SQUAD}
          />
        </li>
        <li>
          <TeamCard
            name="Night Shift"
            tagline="Mixed: a human lead, an operated agent, an automated agent"
            billingMode="per_member"
            members={NIGHT_SHIFT}
            provider={{ name: "Demo Agency" }}
            startsAt="2026-11-11T07:00:00Z"
            concurrency={2}
            actions={[
              { label: "Try", href: "#try" },
              { label: "Hire", href: "#hire", variant: "primary" },
            ]}
          />
        </li>
        <li>
          <TeamCard
            name="Auto Pod"
            tagline="All automated: the provider's admin is accountable"
            billingMode="team_rate"
            teamRate={mirrored(39, "team_hour")}
            members={AUTO_POD}
            provider={{ name: "Demo Agency" }}
            accountable="Sam R."
            compact
          />
        </li>
      </Grid>
    ),
  },
  {
    slug: "agent-card",
    title: "AgentCard",
    summary:
      "An agent: Agent + Operated (the Ops label) or Automated, the operator of an operated agent, provider, skills, the rate per operated agent-hour (from Ever Now), Starts badge and actions.",
    usage: `<AgentCard name="Eider Dune" title="Virtual Senior Engineer" mode="operated" operatorName="Rhea S."\n  rate={mirror} startsAt={slot} actions={[…]} />`,
    dos: ["Show the operator for operated agents."],
    donts: ["Never show an automated agent with an operator line."],
    Demo: () => (
      <Grid min="18rem" list>
        <li>
          <AgentCard
            name="Eider Dune"
            title="Virtual Senior Engineer"
            mode="operated"
            operatorName="Rhea S."
            provider={SAMPLE_AGENCY}
            tags={["TypeScript", "SolidJS", "Rust"]}
            rate={mirrored(39, "operated_agent_hour")}
            startsAt="2026-11-10T08:00:00Z"
            actions={[
              {
                label: "Hire on Ever Now",
                href: "https://now.ever.co/@eider-dune",
                external: true,
                variant: "primary",
              },
            ]}
          />
        </li>
        <li>
          <AgentCard
            name="Quill Mara"
            title="Virtual QA Engineer"
            mode="automated"
            provider={{ name: "Demo Agency" }}
            tags={["Playwright", "axe"]}
            rate={mirrored(19, "agent_hour")}
            actions={[
              { label: "Try", href: "#try" },
              { label: "GitHub", href: "https://github.com/ever-works", external: true },
            ]}
          />
        </li>
        <li>
          <AgentCard
            name="Lantern Quail"
            title="Virtual Senior Engineer"
            mode="operated"
            operatorName="Rhea S."
            compact
          />
        </li>
      </Grid>
    ),
  },
  {
    slug: "person-card",
    title: "PersonCard / HumanCard",
    summary:
      'A human engineer: Human badge, title, hourly rate from Ever Now, next slot; humans keep "Hire Us on Upwork" and get "Hire on Ever Now".',
    usage: `<PersonCard name="Rhea S." title="Lead Engineer" rate={mirror} actions={[upwork, everNow]} />`,
    dos: ["Pass both Upwork and Ever Now actions for Sample Agency's humans."],
    donts: ["Never show a rate typed into Ever Ops."],
    Demo: () => (
      <Grid min="18rem" list>
        <li>
          <PersonCard
            name="Rhea S."
            title="Lead Engineer"
            provider={SAMPLE_AGENCY}
            tags={["Architecture", "TypeScript"]}
            rate={mirrored(49, "hour")}
            startsAt="2026-11-12T09:00:00Z"
            actions={[
              { label: "Hire Us on Upwork", href: "https://www.upwork.com/", external: true },
              {
                label: "Hire on Ever Now",
                href: "https://now.ever.co/@agency-lead",
                external: true,
                variant: "primary",
              },
            ]}
          />
        </li>
      </Grid>
    ),
  },
  {
    slug: "provider-card",
    title: "ProviderCard",
    summary: "An agency: logo, name, tagline, site (external), counts, verified flag, catalogue link.",
    usage: `<ProviderCard name="Sample Agency" website="https://sample-agency.example.com" verified counts={{ humans: 8, agents: 25, teams: 4 }} catalogueHref="…" />`,
    dos: ["Mark the external site link."],
    donts: ["Never show prices on a provider card."],
    Demo: () => (
      <Grid min="18rem" list>
        <li>
          <ProviderCard
            name="Sample Agency"
            tagline="Operated agents, teams and engineers"
            website="https://sample-agency.example.com"
            verified
            counts={{ humans: 8, agents: 25, teams: 4 }}
            catalogueHref="#catalogue"
          />
        </li>
      </Grid>
    ),
  },
  {
    slug: "team-member-row",
    title: "TeamMemberRow",
    summary:
      "One team member: kind and mode badges, operator, role, own rate (billed per member), instances and state.",
    usage: `<ul><For each={members}>{(m) => <TeamMemberRow member={m} showRate />}</For></ul>`,
    dos: ["Render inside a list (ul)."],
    donts: ["Never show member rates when the team is billed as a team."],
    Demo: () => (
      <Card padding="md" class="max-w-xl">
        <ul class="m-0 flex list-none flex-col gap-3 p-0" aria-label="Night Shift: members">
          <For each={NIGHT_SHIFT}>{(m) => <TeamMemberRow member={m} showRate />}</For>
        </ul>
      </Card>
    ),
  },
  {
    slug: "avatars",
    title: "Avatars",
    summary:
      'Photo or robot avatar with initials fallback and a ring by kind; team avatars are rounded squares; the stack is a list with "+N".',
    usage: `<Avatar name="Rhea S." kind="human" src={photo} size={48} />\n<AvatarStack members={members} max={3} />`,
    dos: ["Use decorative when the name is visible beside the avatar."],
    donts: ["Never use an avatar as the only label of a person."],
    Demo: () => (
      <div class="flex flex-col gap-4">
        <Specimen label="Sizes and kinds">
          <Avatar name="Rhea S." kind="human" size={32} />
          <Avatar name="Eider Dune" kind="agent" size={48} />
          <Avatar name="Jigsaw Squad" kind="team" size={64} />
          <Avatar name="Quill Mara" kind="agent" size={96} />
        </Specimen>
        <Specimen label="Stack">
          <AvatarStack
            members={[...JIGSAW_SQUAD, ...NIGHT_SHIFT].map((m) => ({ name: m.name, kind: m.kind }))}
            max={5}
          />
        </Specimen>
      </div>
    ),
  },
  {
    slug: "buttons",
    title: "Buttons",
    summary:
      "Primary is monochrome ink — money actions never use the signal colour. Links that navigate stay links (ButtonLink); icon-only buttons require a label.",
    usage: `<Button>Approve</Button>\n<Button variant="secondary" loading>Saving</Button>\n<IconButton label="Close" icon={<X />} />\n<ButtonLink href="…" external>Hire on Ever Now</ButtonLink>`,
    dos: ["One primary button per view.", "Destructive buttons inside dialogs."],
    donts: ["Never use the signal red for a money action.", "Never use a button to navigate."],
    Demo: () => (
      <div class="flex flex-col gap-4">
        <Specimen label="Variants">
          <Button>Primary</Button>
          <Button variant="secondary">Secondary</Button>
          <Button variant="ghost">Ghost</Button>
          <Button variant="danger">Danger</Button>
          <Button variant="link">Link</Button>
        </Specimen>
        <Specimen label="Sizes and states">
          <Button size="sm">Small</Button>
          <Button size="lg">Large</Button>
          <Button loading>Saving</Button>
          <Button disabled>Disabled</Button>
          <IconButton
            label="Close"
            variant="secondary"
            icon={
              <svg aria-hidden="true" viewBox="0 0 24 24" class="size-4 fill-none stroke-current stroke-2">
                <path d="M18 6 6 18M6 6l12 12" />
              </svg>
            }
          />
        </Specimen>
        <Specimen label="Links">
          <ButtonLink href="https://now.ever.co/@jigsaw-squad" external variant="primary">
            Hire on Ever Now
          </ButtonLink>
          <ButtonLink href="#catalogue">View catalogue</ButtonLink>
        </Specimen>
        <Specimen label="Spinner">
          <Spinner />
        </Specimen>
        <Specimen label="Logo">
          <Logo />
        </Specimen>
      </div>
    ),
  },
  {
    slug: "layout",
    title: "Layout and fields",
    summary:
      "PageHeader (the H1), Section (labelled by its heading), Card, Grid (one column at 375 px), Field.",
    usage: `<PageHeader title="Engagements" actions={<Button>New</Button>} />\n<Section id="teams" title="Teams"><Grid list>…</Grid></Section>`,
    dos: ["One H1 per page (PageHeader).", "Let Grid wrap: no fixed widths."],
    donts: ["Never use physical directions (ml-, pr-, left-): logical only."],
    Demo: () => (
      <div class="flex flex-col gap-4">
        <Card padding="md">
          <PageHeader
            title="Engagements"
            description="Every agent, team and human engagement of your organization."
            actions={<Button size="sm">New engagement</Button>}
            class="[&_h1]:text-xl"
          />
        </Card>
        <Card padding="md" class="max-w-sm">
          <form class="flex flex-col gap-3" onSubmit={(e) => e.preventDefault()}>
            <Field label="Work e-mail" name="email" type="email" autocomplete="email" />
            <Button type="submit">Send me a sign-in link</Button>
          </form>
        </Card>
      </div>
    ),
  },
  {
    slug: "theme",
    title: "Theme toggle",
    summary:
      "Dark is the default — an absent choice is dark and the OS setting is never read. Light only by this toggle: a plain form POST without JavaScript, instant with it; stored per user.",
    usage: `<ThemeToggle theme={themeFromCookie} labels={{ toLight: t("theme.toLight"), toDark: t("theme.toDark") }} />`,
    dos: ["Render it in every app's header."],
    donts: ["Never follow prefers-color-scheme."],
    Demo: () => <ThemeToggle />,
  },
];

SECTIONS.push(...FORM_SECTIONS, ...DATA_SECTIONS);

export function sectionBySlug(slug: string): GallerySection | undefined {
  return SECTIONS.find((s) => s.slug === slug);
}

/** One section with its docs (usage snippet, do / don't). */
export function SectionView(props: { section: GallerySection; level?: 2 | 3 }) {
  const s = () => props.section;
  return (
    <Section id={s().slug} title={s().title} description={s().summary} headingLevel={props.level ?? 2}>
      <Card padding="md" class="bg-bg">
        {s().Demo()}
      </Card>
      <details class="rounded-md border border-line px-3 py-2 text-sm">
        <summary class="focus-ring cursor-pointer rounded-sm font-medium">Usage, do and don't</summary>
        {/* Wrapped, never scrolled: no scroll region that a keyboard could not reach. */}
        <pre class="my-3 rounded-md bg-surface-2 p-3 font-mono text-xs break-words whitespace-pre-wrap">
          <code>{s().usage}</code>
        </pre>
        <div class="grid gap-3 sm:grid-cols-2">
          <div>
            <p class="m-0 mb-1 font-medium text-ok">Do</p>
            <ul class="m-0 flex flex-col gap-1 ps-5">
              <For each={s().dos}>{(d) => <li>{d}</li>}</For>
            </ul>
          </div>
          <div>
            <p class="m-0 mb-1 font-medium text-danger-fg">Don't</p>
            <ul class="m-0 flex flex-col gap-1 ps-5">
              <For each={s().donts}>{(d) => <li>{d}</li>}</For>
            </ul>
          </div>
        </div>
      </details>
    </Section>
  );
}
