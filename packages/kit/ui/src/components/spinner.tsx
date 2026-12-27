// SPDX-License-Identifier: Apache-2.0
import { Show } from "solid-js";
import { cn } from "../lib/cn.ts";

export interface SpinnerProps {
  size?: "sm" | "md" | "lg";
  /** Spoken status text; `null` when the spinner sits inside a control that already says it is busy. */
  label?: string | null;
  class?: string;
}

const sizes = { sm: "size-4 border-2", md: "size-6 border-2", lg: "size-8 border-[3px]" } as const;

/** A busy indicator. Motion only when the person allows it (`prefers-reduced-motion`). */
export function Spinner(props: SpinnerProps) {
  const label = () => (props.label === undefined ? "Loading" : props.label);
  return (
    <span
      role={label() ? "status" : undefined}
      class={cn("inline-flex items-center", props.class)}
      aria-hidden={label() ? undefined : "true"}
    >
      <span
        class={cn(
          "inline-block rounded-full border-current border-e-transparent motion-safe:animate-spin",
          sizes[props.size ?? "md"],
        )}
      />
      <Show when={label()}>
        <span class="sr-only">{label()}</span>
      </Show>
    </span>
  );
}
