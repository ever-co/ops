// SPDX-License-Identifier: Apache-2.0
import * as KTextField from "@kobalte/core/text-field";
import type { JSX } from "solid-js";
import { createSignal, Show, splitProps } from "solid-js";
import { cn } from "../lib/cn.ts";
import { formatMinorAmount, parseMinorAmount } from "../lib/price.ts";
import { formatMinutes, parseMinutes } from "../lib/time.ts";

export type FieldSize = "sm" | "md" | "lg";

const controlSize: Record<FieldSize, string> = {
  sm: "h-8 text-sm",
  md: "h-10 text-base",
  lg: "h-12 text-base",
};

/** The control frame shared by inputs, selects and comboboxes (logical padding, token colours). */
export const controlClass =
  "focus-within:shadow-[var(--focus-ring)] flex w-full items-center gap-2 rounded-md border border-line-control bg-surface-2 px-3 text-fg hover:border-line-control-hover data-[invalid]:border-danger-fg data-[disabled]:opacity-50";

export interface TextFieldProps {
  label: string;
  name?: string;
  value?: string;
  defaultValue?: string;
  onChange?: (value: string) => void;
  /** One sentence under the label (wired with `aria-describedby`). */
  description?: string;
  /** The error message (sets `aria-invalid` and is announced). */
  error?: string;
  invalid?: boolean;
  required?: boolean;
  disabled?: boolean;
  readOnly?: boolean;
  type?: "text" | "email" | "url" | "tel" | "search" | "password";
  autocomplete?: string;
  placeholder?: string;
  inputMode?: JSX.HTMLAttributes<HTMLInputElement>["inputMode"];
  size?: FieldSize;
  /** Text or an icon before / after the value inside the frame (e.g. "$", "h"). */
  prefix?: JSX.Element;
  suffix?: JSX.Element;
  /** A textarea instead of a single line. */
  multiline?: boolean;
  /** Textarea grows with its content. */
  autoResize?: boolean;
  rows?: number;
  /** Extra hint rendered after the description (e.g. the formatted value of MoneyInput). */
  hint?: JSX.Element;
  onBlur?: (event: FocusEvent) => void;
  class?: string;
}

/**
 * A labelled text field on Kobalte's TextField: label, description and error are wired by ids
 * (`aria-labelledby`, `aria-describedby`, `aria-invalid`); works in a plain HTML form (`name`).
 */
export function TextField(props: TextFieldProps) {
  const [local] = splitProps(props, ["class"]);
  const invalid = () => Boolean(props.error) || props.invalid;
  return (
    <KTextField.Root
      class={cn("flex flex-col gap-1.5 text-sm", local.class)}
      name={props.name}
      value={props.value}
      defaultValue={props.defaultValue}
      onChange={props.onChange}
      validationState={invalid() ? "invalid" : "valid"}
      required={props.required}
      disabled={props.disabled}
      readOnly={props.readOnly}
    >
      <KTextField.Label class="font-medium text-fg">
        {props.label}
        <Show when={props.required}>
          <span aria-hidden="true" class="text-danger-fg">
            {" "}
            *
          </span>
        </Show>
      </KTextField.Label>
      <div
        class={cn(controlClass, props.multiline ? "h-auto py-2" : controlSize[props.size ?? "md"])}
        data-invalid={invalid() ? "" : undefined}
        data-disabled={props.disabled ? "" : undefined}
      >
        <Show when={props.prefix}>
          <span class="text-muted">{props.prefix}</span>
        </Show>
        <Show
          when={props.multiline}
          fallback={
            <KTextField.Input
              class="h-full min-w-0 flex-1 bg-transparent text-fg outline-none placeholder:text-faint"
              type={props.type ?? "text"}
              autocomplete={props.autocomplete}
              placeholder={props.placeholder}
              inputMode={props.inputMode}
              onBlur={props.onBlur}
            />
          }
        >
          <KTextField.TextArea
            class="min-h-20 min-w-0 flex-1 resize-y bg-transparent text-fg outline-none placeholder:text-faint"
            autoResize={props.autoResize}
            rows={props.rows ?? 3}
            placeholder={props.placeholder}
            onBlur={props.onBlur}
          />
        </Show>
        <Show when={props.suffix}>
          <span class="text-muted">{props.suffix}</span>
        </Show>
      </div>
      <Show when={props.description}>
        <KTextField.Description class="text-muted">{props.description}</KTextField.Description>
      </Show>
      {props.hint}
      <KTextField.ErrorMessage class="font-medium text-danger-fg">{props.error}</KTextField.ErrorMessage>
    </KTextField.Root>
  );
}

