// SPDX-License-Identifier: Apache-2.0
import { cva, type VariantProps } from "class-variance-authority";
import type { JSX } from "solid-js";
import { Show, splitProps } from "solid-js";
import { Dynamic } from "solid-js/web";
import { cn } from "../lib/cn.ts";
import {
  type AgentMode,
  AUTOMATED,
  type BadgeSurface,
  BILLING_MODE,
  type BillingMode,
  KIND_LABEL,
  type Kind,
  OPERATED,
} from "../lib/copy.ts";
import { formatStart, isoOf } from "../lib/time.ts";

/**
 * Badge / Chip (ui-kit-spec §3). Kind variants use `--kind-*`; the text is always present — colour
 * is never the only signal.
 */
export const badgeVariants = cva(
  "inline-flex items-center gap-1 rounded-full border font-medium whitespace-nowrap leading-none",
  {
    variants: {
      variant: {
        neutral: "border-line-strong text-muted",
        human: "border-kind-human text-kind-human",
        agent: "border-kind-agent text-kind-agent",
        team: "border-kind-team text-kind-team",
        operated: "border-badge-operated text-badge-operated",
        automated: "border-badge-automated text-badge-automated",
        success: "border-ok text-ok",
        warning: "border-warn-fg bg-warn-bg text-warn-fg",
        danger: "border-danger-fg bg-danger-bg text-danger-fg",
        info: "border-link text-link",
      },
      size: {
        sm: "py-0.5 text-xs",
        md: "py-1 text-sm",
      },
      /** A leading mark (the Operated "Ops" label) sits in the pill's left end, inset as much as above it. */
      mark: { true: "", false: "" },
    },
    compoundVariants: [
      { size: "sm", mark: false, class: "px-2" },
      { size: "md", mark: false, class: "px-2.5" },
      { size: "sm", mark: true, class: "ps-px pe-2" },
      { size: "md", mark: true, class: "ps-1 pe-2.5" },
    ],
    defaultVariants: { variant: "neutral", size: "sm", mark: false },
  },
);

export type BadgeVariant = NonNullable<VariantProps<typeof badgeVariants>["variant"]>;
export type BadgeSize = NonNullable<VariantProps<typeof badgeVariants>["size"]>;

export interface BadgeProps extends JSX.HTMLAttributes<HTMLElement> {
  variant?: BadgeVariant;
  size?: BadgeSize;
  /** The first child is a mark set inside the pill's left end (the Operated badge). */
  mark?: boolean;
  /** Renders the badge as a link (to "what this means"). */
  href?: string;
  rel?: string;
}

/** A text badge (`span`, or `a` with `href`). */
export function Badge(props: BadgeProps) {
  const [local, rest] = splitProps(props, ["variant", "size", "mark", "href", "class", "children"]);
  return (
    <Dynamic
      component={local.href ? "a" : "span"}
      href={local.href}
      class={cn(
        badgeVariants({ variant: local.variant, size: local.size, mark: local.mark ?? false }),
        local.href && "focus-ring no-underline hover:bg-surface-2",
        local.class,
      )}
      {...rest}
    >
      {local.children}
    </Dynamic>
  );
}

/** Alias: chips and badges are the same component. */
export const Chip = Badge;

interface KindBadgeProps extends Omit<BadgeProps, "variant" | "children"> {
  kind: Kind;
}

/** "Human" · "Agent" · "Team". */
export function KindBadge(props: KindBadgeProps) {
  const [local, rest] = splitProps(props, ["kind"]);
  return (
    <Badge variant={local.kind} {...rest}>
      {KIND_LABEL[local.kind]}
    </Badge>
  );
}

/** "Human". */
export function HumanBadge(props: Omit<KindBadgeProps, "kind">) {
  return <KindBadge kind="human" {...props} />;
}

/** "Agent". */
export function AgentBadge(props: Omit<KindBadgeProps, "kind">) {
  return <KindBadge kind="agent" {...props} />;
}

export interface TeamBadgeProps extends Omit<BadgeProps, "variant" | "children"> {
  /** Number of members, shown after the word "Team". */
  count?: number;
}

/** "Team" (+ the member count). */
export function TeamBadge(props: TeamBadgeProps) {
  const [local, rest] = splitProps(props, ["count"]);
  return (
    <Badge variant="team" {...rest}>
      {KIND_LABEL.team}
      <Show when={local.count !== undefined}>
        {" "}
        <span aria-hidden="true">·</span> <span class="nums">{local.count}</span>{" "}
        <span class="sr-only">{local.count === 1 ? "member" : "members"}</span>
      </Show>
    </Badge>
  );
}

export interface OperatedBadgeProps extends Omit<BadgeProps, "variant" | "children" | "mark"> {
  /** Where it renders: decides the description and tooltip (no Ever Ops wording on provider sites). */
  surface?: BadgeSurface;
}

/**
 * The Operated mark: the small label "Ops" as the mark with the word "Operated" beside it —
 * the word is always visible, never the label or the colour alone. The label sits inside the pill's
 * left end with the same inset on every side, so the two curves stay concentric and the badge keeps
 * the height of the kind and Automated badges beside it. Assistive technology reads "Operated — a human
 * operator runs this agent" (wording per surface); the tooltip is a supplement. Never rendered inside
 * buyers' tools (the "via Ever" rule).
 */
