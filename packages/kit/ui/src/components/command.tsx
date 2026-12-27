// SPDX-License-Identifier: Apache-2.0
import type { JSX } from "solid-js";
import { createMemo, createSignal, createUniqueId, For, onCleanup, onMount, Show } from "solid-js";
import { isServer } from "solid-js/web";
import { cn } from "../lib/cn.ts";
import { Button } from "./button.tsx";
import { Dialog } from "./overlay.tsx";

export interface CommandItem {
  value: string;
  label: string;
  group?: string;
  /** Extra words the filter matches ("engagement", "pause", …). */
  keywords?: string[];
  hint?: string;
}

export interface CommandProps {
  items: CommandItem[];
  onSelect: (value: string) => void;
  /** Placeholder and accessible name of the search box. */
  label?: string;
  /** `mod+k` (Ctrl+K / ⌘K) opens the palette (default true). */
  hotkey?: boolean;
  /** The trigger button's text (default "Search…"); null for no trigger (hotkey only). */
  triggerLabel?: string | null;
  open?: boolean;
  onOpenChange?: (open: boolean) => void;
}

/**
 * The command palette: a dialog with a WAI-ARIA combobox (input + listbox, `aria-activedescendant`),
 * filtered as you type, grouped, arrow keys + Enter, opened by `mod+k`. (Kobalte's Combobox renders
 * its list in a positioned popover, which does not fit inside a dialog; this follows the same pattern.)
 */
export function Command(props: CommandProps) {
  const [inner, setInner] = createSignal(false);
  const open = () => props.open ?? inner();
  const setOpen = (v: boolean) => {
    setInner(v);
    props.onOpenChange?.(v);
    if (!v) setQuery("");
  };
  const [query, setQuery] = createSignal("");
  const [active, setActive] = createSignal(0);
  const listId = createUniqueId();
  const filtered = createMemo(() => {
    const q = query().trim().toLowerCase();
    return props.items.filter(
      (i) =>
        !q ||
        i.label.toLowerCase().includes(q) ||
        (i.keywords ?? []).some((k) => k.toLowerCase().includes(q)),
    );
  });
  const groups = createMemo(() => {
    const out = new Map<string, Array<{ item: CommandItem; index: number }>>();
    filtered().forEach((item, index) => {
      const g = item.group ?? "";
      out.set(g, [...(out.get(g) ?? []), { item, index }]);
    });
    return [...out.entries()];
  });
  const optionId = (i: number) => `${listId}-o${i}`;
  const choose = (i: number) => {
    const item = filtered()[i];
    if (!item) return;
    setOpen(false);
    props.onSelect(item.value);
  };
  const onKeyDown = (e: KeyboardEvent) => {
    const n = filtered().length;
    if (e.key === "ArrowDown") {
      e.preventDefault();
      setActive((a) => (n === 0 ? 0 : (a + 1) % n));
    } else if (e.key === "ArrowUp") {
      e.preventDefault();
      setActive((a) => (n === 0 ? 0 : (a - 1 + n) % n));
    } else if (e.key === "Enter") {
      e.preventDefault();
      choose(active());
    }
  };

  onMount(() => {
    if (isServer || props.hotkey === false) return;
    const onHotkey = (e: KeyboardEvent) => {
      if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === "k") {
        e.preventDefault();
        setOpen(!open());
      }
    };
    document.addEventListener("keydown", onHotkey);
    onCleanup(() => document.removeEventListener("keydown", onHotkey));
  });

  const trigger = (): ((p: Record<string, unknown>) => JSX.Element) | undefined =>
    props.triggerLabel === null
      ? undefined
      : (p) => (
          <Button {...p} variant="secondary" size="sm" aria-keyshortcuts="Control+K Meta+K">
            {props.triggerLabel ?? "Search…"}
            <kbd class="font-sans text-xs text-muted">Ctrl K</kbd>
          </Button>
        );

  return (
    <Dialog title="Go to" open={open()} onOpenChange={setOpen} trigger={trigger()} size="md">
      <input
        type="text"
        role="combobox"
        aria-label={props.label ?? "Search pages and actions"}
        aria-expanded="true"
        aria-controls={listId}
        aria-autocomplete="list"
        aria-activedescendant={filtered().length > 0 ? optionId(active()) : undefined}
        placeholder={props.label ?? "Search pages and actions"}
        class="focus-ring h-10 w-full rounded-md border border-line-control bg-surface-2 px-3 text-base text-fg placeholder:text-faint"
        value={query()}
        onInput={(e) => {
          setQuery(e.currentTarget.value);
          setActive(0);
        }}
        onKeyDown={onKeyDown}
      />
      {/* WAI-ARIA combobox with a listbox popup: focus stays on the input, the active option is
          referenced by aria-activedescendant; options are reachable by pointer and by the input's keys. */}
      <div
        id={listId}
        role="listbox"
        aria-label="Results"
        class="flex max-h-80 flex-col gap-0.5 overflow-auto"
      >
        <Show
          when={filtered().length > 0}
          fallback={<p class="m-0 px-2 py-3 text-sm text-muted">No results</p>}
        >
          <For each={groups()}>
            {([group, entries]) => (
              // biome-ignore lint/a11y/useSemanticElements: an option group inside a listbox (no fieldset in a listbox)
              <div role="group" aria-label={group || "Results"}>
                <Show when={group}>
                  <div aria-hidden="true" class="px-2 pt-2 pb-1 text-xs font-medium text-muted">
                    {group}
                  </div>
                </Show>
                <For each={entries}>
                  {({ item, index }) => (
                    // biome-ignore lint/a11y/useKeyWithClickEvents: keys are handled on the combobox input (aria-activedescendant)
                    // biome-ignore lint/a11y/useFocusableInteractive: in the activedescendant pattern focus stays on the input; options are not tab stops
                    <div
                      id={optionId(index)}
                      role="option"
                      tabindex={-1}
                      aria-selected={index === active()}
                      class={cn(
                        "flex cursor-default items-center justify-between gap-3 rounded-sm px-2 py-1.5 text-sm",
                        index === active() && "bg-surface-2",
                      )}
                      onMouseMove={() => setActive(index)}
                      onClick={() => choose(index)}
                    >
                      <span>{item.label}</span>
                      <Show when={item.hint}>
                        <span class="text-xs text-muted">{item.hint}</span>
                      </Show>
                    </div>
                  )}
                </For>
              </div>
            )}
          </For>
        </Show>
      </div>
    </Dialog>
  );
}
