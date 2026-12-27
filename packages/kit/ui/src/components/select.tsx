// SPDX-License-Identifier: Apache-2.0
import * as KCombobox from "@kobalte/core/combobox";
import * as KSelect from "@kobalte/core/select";
import type { JSX } from "solid-js";
import { createSignal, Show } from "solid-js";
import { cn } from "../lib/cn.ts";
import { controlClass, type FieldSize } from "./text-field.tsx";

export interface SelectOption {
  value: string;
  label: string;
  disabled?: boolean;
  /** One line under the label in the list. */
  description?: string;
}

const sizes: Record<FieldSize, string> = { sm: "h-8 text-sm", md: "h-10 text-base", lg: "h-12 text-base" };
const listClass =
  "z-50 max-h-72 overflow-auto rounded-md border border-line bg-popover p-1 text-fg shadow-[var(--shadow-pop)] outline-none";
const itemClass =
  "flex cursor-default items-start justify-between gap-3 rounded-sm px-2 py-1.5 text-sm outline-none select-none data-[highlighted]:bg-surface-2 data-[disabled]:opacity-50";

const Chevron = () => (
  <svg
    aria-hidden="true"
    viewBox="0 0 24 24"
    class="size-4 shrink-0 fill-none stroke-current stroke-2 text-muted"
  >
    <path d="m6 9 6 6 6-6" />
  </svg>
);
const Check = () => (
  <svg aria-hidden="true" viewBox="0 0 24 24" class="size-4 fill-none stroke-current stroke-2">
    <path d="M20 6 9 17l-5-5" />
  </svg>
);

function OptionItem(props: {
  item: { rawValue: SelectOption };
  Item: typeof KSelect.Item;
  Label: typeof KSelect.ItemLabel;
  Indicator: typeof KSelect.ItemIndicator;
  renderOption?: (o: SelectOption) => JSX.Element;
}) {
  const { Item, Label, Indicator } = props;
  return (
    <Item item={props.item as never} class={itemClass}>
      {/* The description sits inside the label: the option's name holds all its visible text (WCAG 2.5.3). */}
      <Label class="flex flex-col">
        <span>
          {props.renderOption ? props.renderOption(props.item.rawValue) : props.item.rawValue.label}
        </span>
        <Show when={props.item.rawValue.description}>
          <span class="text-xs text-muted">{props.item.rawValue.description}</span>
        </Show>
      </Label>
      <Indicator>
        <Check />
      </Indicator>
    </Item>
  );
}

export interface SelectProps {
  label: string;
  options: SelectOption[];
  value?: string | null;
  defaultValue?: string;
  onChange?: (value: string | null) => void;
  /** Form field name: a hidden native select carries the value in a plain form POST. */
  name?: string;
  placeholder?: string;
  description?: string;
  error?: string;
  required?: boolean;
  disabled?: boolean;
  size?: FieldSize;
  renderOption?: (option: SelectOption) => JSX.Element;
  /** Choosing the selected option again keeps it (no way back to empty): for a choice that always has a value. */
  disallowEmpty?: boolean;
  class?: string;
}

/**
 * The value for a plain HTML form: a `type="hidden"` input (never focusable — Kobalte's hidden native
 * select is, under `aria-hidden`, which axe rejects).
 */
function FormValue(props: { name?: string; value: string | null }) {
  return (
    <Show when={props.name}>
      <input type="hidden" name={props.name} value={props.value ?? ""} />
    </Show>
  );
}