export function OperatedBadge(props: OperatedBadgeProps) {
  const [local, rest] = splitProps(props, ["surface"]);
  const surface = () => local.surface ?? "ever_ops";
  return (
    <Badge variant="operated" mark title={OPERATED.tooltip[surface()]} data-badge="operated" {...rest}>
      <span
        aria-hidden="true"
        class="-my-px inline-flex h-3.5 items-center rounded-full bg-badge-operated px-1 text-[0.6875rem] font-semibold leading-none text-signal-ink"
      >
        {OPERATED.mark}
      </span>{" "}
      <span>{OPERATED.label}</span>
      <span class="sr-only"> — {OPERATED.description[surface()]}</span>
    </Badge>
  );
}

export interface AutomatedBadgeProps extends Omit<BadgeProps, "variant" | "children"> {}

/** "Automated" — fully automated, no operator. */
export function AutomatedBadge(props: AutomatedBadgeProps) {
  return (
    <Badge variant="automated" title={AUTOMATED.tooltip} data-badge="automated" {...props}>
      <span>{AUTOMATED.label}</span>
      <span class="sr-only"> — {AUTOMATED.description}</span>
    </Badge>
  );
}

export interface AgentModeBadgeProps extends Omit<BadgeProps, "variant" | "children"> {
  mode: AgentMode;
  surface?: BadgeSurface;
}

/** Operated (the "Ops" label) or Automated, per agent. */
export function AgentModeBadge(props: AgentModeBadgeProps) {
  const [local, rest] = splitProps(props, ["mode", "surface"]);
  return (
    <Show when={local.mode === "operated"} fallback={<AutomatedBadge {...rest} />}>
      <OperatedBadge surface={local.surface} {...rest} />
    </Show>
  );
}

export interface ProviderBadgeProps extends Omit<BadgeProps, "variant" | "children"> {
  name: string;
  /** The words before the name (default "operated by", Ever Now's copy). */
  prefix?: string;
  verified?: boolean;
  /** The provider's site; rendered as an external link. */
  website?: string;
}

/** The provider chip: "operated by Sample Agency" (+ verified), optionally linking to the provider's site. */
export function ProviderBadge(props: ProviderBadgeProps) {
  const [local, rest] = splitProps(props, ["name", "prefix", "verified", "website", "href"]);
  const href = () => local.website ?? local.href;
  return (
    <Badge
      variant="neutral"
      href={href()}
      rel={local.website ? "noopener noreferrer" : undefined}
      data-badge="provider"
      {...rest}
    >
      <span>{local.prefix ?? "operated by"}</span> <span class="font-semibold text-fg">{local.name}</span>
      <Show when={local.verified}>
        {" "}
        <svg aria-hidden="true" viewBox="0 0 16 16" class="size-3.5 fill-current text-ok">
          <path d="M8 0a8 8 0 1 0 0 16A8 8 0 0 0 8 0Zm3.6 5.9-4.2 4.6a.8.8 0 0 1-1.1 0L4.4 8.7a.8.8 0 1 1 1.1-1.1l1.3 1.2 3.6-4a.8.8 0 1 1 1.2 1.1Z" />
        </svg>
        <span class="sr-only">(verified provider)</span>
      </Show>
      <Show when={local.website}>
        <span class="sr-only"> (opens another site)</span>
      </Show>
    </Badge>
  );
}

/** Alias used by the customer app and admin specs ("Provider chip"). */
export const ProviderChip = ProviderBadge;

export interface BillingModeBadgeProps {
  mode: BillingMode;
  /** Show the fixed one-sentence explanation under the badge (default true). */
  explain?: boolean;
  size?: BadgeSize;
  class?: string;
}

/**
 * "Billed per member" / "Billed as a team" with its fixed sentence (the copy is not editable
 * per team). Without `explain` the sentence becomes the tooltip and is still read by assistive
 * technology.
 */
export function BillingModeBadge(props: BillingModeBadgeProps) {
  const copy = () => BILLING_MODE[props.mode];
  return (
    <Show
      when={props.explain ?? true}
      fallback={
        <Badge
          variant="team"
          size={props.size}
          title={copy().sentence}
          class={props.class}
          data-billing={props.mode}
        >
          {copy().label}
          <span class="sr-only">: {copy().sentence}</span>
        </Badge>
      }
    >
      <div class={cn("flex flex-col items-start gap-1", props.class)} data-billing={props.mode}>
        <Badge variant="team" size={props.size}>
          {copy().label}
        </Badge>
        <p class="m-0 text-sm text-muted">{copy().sentence}</p>
      </div>
    </Show>
  );
}

export interface StartsBadgeProps extends Omit<BadgeProps, "variant" | "children"> {
  /** The next free operator slot (operated agents and teams); ignored for automated agents. */
  startsAt?: string | Date;
  kind: AgentMode;
  /** The organization's IANA time zone (default UTC). */
  timeZone?: string;
}

/**
 * "Starts: <date>" — operated agents and teams start at the next free operator slot;
 * automated agents start at activation: "Starts: in minutes".
 */
export function StartsBadge(props: StartsBadgeProps) {
  const [local, rest] = splitProps(props, ["startsAt", "kind", "timeZone"]);
  return (
    <Badge variant="info" data-starts={local.kind} {...rest}>
      <span>Starts:</span>{" "}
      <Show when={local.kind === "operated" && local.startsAt} fallback={<span>in minutes</span>}>
        {(at) => (
          <time class="nums" datetime={isoOf(at())}>
            {formatStart(at(), local.timeZone)}
          </time>
        )}
      </Show>
    </Badge>
  );
}
