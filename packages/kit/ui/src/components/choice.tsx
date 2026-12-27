// SPDX-License-Identifier: Apache-2.0
import * as KCheckbox from "@kobalte/core/checkbox";
import * as KRadioGroup from "@kobalte/core/radio-group";
import * as KSwitch from "@kobalte/core/switch";
import type { JSX } from "solid-js";
import { For, Show } from "solid-js";
import { cn } from "../lib/cn.ts";

const box =
  "grid size-5 shrink-0 place-items-center rounded-sm border border-line-control bg-surface-2 text-accent-ink peer-focus-visible:shadow-[var(--focus-ring)] data-[checked]:border-accent data-[checked]:bg-accent data-[indeterminate]:border-accent data-[indeterminate]:bg-accent data-[invalid]:border-danger-fg";

export interface CheckboxProps {
  label: JSX.Element;
  description?: string;
  error?: string;
  checked?: boolean;
  defaultChecked?: boolean;
  indeterminate?: boolean;
  onChange?: (checked: boolean) => void;
  name?: string;
  value?: string;
  required?: boolean;
  disabled?: boolean;
  class?: string;
}

/** A checkbox with its label, description and error wired (Kobalte Checkbox; native input underneath). */
export function Checkbox(props: CheckboxProps) {
  return (
    <KCheckbox.Root
      class={cn("flex items-start gap-2.5 text-sm", props.class)}
      checked={props.checked}
      defaultChecked={props.defaultChecked}
      indeterminate={props.indeterminate}
      onChange={props.onChange}
      name={props.name}
      value={props.value}
      required={props.required}
      disabled={props.disabled}
      validationState={props.error ? "invalid" : "valid"}
    >
      <KCheckbox.Input class="peer" />
      <KCheckbox.Control class={cn(box, "mt-0.5")}>
        <KCheckbox.Indicator>
          <Show
            when={props.indeterminate}
            fallback={
              <svg
                aria-hidden="true"
                viewBox="0 0 24 24"
                class="size-3.5 fill-none stroke-current stroke-[3]"
              >
                <path d="M20 6 9 17l-5-5" />
              </svg>
            }
          >
            <svg aria-hidden="true" viewBox="0 0 24 24" class="size-3.5 fill-none stroke-current stroke-[3]">
              <path d="M5 12h14" />
            </svg>
          </Show>
        </KCheckbox.Indicator>
      </KCheckbox.Control>
      <div class="flex flex-col gap-0.5">
        <KCheckbox.Label class="text-fg">{props.label}</KCheckbox.Label>
        <Show when={props.description}>
          <KCheckbox.Description class="text-muted">{props.description}</KCheckbox.Description>
        </Show>
        <KCheckbox.ErrorMessage class="font-medium text-danger-fg">{props.error}</KCheckbox.ErrorMessage>
      </div>
    </KCheckbox.Root>
  );
}

export interface RadioOption {
  value: string;
  label: JSX.Element;
  /** One plain sentence under the label. */
  description?: JSX.Element;
  disabled?: boolean;
}

export interface RadioGroupProps {
  label: string;
  options: RadioOption[];
  value?: string;
  defaultValue?: string;
  onChange?: (value: string) => void;
  name?: string;
  description?: string;
  error?: string;
  required?: boolean;
  disabled?: boolean;
  orientation?: "vertical" | "horizontal";
  /** `cards`: each option is a bordered card (radio cards, customer-app §8.1). */
  variant?: "plain" | "cards";
  class?: string;
}

/** One choice of several (Kobalte RadioGroup: arrow keys move, one tab stop). */
export function RadioGroup(props: RadioGroupProps) {
  const cards = () => props.variant === "cards";
  return (
    <KRadioGroup.Root
      class={cn("flex flex-col gap-2 text-sm", props.class)}
      value={props.value}
      defaultValue={props.defaultValue}
      onChange={props.onChange}
      name={props.name}
      required={props.required}
      disabled={props.disabled}
      orientation={props.orientation}
      validationState={props.error ? "invalid" : "valid"}
    >
      <KRadioGroup.Label class="font-medium text-fg">{props.label}</KRadioGroup.Label>
      <Show when={props.description}>
        <KRadioGroup.Description class="text-muted">{props.description}</KRadioGroup.Description>
      </Show>
      <div class={cn("flex gap-2", props.orientation === "horizontal" ? "flex-row flex-wrap" : "flex-col")}>
        <For each={props.options}>
          {(o) => (
            <KRadioGroup.Item
              value={o.value}
              disabled={o.disabled}
              class={cn(
                "flex items-start gap-2.5",
                cards() &&
                  "rounded-md border border-line-control bg-surface p-3 hover:border-line-control-hover data-[checked]:border-accent data-[checked]:shadow-[0_0_0_1px_var(--accent)]",
              )}
            >
              <KRadioGroup.ItemInput class="peer" />
              <KRadioGroup.ItemControl class="mt-0.5 grid size-5 shrink-0 place-items-center rounded-full border border-line-control bg-surface-2 peer-focus-visible:shadow-[var(--focus-ring)] data-[checked]:border-accent">
                <KRadioGroup.ItemIndicator class="size-2.5 rounded-full bg-accent" />
              </KRadioGroup.ItemControl>
              <div class="flex flex-col gap-0.5">
                <KRadioGroup.ItemLabel class="font-medium text-fg">{o.label}</KRadioGroup.ItemLabel>
                <Show when={o.description}>
                  <KRadioGroup.ItemDescription class="text-muted">
                    {o.description}
                  </KRadioGroup.ItemDescription>
                </Show>
              </div>
            </KRadioGroup.Item>
          )}
        </For>
      </div>
      <KRadioGroup.ErrorMessage class="font-medium text-danger-fg">{props.error}</KRadioGroup.ErrorMessage>
    </KRadioGroup.Root>
  );
}

export interface SwitchProps {
  label: JSX.Element;
  description?: JSX.Element;
  checked?: boolean;
  defaultChecked?: boolean;
  onChange?: (checked: boolean) => void;
  name?: string;
  value?: string;
  disabled?: boolean;
  class?: string;
}

/** An on/off setting (Kobalte Switch: role switch, label and description wired). */
export function Switch(props: SwitchProps) {
  return (
    <KSwitch.Root
      class={cn("flex items-start justify-between gap-4 text-sm", props.class)}
      checked={props.checked}
      defaultChecked={props.defaultChecked}
      onChange={props.onChange}
      name={props.name}
      value={props.value}
      disabled={props.disabled}
    >
      <div class="flex flex-col gap-0.5">
        <KSwitch.Label class="font-medium text-fg">{props.label}</KSwitch.Label>
        <Show when={props.description}>
          <KSwitch.Description class="text-muted">{props.description}</KSwitch.Description>
        </Show>
      </div>
      <KSwitch.Input class="peer" />
      <KSwitch.Control class="inline-flex h-6 w-11 shrink-0 items-center rounded-full border border-line-control bg-surface-2 p-0.5 motion-safe:transition-colors peer-focus-visible:shadow-[var(--focus-ring)] data-[checked]:border-accent data-[checked]:bg-accent data-[disabled]:opacity-50">
        <KSwitch.Thumb class="size-4.5 rounded-full bg-muted motion-safe:transition-transform data-[checked]:translate-x-5 data-[checked]:bg-accent-ink rtl:data-[checked]:-translate-x-5" />
      </KSwitch.Control>
    </KSwitch.Root>
  );
}
