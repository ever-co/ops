// SPDX-License-Identifier: Apache-2.0
import { For, Show } from "solid-js";
import { cn } from "../lib/cn.ts";
import {
  type AgentMode,
  type BadgeSurface,
  type BillingMode,
  type InstanceStateName,
  OPENS_EXTERNAL,
  TEAM_ROLE_LABEL,
  type TeamRole,
} from "../lib/copy.ts";
import { isMirroredPrice, type MirroredPrice } from "../lib/price.ts";
import { Avatar, AvatarStack } from "./avatar.tsx";
import {
  AgentBadge,
  AgentModeBadge,
  BillingModeBadge,
  HumanBadge,
  ProviderBadge,
  StartsBadge,
  TeamBadge,
} from "./badge.tsx";
import { ButtonLink, type ButtonVariant } from "./button.tsx";
import { Card } from "./card.tsx";
import { Heading, type HeadingLevel } from "./layout.tsx";
import { RateChip } from "./price.tsx";
import { StateDot } from "./state.tsx";

/**
 * A card's call to action. The set is passed in by the caller (ui-kit-spec §3): an Ever Now-only
 * provider such as Sample Agency gets "Hire on Ever Now" only; humans may add "Hire Us on Upwork";
 *public agents "GitHub". The kit never invents a purchase action.
 */
export interface CardAction {
  label: string;
  href: string;
  variant?: ButtonVariant;
  /** Another site (Ever Now, Upwork, GitHub): `rel="noopener noreferrer"` and a spoken hint. */
  external?: boolean;
}

export interface ProviderRef {
  name: string;
  /** The provider's own site. */
  website?: string;
  verified?: boolean;
  logoSrc?: string;
}

function CardActions(props: { name: string; actions?: CardAction[] }) {
  return (
    <Show when={(props.actions?.length ?? 0) > 0}>
      <nav aria-label={`${props.name}: actions`} class="mt-auto flex flex-wrap gap-2 pt-1">
        <For each={props.actions}>
          {(a) => (
            <ButtonLink
              href={a.href}
              variant={a.variant ?? "secondary"}
              size="sm"
              external={a.external}
              externalHint={OPENS_EXTERNAL}
            >
              {a.label}
            </ButtonLink>
          )}
        </For>
      </nav>
    </Show>
  );
}

function Tags(props: { tags?: string[] }) {
  return (
    <Show when={(props.tags?.length ?? 0) > 0}>
      <ul class="m-0 flex list-none flex-wrap gap-1.5 p-0" aria-label="Skills">
        <For each={props.tags}>
          {(t) => <li class="rounded-sm bg-surface-2 px-1.5 py-0.5 text-xs text-muted">{t}</li>}
        </For>
      </ul>
    </Show>
  );
}

interface ProfileCardBase {
  name: string;
  /** "Virtual Senior Engineer", "Lead Engineer", … */
  title: string;
  tags?: string[];
  /** Rate read from Ever Now (RateChip) — nothing renders without `source = ever_now` + `readAt`. */
  rate?: MirroredPrice | null;
  /** Next free slot (operated agents, humans); automated agents start in minutes. */
  startsAt?: string | Date;
  timeZone?: string;
  avatarSrc?: string;
  provider?: ProviderRef;
  actions?: CardAction[];
  /** One-line layout for dense lists. */
  compact?: boolean;
  headingLevel?: HeadingLevel;
  /** Where the card renders (decides the Operated mark's wording). */
  surface?: BadgeSurface;
  /** Makes the name a link (profile page). */
  href?: string;
  class?: string;
}

export interface AgentCardProps extends ProfileCardBase {
  mode: AgentMode;
  /** The human operator of an operated agent ("Operator: …"). */
  operatorName?: string;
}

export interface PersonCardProps extends ProfileCardBase {}

function CardName(props: { name: string; href?: string; level: HeadingLevel; compact?: boolean }) {
  return (
    <Heading
      level={props.level}
      class={cn("m-0 font-semibold text-fg", props.compact ? "text-base" : "text-lg")}
    >
      <Show when={props.href} fallback={props.name}>
        {(href) => (
          <a href={href()} class="focus-ring rounded-sm text-fg no-underline hover:underline">
            {props.name}
          </a>
        )}
      </Show>
    </Heading>
  );
}

