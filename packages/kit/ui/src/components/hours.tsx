// SPDX-License-Identifier: Apache-2.0
import { Show } from "solid-js";
import { cn } from "../lib/cn.ts";
import { BUY_MORE_HOURS, OPENS_EVER_NOW } from "../lib/copy.ts";
import { formatMinutes } from "../lib/time.ts";
import { StartsBadge } from "./badge.tsx";
import { ButtonLink } from "./button.tsx";
import { Heading } from "./layout.tsx";

export interface HoursMeterProps {
  /** Minutes used. */
  used: number;
  /** Minutes available (bought hours, or a cap). */
  total: number;
  /** The accessible name of the meter (default "Hours used"). */
  label?: string;
  /** Show the 80 % tick (default true). */
  threshold80?: boolean;
  /** Tone the bar as over budget at 100 % (default true). */
  threshold100?: boolean;
  class?: string;
}

/** `role="meter"` with the value as text ("4 h 06 min of 10 h 00 min used"); an 80 % tick. */
export function HoursMeter(props: HoursMeterProps) {
  const total = () => Math.max(0, props.total);
  const used = () => Math.max(0, props.used);
  const ratio = () => (total() === 0 ? 1 : Math.min(1, used() / total()));
  const tone = () =>
    (props.threshold100 ?? true) && used() >= total()
      ? "bg-danger-fg"
      : ratio() >= 0.8
        ? "bg-warn-fg"
        : "bg-state-working";
  const valueText = () => `${formatMinutes(used())} of ${formatMinutes(total())} used`;
  return (
    // biome-ignore lint/a11y/useSemanticElements: a styled bar with an 80 % tick; <meter> cannot be styled alike across browsers
    <div
      role="meter"
      aria-label={props.label ?? "Hours used"}
      aria-valuemin={0}
      aria-valuemax={total()}
      aria-valuenow={Math.min(used(), total())}
      aria-valuetext={valueText()}
      class={cn(
        "relative h-2 w-full overflow-hidden rounded-full bg-surface-2 outline outline-1 outline-line",
        props.class,
      )}
    >
      <div
        class={cn("h-full w-[var(--ops-meter)] rounded-full", tone())}
        style={{ "--ops-meter": `${Math.round(ratio() * 1000) / 10}%` }}
      />
      <Show when={props.threshold80 ?? true}>
        <span aria-hidden="true" class="absolute inset-y-0 start-[80%] w-px bg-fg opacity-60" />
      </Show>
    </div>
  );
}

export interface HoursBalanceProps {
  /** Minutes used of the engagement's Ever Now purchases. */
  used: number;
  /** Minutes bought on Ever Now (or, on a direct engagement, the hours agreed outside Ever Ops). */
  bought: number;
  /** Scheduled start (operated: the next free operator slot). */
  startsAt?: string | Date;
  timeZone?: string;
  /**
   * The Ever Now profile (checkout) of this engagement. Present → the "Buy more hours on Ever Now"
   * link; absent (a direct engagement) → hours only, no button.
   */
  profileUrl?: string;
  /** Heading level of the "Hours left" title (default 3). */
  headingLevel?: 2 | 3 | 4;
  class?: string;
}

/**
 * Hours remaining of an engagement's Ever Now purchases. Buying is a plain external link to Ever Now
 * (the commerce master) — never a checkout in Ever Ops.
 */
export function HoursBalance(props: HoursBalanceProps) {
  const left = () => Math.max(0, props.bought - props.used);
  const low = () => props.bought > 0 && left() / props.bought < 0.2;
  return (
    <div class={cn("flex flex-col gap-3", props.class)} data-hours-balance>
      <div class="flex flex-wrap items-baseline justify-between gap-2">
        <Heading level={props.headingLevel ?? 3} class="m-0 text-sm font-medium text-muted">
          Hours left
        </Heading>
        <Show when={props.startsAt}>
          {(at) => <StartsBadge kind="operated" startsAt={at()} timeZone={props.timeZone} />}
        </Show>
      </div>
      <p class="m-0 flex flex-wrap items-baseline gap-x-2">
        <span class="nums text-2xl font-semibold text-fg">{formatMinutes(left())}</span>{" "}
        <span class="text-sm text-muted">
          of <span class="nums">{formatMinutes(props.bought)}</span>
          {props.profileUrl ? " bought on Ever Now" : ""}
        </span>
      </p>
      <HoursMeter used={props.used} total={props.bought} />
      <Show when={low()}>
        <p class="m-0 rounded-md bg-warn-bg px-3 py-2 text-sm text-warn-fg" role="status">
          Less than 20 % of the hours are left.
        </p>
      </Show>
      <Show when={props.profileUrl}>
        {(href) => (
          <ButtonLink
            href={href()}
            variant="primary"
            external
            externalHint={OPENS_EVER_NOW}
            class="self-start"
          >
            {BUY_MORE_HOURS}
          </ButtonLink>
        )}
      </Show>
    </div>
  );
}
