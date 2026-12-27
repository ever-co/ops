// SPDX-License-Identifier: Apache-2.0
import * as KContextMenu from "@kobalte/core/context-menu";
import * as KDropdownMenu from "@kobalte/core/dropdown-menu";
import type { JSX } from "solid-js";
import { For, Match, Show, Switch as SolidSwitch } from "solid-js";
import { cn } from "../lib/cn.ts";

/** One entry of a menu (data-driven: the kit renders Kobalte's parts with its styles). */
export type MenuEntry =
  | {
      kind: "item";
      label: string;
      onSelect?: () => void;
      shortcut?: string;
      disabled?: boolean;
      danger?: boolean;
    }
  | {
      kind: "checkbox";
      label: string;
      checked: boolean;
      onChange: (checked: boolean) => void;
      disabled?: boolean;
    }
  | {
      kind: "radio";
      label: string;
      value: string;
      options: Array<{ value: string; label: string }>;
      onChange: (value: string) => void;
    }
  | { kind: "separator" }
  | { kind: "group"; label: string; items: MenuEntry[] };

const content =
  "z-50 min-w-48 rounded-md border border-line bg-popover p-1 text-fg shadow-[var(--shadow-pop)] outline-none";
const item =
  "relative flex cursor-default items-center justify-between gap-4 rounded-sm py-1.5 ps-7 pe-2 text-sm outline-none select-none data-[highlighted]:bg-surface-2 data-[disabled]:opacity-50";
const tick = (
  <svg aria-hidden="true" viewBox="0 0 24 24" class="size-3.5 fill-none stroke-current stroke-[3]">
    <path d="M20 6 9 17l-5-5" />
  </svg>
);

type Parts = typeof KDropdownMenu;

function Entries(props: { entries: MenuEntry[]; K: Parts }) {
  const K = props.K;
  return (
    <For each={props.entries}>
      {(e) => (
        <SolidSwitch>
          <Match when={e.kind === "item" && e}>
            {(x) => (
              <K.Item
                class={cn(item, x().danger && "text-danger-fg")}
                aria-keyshortcuts={x().shortcut}
                disabled={x().disabled}
                onSelect={() => x().onSelect?.()}
              >
                {/* The shortcut sits inside the label: the accessible name contains all visible text (WCAG 2.5.3). */}
                <K.ItemLabel class="flex flex-1 items-center justify-between gap-4">
                  {x().label}
                  <Show when={x().shortcut}>
                    <kbd class="font-sans text-xs text-muted">{x().shortcut}</kbd>
                  </Show>
                </K.ItemLabel>
              </K.Item>
            )}
          </Match>
          <Match when={e.kind === "checkbox" && e}>
            {(x) => (
              <K.CheckboxItem
                class={item}
                checked={x().checked}
                onChange={x().onChange}
                disabled={x().disabled}
              >
                <K.ItemIndicator class="absolute start-2 inline-flex">{tick}</K.ItemIndicator>
                <K.ItemLabel>{x().label}</K.ItemLabel>
              </K.CheckboxItem>
            )}
          </Match>
          <Match when={e.kind === "radio" && e}>
            {(x) => (
              <K.RadioGroup value={x().value} onChange={x().onChange} aria-label={x().label}>
                <div aria-hidden="true" class="px-2 py-1 text-xs font-medium text-muted">
                  {x().label}
                </div>
                <For each={x().options}>
                  {(o) => (
                    <K.RadioItem class={item} value={o.value}>
                      <K.ItemIndicator class="absolute start-2.5 inline-flex">
                        <span class="size-2 rounded-full bg-fg" />
                      </K.ItemIndicator>
                      <K.ItemLabel>{o.label}</K.ItemLabel>
                    </K.RadioItem>
                  )}
                </For>
              </K.RadioGroup>
            )}
          </Match>
          <Match when={e.kind === "separator"}>
            <K.Separator class="my-1 h-px border-0 bg-line" />
          </Match>
          <Match when={e.kind === "group" && e}>
            {(x) => (
              <K.Group>
                <K.GroupLabel class="px-2 py-1 text-xs font-medium text-muted">{x().label}</K.GroupLabel>
                <Entries entries={x().items} K={K} />
              </K.Group>
            )}
          </Match>
        </SolidSwitch>
      )}
    </For>
  );
}

export interface DropdownMenuProps {
  /** The button that opens the menu (e.g. an IconButton "More actions"). */
  trigger: (props: Record<string, unknown>) => JSX.Element;
  entries: MenuEntry[];
  placement?: "bottom-start" | "bottom-end" | "top-start" | "top-end";
}

/**
 * A menu of actions behind a button (Kobalte DropdownMenu: arrow keys, typeahead, Escape). Non-modal:
 * focus moves into the menu and returns to the button, but the page is not hidden from assistive
 * technology (a modal menu's focus-trap sentinels and `aria-hidden` page fail axe).
 */
export function DropdownMenu(props: DropdownMenuProps) {
  return (
    <KDropdownMenu.Root placement={props.placement ?? "bottom-end"} gutter={4} modal={false}>
      <KDropdownMenu.Trigger as={props.trigger} />
      <KDropdownMenu.Portal>
        <KDropdownMenu.Content class={content}>
          <Entries entries={props.entries} K={KDropdownMenu} />
        </KDropdownMenu.Content>
      </KDropdownMenu.Portal>
    </KDropdownMenu.Root>
  );
}

export interface ContextMenuProps {
  /** The area that opens the menu on right click / long press / the context-menu key. */
  children: JSX.Element;
  entries: MenuEntry[];
  class?: string;
}

/** A right-click menu over an area; the same actions must also be reachable another way. */
export function ContextMenu(props: ContextMenuProps) {
  return (
    <KContextMenu.Root modal={false}>
      <KContextMenu.Trigger class={props.class}>{props.children}</KContextMenu.Trigger>
      <KContextMenu.Portal>
        <KContextMenu.Content class={content}>
          <Entries entries={props.entries} K={KContextMenu as unknown as Parts} />
        </KContextMenu.Content>
      </KContextMenu.Portal>
    </KContextMenu.Root>
  );
}