/** A single-line text field. */
export function Input(props: Omit<TextFieldProps, "multiline" | "autoResize" | "rows">) {
  return <TextField {...props} />;
}

/** A multi-line text field (optionally growing with its content). */
export function Textarea(props: Omit<TextFieldProps, "multiline" | "type" | "prefix" | "suffix">) {
  return <TextField {...props} multiline />;
}

export interface MoneyInputProps
  extends Omit<TextFieldProps, "value" | "defaultValue" | "onChange" | "type"> {
  /** Integer minor units (cents) in. */
  value?: number | null;
  /** Integer minor units out; `null` while the text is not an amount. */
  onChange?: (minor: number | null) => void;
  currency?: string;
}

/**
 * Money as integer minor units in and out, typed as "29.50"; the formatted value is shown and
 * announced under the field ("= $29.50"). For amounts Ever Ops owns (payout thresholds, Ever One cost
 * caps) — never a buyer price: those are Ever Now's (Now-vs-Ops).
 */
export function MoneyInput(props: MoneyInputProps) {
  const [local, rest] = splitProps(props, ["value", "onChange", "currency"]);
  const currency = () => local.currency ?? "USD";
  const [text, setText] = createSignal(local.value == null ? "" : (local.value / 100).toFixed(2));
  const minor = () => parseMinorAmount(text());
  return (
    <TextField
      {...rest}
      inputMode="decimal"
      value={text()}
      onChange={(v) => {
        setText(v);
        local.onChange?.(parseMinorAmount(v));
      }}
      prefix={rest.prefix ?? "$"}
      invalid={rest.invalid || (text() !== "" && minor() === null)}
      hint={
        <Show when={minor() !== null}>
          <p class="m-0 text-muted" aria-live="polite">
            = <span class="nums">{formatMinorAmount(minor() ?? 0, currency())}</span>
          </p>
        </Show>
      }
    />
  );
}

export interface HoursInputProps
  extends Omit<TextFieldProps, "value" | "defaultValue" | "onChange" | "type"> {
  /** Integer minutes in. */
  value?: number | null;
  /** Integer minutes out; `null` while the text is not a duration. */
  onChange?: (minutes: number | null) => void;
}

/** Minutes in and out, typed as "4:06", "4.1" (hours) or "246m"; shown and announced as "4 h 06 min". */
export function HoursInput(props: HoursInputProps) {
  const [local, rest] = splitProps(props, ["value", "onChange"]);
  const [text, setText] = createSignal(
    local.value == null ? "" : `${Math.floor(local.value / 60)}:${String(local.value % 60).padStart(2, "0")}`,
  );
  const minutes = () => parseMinutes(text());
  return (
    <TextField
      {...rest}
      inputMode="decimal"
      value={text()}
      onChange={(v) => {
        setText(v);
        local.onChange?.(parseMinutes(v));
      }}
      suffix={rest.suffix ?? "h"}
      invalid={rest.invalid || (text() !== "" && minutes() === null)}
      hint={
        <Show when={minutes() !== null}>
          <p class="m-0 text-muted" aria-live="polite">
            = <span class="nums">{formatMinutes(minutes() ?? 0)}</span>
          </p>
        </Show>
      }
    />
  );
}
