// SPDX-License-Identifier: Apache-2.0
import * as KDialog from "@kobalte/core/dialog";
import * as KHoverCard from "@kobalte/core/hover-card";
import * as KPopover from "@kobalte/core/popover";
import * as KTooltip from "@kobalte/core/tooltip";
import type { JSX } from "solid-js";
import { children, Show } from "solid-js";
import { cn } from "../lib/cn.ts";

const panel = "bg-popover text-fg border border-line shadow-[var(--shadow-pop)]";
const closeIcon = (
  <svg aria-hidden="true" viewBox="0 0 24 24" class="size-4 fill-none stroke-current stroke-2">
    <path d="M18 6 6 18M6 6l12 12" />
  </svg>
);

type Placement =
  "top" | "bottom" | "left" | "right" | "top-start" | "top-end" | "bottom-start" | "bottom-end";

export interface DialogProps {
  /** The dialog's accessible name (its heading). */
  title: string;
  description?: JSX.Element;
  /** The element that opens it (a Button); omit for a dialog driven by `open`. */
  trigger?: (props: Record<string, unknown>) => JSX.Element;
  open?: boolean;
  defaultOpen?: boolean;
  onOpenChange?: (open: boolean) => void;
  size?: "sm" | "md" | "lg";
  /** Escape and an outside click close it (default true); false for steps that must be finished. */
  dismissible?: boolean;
  /** The action row (one primary button). */
  footer?: JSX.Element;
  children?: JSX.Element;
  class?: string;
}

const dialogSizes = { sm: "max-w-sm", md: "max-w-lg", lg: "max-w-2xl" } as const;

/** The action row, resolved only when the dialog content exists (never during a closed SSR/hydration). */
function Footer(props: { footer?: JSX.Element }) {
  const footer = children(() => props.footer);
  return (
    <Show when={footer()}>
      <div class="flex flex-wrap justify-end gap-2 border-t border-line pt-4">{footer()}</div>
    </Show>
  );
}

function Frame(props: { kind: "dialog" | "sheet-start" | "sheet-end" | "drawer"; p: DialogProps }) {
  const placement = {
    dialog: cn(
      "fixed inset-x-4 top-[10vh] mx-auto max-h-[80vh] w-auto rounded-lg",
      dialogSizes[props.p.size ?? "md"],
    ),
    "sheet-start": "fixed inset-y-0 start-0 h-full w-[min(26rem,100vw)] rounded-e-lg",
    "sheet-end": "fixed inset-y-0 end-0 h-full w-[min(26rem,100vw)] rounded-s-lg",
    drawer: "fixed inset-x-0 bottom-0 max-h-[85vh] rounded-t-lg",
  }[props.kind];
  return (
    <KDialog.Root
      open={props.p.open}
      defaultOpen={props.p.defaultOpen}
      onOpenChange={props.p.onOpenChange}
      modal
    >
      <Show when={props.p.trigger}>{(t) => <KDialog.Trigger as={t()} />}</Show>
      <KDialog.Portal>
        <KDialog.Overlay class="fixed inset-0 z-40 bg-[color-mix(in_srgb,var(--bg)_70%,transparent)] motion-safe:backdrop-blur-sm" />
        <KDialog.Content
          class={cn(
            "z-50 flex flex-col gap-4 overflow-auto p-5 outline-none",
            panel,
            placement,
            props.p.class,
          )}
          onEscapeKeyDown={(e) => {
            if (props.p.dismissible === false) e.preventDefault();
          }}
          onPointerDownOutside={(e) => {
            if (props.p.dismissible === false) e.preventDefault();
          }}
          onInteractOutside={(e) => {
            if (props.p.dismissible === false) e.preventDefault();
          }}
        >
          <div class="flex items-start justify-between gap-4">
            <div class="flex flex-col gap-1">
              <KDialog.Title class="m-0 text-lg font-semibold text-fg">{props.p.title}</KDialog.Title>
              <Show when={props.p.description}>
                <KDialog.Description class="m-0 text-sm text-muted">
                  {props.p.description}
                </KDialog.Description>
              </Show>
            </div>
            <Show when={props.p.dismissible !== false}>
              <KDialog.CloseButton
                class="focus-ring grid size-8 shrink-0 place-items-center rounded-md text-muted hover:bg-surface-2 hover:text-fg"
                aria-label="Close"
              >
                {closeIcon}
              </KDialog.CloseButton>
            </Show>
          </div>
          <div class="flex flex-col gap-3 text-sm">{props.p.children}</div>
          <Footer footer={props.p.footer} />
        </KDialog.Content>
      </KDialog.Portal>
    </KDialog.Root>
  );
}

