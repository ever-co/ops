// SPDX-License-Identifier: Apache-2.0
import { cn } from "../lib/cn.ts";

export interface FieldProps {
  label: string;
  name: string;
  type?: string;
  autocomplete?: string;
  required?: boolean;
  class?: string;
}

/**
 * A labelled native text input (works without JavaScript — the sign-in forms post plainly). The
 * Kobalte-based `TextField` family with description and error wiring arrives with the form kit.
 */
export function Field(props: FieldProps) {
  return (
    <label class={cn("flex flex-col gap-1 text-sm", props.class)}>
      <span class="text-muted">{props.label}</span>
      <input
        class="focus-ring h-10 rounded-md border border-line-control bg-surface-2 px-3 text-base text-fg placeholder:text-faint hover:border-line-control-hover"
        name={props.name}
        type={props.type ?? "text"}
        autocomplete={props.autocomplete}
        required={props.required}
      />
    </label>
  );
}