/** An agent: badges Agent + Operated / Automated, operator line, provider, mirrored rate, start, actions. */
export function AgentCard(props: AgentCardProps) {
  return (
    <Card
      as="article"
      padding={props.compact ? "sm" : "md"}
      class={cn("h-full", props.class)}
      data-card="agent"
      data-mode={props.mode}
    >
      <div class="flex items-start gap-3">
        <Avatar
          name={props.name}
          kind="agent"
          src={props.avatarSrc}
          size={props.compact ? 32 : 48}
          decorative
        />
        <div class="flex min-w-0 flex-col gap-1">
          <CardName
            name={props.name}
            href={props.href}
            level={props.headingLevel ?? 3}
            compact={props.compact}
          />
          <p class="m-0 text-sm text-muted">{props.title}</p>
        </div>
      </div>
      <div class="flex flex-wrap items-center gap-1.5">
        <AgentBadge />
        <AgentModeBadge mode={props.mode} surface={props.surface} />
        <Show when={props.provider}>
          {(p) => <ProviderBadge name={p().name} website={p().website} verified={p().verified} />}
        </Show>
      </div>
      <Show when={!props.compact}>
        <p class="m-0 text-sm text-muted">
          <Show
            when={props.mode === "operated"}
            fallback="No operator: runs on its own under the provider's responsibility."
          >
            <Show when={props.operatorName} fallback="Operated by a human operator.">
              Operator: <span class="text-fg">{props.operatorName}</span>
            </Show>
          </Show>
        </p>
        <Tags tags={props.tags} />
      </Show>
      <div class="flex flex-wrap items-center gap-x-3 gap-y-2">
        <RateChip price={props.rate} />
        <Show when={props.mode === "automated" || props.startsAt}>
          <StartsBadge kind={props.mode} startsAt={props.startsAt} timeZone={props.timeZone} />
        </Show>
      </div>
      <CardActions name={props.name} actions={props.actions} />
    </Card>
  );
}

/** A human: badge Human, title, provider, mirrored hourly rate, next slot, actions (Upwork + Ever Now). */
export function PersonCard(props: PersonCardProps) {
  return (
    <Card
      as="article"
      padding={props.compact ? "sm" : "md"}
      class={cn("h-full", props.class)}
      data-card="human"
    >
      <div class="flex items-start gap-3">
        <Avatar
          name={props.name}
          kind="human"
          src={props.avatarSrc}
          size={props.compact ? 32 : 48}
          decorative
        />
        <div class="flex min-w-0 flex-col gap-1">
          <CardName
            name={props.name}
            href={props.href}
            level={props.headingLevel ?? 3}
            compact={props.compact}
          />
          <p class="m-0 text-sm text-muted">{props.title}</p>
        </div>
      </div>
      <div class="flex flex-wrap items-center gap-1.5">
        <HumanBadge />
        <Show when={props.provider}>
          {(p) => (
            <ProviderBadge name={p().name} prefix="with" website={p().website} verified={p().verified} />
          )}
        </Show>
      </div>
      <Show when={!props.compact}>
        <Tags tags={props.tags} />
      </Show>
      <div class="flex flex-wrap items-center gap-x-3 gap-y-2">
        <RateChip price={props.rate} />
        <Show when={props.startsAt}>
          <StartsBadge kind="operated" startsAt={props.startsAt} timeZone={props.timeZone} />
        </Show>
      </div>
      <CardActions name={props.name} actions={props.actions} />
    </Card>
  );
}

/** The spec's `PersonCard` under the name the backlog uses for humans. */
export const HumanCard = PersonCard;

export interface TeamMember {
  name: string;
  kind: "human" | "agent";
  role: TeamRole;
  /** Agents: Operated or Automated (a per-agent property). */
  mode?: AgentMode;
  /** Operated agents: who drives it. */
  operatorName?: string;
  /** The member's own rate (used when the team is billed per member), mirrored from Ever Now. */
  rate?: MirroredPrice | null;
  avatarSrc?: string;
  /** Agent instances this member runs on the engagement. */
  instances?: number;
  /** Current instance state (team tab, console team view). */
  state?: InstanceStateName;
}

export interface TeamMemberRowProps {
  member: TeamMember;
  /** Show the member's own rate (teams billed per member). */
  showRate?: boolean;
  surface?: BadgeSurface;
  /** `li` inside a member list (default) or `div`. */
  as?: "li" | "div";
  class?: string;
}