/** A single choice from a list (Kobalte Select: listbox semantics, typeahead, keyboard complete). */
export function Select(props: SelectProps) {
  const byValue = (v: string | null | undefined) => props.options.find((o) => o.value === v);
  const [current, setCurrent] = createSignal<string | null>(props.value ?? props.defaultValue ?? null);
  return (
    <KSelect.Root<SelectOption>
      class={cn("flex flex-col gap-1.5 text-sm", props.class)}
      options={props.options}
      optionValue="value"
      optionTextValue="label"
      optionDisabled="disabled"
      value={props.value === undefined ? undefined : (byValue(props.value) ?? null)}
      defaultValue={byValue(props.defaultValue)}
      onChange={(o) => {
        setCurrent(o?.value ?? null);
        props.onChange?.(o?.value ?? null);
      }}
      placeholder={props.placeholder ?? "Choose…"}
      validationState={props.error ? "invalid" : "valid"}
      required={props.required}
      disabled={props.disabled}
      disallowEmptySelection={props.disallowEmpty}
      itemComponent={(p) => (
        <OptionItem
          item={p.item}
          Item={KSelect.Item}
          Label={KSelect.ItemLabel}
          Indicator={KSelect.ItemIndicator}
          renderOption={props.renderOption}
        />
      )}
    >
      <KSelect.Label class="font-medium text-fg">{props.label}</KSelect.Label>
      <FormValue name={props.name} value={props.value === undefined ? current() : props.value} />
      <KSelect.Trigger
        class={cn(controlClass, sizes[props.size ?? "md"], "justify-between text-start focus-ring")}
      >
        <KSelect.Value<SelectOption> class="truncate data-[placeholder-shown]:text-muted">
          {(state) => state.selectedOption()?.label}
        </KSelect.Value>
        <KSelect.Icon>
          <Chevron />
        </KSelect.Icon>
      </KSelect.Trigger>
      <Show when={props.description}>
        <KSelect.Description class="text-muted">{props.description}</KSelect.Description>
      </Show>
      <KSelect.ErrorMessage class="font-medium text-danger-fg">{props.error}</KSelect.ErrorMessage>
      <KSelect.Portal>
        <KSelect.Content class={listClass}>
          <KSelect.Listbox class="outline-none" />
        </KSelect.Content>
      </KSelect.Portal>
    </KSelect.Root>
  );
}

export interface ComboboxProps extends Omit<SelectProps, "renderOption"> {}

/** A searchable single choice (Kobalte Combobox: type to filter, listbox semantics). */
export function Combobox(props: ComboboxProps) {
  const byValue = (v: string | null | undefined) => props.options.find((o) => o.value === v);
  const [current, setCurrent] = createSignal<string | null>(props.value ?? props.defaultValue ?? null);
  return (
    <KCombobox.Root<SelectOption>
      class={cn("flex flex-col gap-1.5 text-sm", props.class)}
      options={props.options}
      optionValue="value"
      optionTextValue="label"
      optionLabel="label"
      optionDisabled="disabled"
      value={props.value === undefined ? undefined : (byValue(props.value) ?? null)}
      defaultValue={byValue(props.defaultValue)}
      onChange={(o) => {
        setCurrent(o?.value ?? null);
        props.onChange?.(o?.value ?? null);
      }}
      placeholder={props.placeholder ?? "Type to search…"}
      validationState={props.error ? "invalid" : "valid"}
      required={props.required}
      disabled={props.disabled}
      itemComponent={(p) => (
        <OptionItem
          item={p.item}
          Item={KCombobox.Item as unknown as typeof KSelect.Item}
          Label={KCombobox.ItemLabel as unknown as typeof KSelect.ItemLabel}
          Indicator={KCombobox.ItemIndicator as unknown as typeof KSelect.ItemIndicator}
        />
      )}
    >
      <KCombobox.Label class="font-medium text-fg">{props.label}</KCombobox.Label>
      <FormValue name={props.name} value={props.value === undefined ? current() : props.value} />
      <KCombobox.Control class={cn(controlClass, sizes[props.size ?? "md"])}>
        <KCombobox.Input class="h-full min-w-0 flex-1 bg-transparent text-fg outline-none placeholder:text-faint" />
        <KCombobox.Trigger class="focus-ring rounded-sm" aria-label={`${props.label}: show options`}>
          <KCombobox.Icon>
            <Chevron />
          </KCombobox.Icon>
        </KCombobox.Trigger>
      </KCombobox.Control>
      <Show when={props.description}>
        <KCombobox.Description class="text-muted">{props.description}</KCombobox.Description>
      </Show>
      <KCombobox.ErrorMessage class="font-medium text-danger-fg">{props.error}</KCombobox.ErrorMessage>
      <KCombobox.Portal>
        <KCombobox.Content class={listClass}>
          <KCombobox.Listbox class="outline-none" />
        </KCombobox.Content>
      </KCombobox.Portal>
    </KCombobox.Root>
  );
}
