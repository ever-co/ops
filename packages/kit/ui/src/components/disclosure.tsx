// SPDX-License-Identifier: Apache-2.0
import * as KAccordion from "@kobalte/core/accordion";
import * as KTabs from "@kobalte/core/tabs";
import * as KToast from "@kobalte/core/toast";
import type { JSX } from "solid-js";
import { For, Show } from "solid-js";
import { Dynamic } from "solid-js/web";
import { cn } from "../lib/cn.ts";

export interface TabItem {
  value: string;
  label: JSX.Element;
  content: JSX.Element;
  disabled?: boolean;
}

export interface TabsProps {
  /** The tab list's accessible name. */
  label: string;
  items: TabItem[];
  value?: string;
  defaultValue?: string;
  onChange?: (value: string) => void;
  orientation?: "horizontal" | "vertical";
  variant?: "line" | "pill";
  class?: string;
}

/** Tabs (Kobalte Tabs: `tablist` / `tab` / `tabpanel`, arrow keys, one tab stop). */
export function Tabs(props: TabsProps) {
  const vertical = () => props.orientation === "vertical";
  const pill = () => props.variant === "pill";
  return (
    <KTabs.Root
      value={props.value}
      defaultValue={props.defaultValue ?? props.items[0]?.value}
      onChange={props.onChange}
      orientation={props.orientation}
      class={cn("flex gap-4", vertical() ? "flex-row" : "flex-col", props.class)}
    >
      <KTabs.List
        aria-label={props.label}
        class={cn(
          "relative flex",
          vertical() ? "flex-col gap-1" : "gap-1 overflow-x-auto",
          pill()
            ? "rounded-md bg-surface-2 p-1"
            : vertical()
              ? "border-e border-line pe-2"
              : "border-b border-line",
        )}
      >
        <For each={props.items}>
          {(t) => (
            <KTabs.Trigger
              value={t.value}
              disabled={t.disabled}
              class={cn(
                "focus-ring rounded-sm px-3 py-1.5 text-sm font-medium whitespace-nowrap text-muted hover:text-fg data-[disabled]:opacity-50 data-[selected]:text-fg",
                pill() && "data-[selected]:bg-surface data-[selected]:shadow-1",
              )}
            >
              {t.label}
            </KTabs.Trigger>
          )}
        </For>
        <Show when={!pill() && !vertical()}>
          <KTabs.Indicator class="absolute bottom-0 h-0.5 bg-fg motion-safe:transition-all" />
        </Show>
      </KTabs.List>
      <For each={props.items}>
        {(t) => (
          <KTabs.Content value={t.value} class="focus-ring min-w-0 flex-1 rounded-sm">
            {t.content}
          </KTabs.Content>
        )}
      </For>
    </KTabs.Root>
  );
}

export interface AccordionItem {
  value: string;
  title: JSX.Element;
  content: JSX.Element;
  disabled?: boolean;
}

export interface AccordionProps {
  items: AccordionItem[];
  /** Several sections open at once. */
  multiple?: boolean;
  /** The open section can be closed again (default true). */
  collapsible?: boolean;
  defaultValue?: string[];
  /** Heading level of each section's header (default 3). */
  headingLevel?: 2 | 3 | 4 | 5 | 6;
  class?: string;
}

/** Collapsible sections; each header is a real heading containing the toggle button. */
export function Accordion(props: AccordionProps) {
  return (
    <KAccordion.Root
      multiple={props.multiple}
      collapsible={props.collapsible ?? true}
      defaultValue={props.defaultValue}
      class={cn("flex flex-col divide-y divide-line rounded-md border border-line", props.class)}
    >
      <For each={props.items}>
        {(i) => (
          <KAccordion.Item value={i.value} disabled={i.disabled}>
            <KAccordion.Header
              as={(p: Record<string, unknown>) => (
                <Dynamic component={`h${props.headingLevel ?? 3}`} {...p} class="m-0" />
              )}
            >
              <KAccordion.Trigger class="focus-ring group flex w-full items-center justify-between gap-3 rounded-sm px-4 py-3 text-start text-sm font-medium text-fg hover:bg-surface-2">
                {i.title}
                <svg
                  aria-hidden="true"
                  viewBox="0 0 24 24"
                  class="size-4 shrink-0 fill-none stroke-current stroke-2 text-muted motion-safe:transition-transform group-data-[expanded]:rotate-180"
                >
                  <path d="m6 9 6 6 6-6" />
                </svg>
              </KAccordion.Trigger>
            </KAccordion.Header>
            <KAccordion.Content class="px-4 pb-4 text-sm text-fg">{i.content}</KAccordion.Content>
          </KAccordion.Item>
        )}
      </For>
    </KAccordion.Root>
  );
}

export type ToastVariant = "info" | "success" | "warning" | "danger";

const toastTone: Record<ToastVariant, string> = {
  info: "border-line",
  success: "border-ok",
  warning: "border-warn-fg",
  danger: "border-danger-fg",
};

/** The polite live region toasts appear in; render once per app (bottom end corner). */
export function Toaster() {
  return (
    <KToast.Region aria-label="Notifications" duration={6000} swipeDirection="right">
      <KToast.List class="fixed end-4 bottom-4 z-50 m-0 flex w-[min(24rem,calc(100vw-2rem))] list-none flex-col gap-2 p-0" />
    </KToast.Region>
  );
}

export interface ToastOptions {
  title: string;
  description?: string;
  variant?: ToastVariant;
  /** One action, e.g. "Undo". */
  action?: { label: string; onClick: () => void };
  /** Milliseconds; default 6000. */
  duration?: number;
}

/** Shows a toast in the `<Toaster />` region; returns its id. */
export function showToast(o: ToastOptions): number {
  return KToast.toaster.show((p) => (
    <KToast.Root
      toastId={p.toastId}
      duration={o.duration}
      class={cn(
        "flex items-start gap-3 rounded-md border border-s-4 bg-popover p-3 text-sm text-fg shadow-[var(--shadow-pop)]",
        toastTone[o.variant ?? "info"],
      )}
    >
      <div class="flex min-w-0 flex-1 flex-col gap-0.5">
        <KToast.Title class="font-semibold">{o.title}</KToast.Title>
        <Show when={o.description}>
          <KToast.Description class="text-muted">{o.description}</KToast.Description>
        </Show>
      </div>
      <Show when={o.action}>
        {(a) => (
          <button
            type="button"
            class="focus-ring rounded-sm text-sm font-medium text-link underline"
            onClick={() => {
              a().onClick();
              KToast.toaster.dismiss(p.toastId);
            }}
          >
            {a().label}
          </button>
        )}
      </Show>
      <KToast.CloseButton
        class="focus-ring grid size-6 place-items-center rounded-sm text-muted hover:text-fg"
        aria-label="Dismiss"
      >
        <svg aria-hidden="true" viewBox="0 0 24 24" class="size-3.5 fill-none stroke-current stroke-2">
          <path d="M18 6 6 18M6 6l12 12" />
        </svg>
      </KToast.CloseButton>
    </KToast.Root>
  ));
}