/** One member of a team: avatar, name, role, kind and mode badges, operator, rate, instances, state. */
export function TeamMemberRow(props: TeamMemberRowProps) {
  const m = () => props.member;
  const meta = () =>
    (props.showRate && isMirroredPrice(m().rate)) || m().instances !== undefined || m().state;
  const body = () => (
    <>
      <Avatar name={m().name} kind={m().kind} src={m().avatarSrc} size={32} decorative />
      <div class="flex min-w-0 flex-1 flex-col gap-1">
        <div class="flex flex-wrap items-baseline gap-x-2">
          <span class="font-medium text-fg">{m().name}</span>{" "}
          <span class="text-xs text-muted">{TEAM_ROLE_LABEL[m().role]}</span>
        </div>
        <div class="flex flex-wrap items-center gap-1.5">
          <Show when={m().kind === "agent"} fallback={<HumanBadge />}>
            <AgentBadge />
            <AgentModeBadge mode={m().mode ?? "operated"} surface={props.surface} />
          </Show>
        </div>
        <Show when={m().kind === "agent" && (m().mode ?? "operated") === "operated" && m().operatorName}>
          <span class="text-xs text-muted">
            operated by <span class="text-fg">{m().operatorName}</span>
          </span>
        </Show>
        <Show when={meta()}>
          <div class="flex flex-wrap items-center gap-x-3 gap-y-1">
            <Show when={props.showRate}>
              <RateChip price={m().rate} />
            </Show>
            <Show when={m().instances !== undefined}>
              <span class="nums text-xs text-muted">
                {m().instances} {m().instances === 1 ? "instance" : "instances"}
              </span>
            </Show>
            <Show when={m().state}>{(st) => <StateDot state={st()} />}</Show>
          </div>
        </Show>
      </div>
    </>
  );
  return (
    <Show
      when={(props.as ?? "li") === "li"}
      fallback={<div class={cn("flex items-start gap-3", props.class)}>{body()}</div>}
    >
      <li class={cn("flex items-start gap-3", props.class)}>{body()}</li>
    </Show>
  );
}

export interface TeamCardProps {
  name: string;
  tagline?: string;
  /** An Ever Now listing attribute mirrored into Ever Ops. */
  billingMode: BillingMode;
  /** The team rate per team-hour (billed as a team), mirrored from Ever Now — any value, no floor. */
  teamRate?: MirroredPrice | null;
  members: TeamMember[];
  provider: ProviderRef;
  /**
   * Who answers for an all-automated team: "Accountable: <name>, <provider>". Teams with a
   * human member show their lead instead.
   */
  accountable?: string;
  startsAt?: string | Date;
  timeZone?: string;
  /** Concurrent engagements (default 1). */
  concurrency?: number;
  actions?: CardAction[];
  /** Avatar stack only, no member list. */
  compact?: boolean;
  headingLevel?: HeadingLevel;
  surface?: BadgeSurface;
  href?: string;
  class?: string;
}

/**
 * A team: Team badge (+ the Operated / Automated badges present among its agents), the billing-mode
 * badge with its fixed sentence, "operated by <provider>", members (a real list) with kind and mode
 * badges, lead or accountable person, the team rate or per-member rates (mirrored from Ever Now
 * only), next start, concurrency and the caller's actions.
 */
