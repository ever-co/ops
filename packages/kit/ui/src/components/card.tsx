// SPDX-License-Identifier: Apache-2.0
import { cva } from "class-variance-authority";
import type { JSX } from "solid-js";
import { children, Show, splitProps } from "solid-js";
import { Dynamic } from "solid-js/web";
import { cn } from "../lib/cn.ts";

export const cardVariants = cva("flex flex-col rounded-lg border border-line bg-surface text-fg shadow-1", {
  variants: {
    padding: { none: "p-0", sm: "gap-3 p-3", md: "gap-4 p-4", lg: "gap-4 p-6" },
    interactive: {
      true: "motion-safe:transition-[box-shadow,border-color] hover:border-line-hover hover:shadow-2",
      false: "",
    },
  },
  defaultVariants: { padding: "lg", interactive: false },
});

export interface CardProps extends JSX.HTMLAttributes<HTMLElement> {
  padding?: "none" | "sm" | "md" | "lg";
  /** Hover lift for cards that are links or open something. */
  interactive?: boolean;
  /** Element (default `div`; `article` for self-contained items, `section` for page regions). */
  as?: "div" | "article" | "section" | "li" | "figure";
  header?: JSX.Element;
  footer?: JSX.Element;
}

/** A surface card with optional header and footer slots. */
export function Card(props: CardProps) {
  const [local, rest] = splitProps(props, [
    "padding",
    "interactive",
    "as",
    "header",
    "footer",
    "class",
    "children",
  ]);
  // JSX slots are resolved once: reading them twice would create the nodes twice (and break hydration).
  const header = children(() => local.header);
  const footer = children(() => local.footer);
  return (
    <Dynamic
      component={local.as ?? "div"}
      class={cn(cardVariants({ padding: local.padding, interactive: local.interactive }), local.class)}
      {...rest}
    >
      <Show when={header()}>
        <div class="flex flex-col gap-1">{header()}</div>
      </Show>
      {local.children}
      <Show when={footer()}>
        <div class="mt-auto flex flex-wrap items-center gap-2 border-t border-line pt-3">{footer()}</div>
      </Show>
    </Dynamic>
  );
}
