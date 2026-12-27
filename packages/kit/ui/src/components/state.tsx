// SPDX-License-Identifier: Apache-2.0
import { cn } from "../lib/cn.ts";
import { INSTANCE_STATE_LABEL, type InstanceStateName } from "../lib/copy.ts";

const dot: Record<InstanceStateName, string> = {
  provisioning: "bg-state-waiting motion-safe:animate-pulse",
  ready: "bg-ok",
  working: "bg-state-working",
  waiting: "bg-state-waiting",
  paused: "bg-state-paused",
  suspended: "bg-state-failed",
  failed: "bg-state-failed",
  archived: "bg-faint",
};

export interface StateDotProps {
  state: InstanceStateName;
  /** Overrides the visible label (e.g. "Paused by Sample Agency"); the state word is the default. */
  label?: string;
  class?: string;
}

/** An instance state: a coloured dot with the label text beside it (never colour alone). */
export function StateDot(props: StateDotProps) {
  return (
    <span class={cn("inline-flex items-center gap-2 text-sm", props.class)} data-state={props.state}>
      <span aria-hidden="true" class={cn("inline-block size-2 shrink-0 rounded-full", dot[props.state])} />
      <span>{props.label ?? INSTANCE_STATE_LABEL[props.state]}</span>
    </span>
  );
}

/** Alias named after the domain object. */
export const InstanceState = StateDot;