export function TeamCard(props: TeamCardProps) {
  const modes = () => {
    const set = new Set<AgentMode>();
    for (const m of props.members) if (m.kind === "agent") set.add(m.mode ?? "operated");
    return (["operated", "automated"] as const).filter((x) => set.has(x));
  };
  const lead = () => props.members.find((m) => m.role === "lead" && m.kind === "human");
  const startKind = (): AgentMode =>
    props.members.some((m) => m.kind === "human" || (m.mode ?? "operated") === "operated")
      ? "operated"
      : "automated";
  const concurrency = () => props.concurrency ?? 1;
  const perMember = () => props.billingMode === "per_member";
  return (
    <Card
      as="article"
      padding={props.compact ? "sm" : "md"}
      class={cn("h-full", props.class)}
      data-card="team"
      data-billing={props.billingMode}
    >
      <div class="flex items-start gap-3">
        <Avatar name={props.name} kind="team" size={props.compact ? 32 : 48} decorative />
        <div class="flex min-w-0 flex-col gap-1">
          <CardName
            name={props.name}
            href={props.href}
            level={props.headingLevel ?? 3}
            compact={props.compact}
          />
          <Show when={props.tagline}>
            <p class="m-0 text-sm text-muted">{props.tagline}</p>
          </Show>
        </div>
      </div>
      <div class="flex flex-wrap items-center gap-1.5">
        <TeamBadge count={props.members.length} />
        <For each={modes()}>{(mode) => <AgentModeBadge mode={mode} surface={props.surface} />}</For>
        <ProviderBadge
          name={props.provider.name}
          website={props.provider.website}
          verified={props.provider.verified}
        />
      </div>
      <BillingModeBadge mode={props.billingMode} />
      <Show
        when={!props.compact}
        fallback={
          <AvatarStack
            members={props.members.map((m) => ({ name: m.name, kind: m.kind, src: m.avatarSrc }))}
          />
        }
      >
        <ul class="m-0 flex list-none flex-col gap-3 p-0" aria-label={`${props.name}: members`}>
          <For each={props.members}>
            {(m) => <TeamMemberRow member={m} showRate={perMember()} surface={props.surface} />}
          </For>
        </ul>
      </Show>
      <dl class="m-0 grid grid-cols-[auto_1fr] gap-x-3 gap-y-1 text-sm">
        <Show
          when={lead()}
          fallback={
            <Show when={props.accountable}>
              <dt class="text-muted">Accountable</dt>
              <dd class="m-0">
                {props.accountable}, {props.provider.name}
              </dd>
            </Show>
          }
        >
          {(l) => (
            <>
              <dt class="text-muted">Lead</dt>
              <dd class="m-0">{l().name}</dd>
            </>
          )}
        </Show>
        <dt class="text-muted">Engagements</dt>
        <dd class="m-0">{concurrency() === 1 ? "One at a time" : `Up to ${concurrency()} at a time`}</dd>
      </dl>
      <div class="flex flex-wrap items-center gap-x-3 gap-y-2">
        <Show
          when={!perMember()}
          fallback={
            <Show when={props.members.some((m) => isMirroredPrice(m.rate))}>
              <span class="text-sm text-muted">Each member at their own rate on Ever Now</span>
            </Show>
          }
        >
          <RateChip price={props.teamRate} />
        </Show>
        <Show when={startKind() === "automated" || props.startsAt}>
          <StartsBadge kind={startKind()} startsAt={props.startsAt} timeZone={props.timeZone} />
        </Show>
      </div>
      <CardActions name={props.name} actions={props.actions} />
    </Card>
  );
}

export interface ProviderCardProps {
  name: string;
  tagline?: string;
  website?: string;
  logoSrc?: string;
  verified?: boolean;
  counts?: { humans?: number; agents?: number; teams?: number };
  /** "View catalogue" by default. */
  catalogueHref?: string;
  catalogueLabel?: string;
  headingLevel?: HeadingLevel;
  class?: string;
}

/** A provider (agency): logo, name, tagline, site link (external), counts, verified flag, catalogue CTA. */
export function ProviderCard(props: ProviderCardProps) {
  const counts = (): Array<[string, number]> =>
    (
      [
        ["humans", props.counts?.humans],
        ["agents", props.counts?.agents],
        ["teams", props.counts?.teams],
      ] as Array<[string, number | undefined]>
    ).filter((c): c is [string, number] => c[1] !== undefined);
  return (
    <Card as="article" padding="md" class={cn("h-full", props.class)} data-card="provider">
      <div class="flex items-start gap-3">
        <Avatar name={props.name} kind="team" src={props.logoSrc} size={48} ring={false} decorative />
        <div class="flex min-w-0 flex-col gap-1">
          <Heading
            level={props.headingLevel ?? 3}
            class="m-0 flex items-center gap-2 text-lg font-semibold text-fg"
          >
            {props.name}
            <Show when={props.verified}>
              <span class="text-xs font-medium text-ok">Verified</span>
            </Show>
          </Heading>
          <Show when={props.tagline}>
            <p class="m-0 text-sm text-muted">{props.tagline}</p>
          </Show>
          <Show when={props.website}>
            {(site) => (
              <a
                href={site()}
                rel="noopener noreferrer"
                class="focus-ring self-start rounded-sm text-sm text-link"
              >
                {new URL(site()).host}
                <span class="sr-only"> {OPENS_EXTERNAL}</span>
              </a>
            )}
          </Show>
        </div>
      </div>
      <Show when={counts().length > 0}>
        <ul
          class="m-0 flex list-none flex-wrap gap-x-5 gap-y-1 p-0 text-sm"
          aria-label={`${props.name}: catalogue`}
        >
          <For each={counts()}>
            {([label, n]) => (
              <li class="text-muted">
                <span class="nums font-semibold text-fg">{n}</span> {label}
              </li>
            )}
          </For>
        </ul>
      </Show>
      <Show when={props.catalogueHref}>
        {(href) => (
          <nav aria-label={`${props.name}: actions`} class="mt-auto">
            <ButtonLink href={href()} size="sm">
              {props.catalogueLabel ?? "View catalogue"}
            </ButtonLink>
          </nav>
        )}
      </Show>
    </Card>
  );
}