/** A modal dialog (Kobalte Dialog: focus trap, `aria-labelledby` = title, Escape closes unless not dismissible). */
export function Dialog(props: DialogProps) {
  return <Frame kind="dialog" p={props} />;
}

/** A side panel on the logical start or end edge (follows the writing direction). */
export function Sheet(props: DialogProps & { side?: "start" | "end" }) {
  return <Frame kind={props.side === "start" ? "sheet-start" : "sheet-end"} p={props} />;
}

/** A bottom drawer (mobile). */
export function Drawer(props: DialogProps) {
  return <Frame kind="drawer" p={props} />;
}

export interface PopoverProps {
  trigger: (props: Record<string, unknown>) => JSX.Element;
  title?: string;
  placement?: Placement;
  offset?: number;
  children: JSX.Element;
  class?: string;
}

/** Non-modal content anchored to a trigger (Kobalte Popover; Escape and outside click close). */
export function Popover(props: PopoverProps) {
  return (
    <KPopover.Root placement={props.placement ?? "bottom-start"} gutter={props.offset ?? 6}>
      <KPopover.Trigger as={props.trigger} />
      <KPopover.Portal>
        <KPopover.Content class={cn("z-50 max-w-xs rounded-md p-3 text-sm outline-none", panel, props.class)}>
          <Show when={props.title}>
            <KPopover.Title class="m-0 mb-1 font-semibold">{props.title}</KPopover.Title>
          </Show>
          {props.children}
        </KPopover.Content>
      </KPopover.Portal>
    </KPopover.Root>
  );
}

export interface TooltipProps {
  /** A focusable trigger (a Button, IconButton, link). */
  trigger: (props: Record<string, unknown>) => JSX.Element;
  content: JSX.Element;
  placement?: Placement;
  class?: string;
}

/**
 * A short supplementary hint on hover and keyboard focus (300 ms delay). Never the only place for
 * essential information (ui-kit-spec §3).
 */
export function Tooltip(props: TooltipProps) {
  return (
    <KTooltip.Root openDelay={300} closeDelay={100} placement={props.placement ?? "top"} gutter={6}>
      <KTooltip.Trigger as={props.trigger} />
      <KTooltip.Portal>
        <KTooltip.Content class={cn("z-50 max-w-xs rounded-md px-2 py-1 text-xs", panel, props.class)}>
          {props.content}
        </KTooltip.Content>
      </KTooltip.Portal>
    </KTooltip.Root>
  );
}

export interface HoverCardProps {
  /** A link (the card previews what it points to). */
  trigger: (props: Record<string, unknown>) => JSX.Element;
  children: JSX.Element;
  placement?: Placement;
  class?: string;
}

/** A preview card on hover / focus of a link; the link itself stays the way to the content. */
export function HoverCard(props: HoverCardProps) {
  return (
    <KHoverCard.Root
      openDelay={300}
      closeDelay={150}
      placement={props.placement ?? "bottom-start"}
      gutter={6}
    >
      <KHoverCard.Trigger as={props.trigger} />
      <KHoverCard.Portal>
        <KHoverCard.Content class={cn("z-50 w-72 rounded-lg p-4 text-sm", panel, props.class)}>
          {props.children}
        </KHoverCard.Content>
      </KHoverCard.Portal>
    </KHoverCard.Root>
  );
}
