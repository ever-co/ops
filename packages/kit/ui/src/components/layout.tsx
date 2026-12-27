// SPDX-License-Identifier: Apache-2.0
import type { JSX, ParentProps } from "solid-js";
import { children, Show, splitProps } from "solid-js";
import { Dynamic } from "solid-js/web";
import { cn } from "../lib/cn.ts";

export type HeadingLevel = 1 | 2 | 3 | 4 | 5 | 6;

export interface HeadingProps extends JSX.HTMLAttributes<HTMLHeadingElement> {
  level: HeadingLevel;
}

/** A heading whose level the caller chooses (cards sit at different depths of a page outline). */
export function Heading(props: HeadingProps) {
  const [local, rest] = splitProps(props, ["level", "children"]);
  return (
    <Dynamic component={`h${local.level}`} {...rest}>
      {local.children}
    </Dynamic>
  );
}

export interface ContainerProps extends JSX.HTMLAttributes<HTMLDivElement> {
  /** `public` = 1200 px marketing width; `app` = `--frame-max` (default). */
  width?: "public" | "app";
}

/** Page width with the frame gutter (logical padding). */
export function Container(props: ContainerProps) {
  const [local, rest] = splitProps(props, ["width", "class", "children"]);
  return (
    <div
      class={cn(
        "mx-auto w-full px-[var(--frame-gutter)]",
        local.width === "public" ? "max-w-[75rem]" : "max-w-[var(--frame-max)]",
        local.class,
      )}
      {...rest}
    >
      {local.children}
    </div>
  );
}

export interface SectionProps extends JSX.HTMLAttributes<HTMLElement> {
  title?: string;
  description?: string;
  headingLevel?: HeadingLevel;
}

/** A titled page section (`section` labelled by its heading). */
export function Section(props: SectionProps) {
  const [local, rest] = splitProps(props, [
    "title",
    "description",
    "headingLevel",
    "class",
    "children",
    "id",
  ]);
  const headingId = () => (local.id ? `${local.id}-title` : undefined);
  return (
    <section
      id={local.id}
      aria-labelledby={local.title ? headingId() : undefined}
      class={cn("flex flex-col gap-4", local.class)}
      {...rest}
    >
      <Show when={local.title}>
        <header class="flex flex-col gap-1">
          <Heading level={local.headingLevel ?? 2} id={headingId()} class="m-0 text-xl font-semibold text-fg">
            {local.title}
          </Heading>
          <Show when={local.description}>
            <p class="m-0 text-sm text-muted">{local.description}</p>
          </Show>
        </header>
      </Show>
      {local.children}
    </section>
  );
}

export interface PageHeaderProps {
  title: string;
  description?: string;
  /** Actions at the end of the header row (one primary button per view). */
  actions?: JSX.Element;
  /** Small text above the title (breadcrumb, area). */
  eyebrow?: JSX.Element;
  class?: string;
}

/** The page's H1 with its description and actions. */
export function PageHeader(props: PageHeaderProps) {
  // JSX props are resolved once: reading them twice would create the nodes twice (and break hydration).
  const eyebrow = children(() => props.eyebrow);
  const actions = children(() => props.actions);
  return (
    <header
      class={cn("flex flex-wrap items-end justify-between gap-4 border-b border-line pb-4", props.class)}
    >
      <div class="flex min-w-0 flex-col gap-1">
        <Show when={eyebrow()}>
          <div class="text-xs text-muted">{eyebrow()}</div>
        </Show>
        <h1 class="m-0 text-2xl font-semibold tracking-tight text-fg">{props.title}</h1>
        <Show when={props.description}>
          <p class="m-0 max-w-[var(--measure)] text-muted">{props.description}</p>
        </Show>
      </div>
      <Show when={actions()}>
        <div class="flex flex-wrap gap-2">{actions()}</div>
      </Show>
    </header>
  );
}

/** Long-form text at a readable measure. */
export function Prose(props: ParentProps<{ class?: string }>) {
  return (
    <div
      class={cn(
        "max-w-[var(--measure)] text-base leading-[var(--leading-loose)] text-fg [&_a]:text-link [&_p]:my-3",
        props.class,
      )}
    >
      {props.children}
    </div>
  );
}

export interface GridProps extends JSX.HTMLAttributes<HTMLDivElement> {
  /** Minimum column width before wrapping (default 18rem). */
  min?: "14rem" | "18rem" | "22rem";
  /** Render as a list (`ul`) — card grids are lists of articles. */
  list?: boolean;
}

const gridMin = {
  "14rem": "grid-cols-[repeat(auto-fill,minmax(min(14rem,100%),1fr))]",
  "18rem": "grid-cols-[repeat(auto-fill,minmax(min(18rem,100%),1fr))]",
  "22rem": "grid-cols-[repeat(auto-fill,minmax(min(22rem,100%),1fr))]",
} as const;

/** A responsive auto-fill grid (no fixed widths; one column at 375 px). */
export function Grid(props: GridProps) {
  const [local, rest] = splitProps(props, ["min", "list", "class", "children"]);
  return (
    <Dynamic
      component={(local.list ? "ul" : "div") as "div"}
      class={cn("m-0 grid list-none gap-4 p-0", gridMin[local.min ?? "18rem"], local.class)}
      {...rest}
    >
      {local.children}
    </Dynamic>
  );
}

/** Text only assistive technology reads. */
export function VisuallyHidden(props: ParentProps) {
  return <span class="sr-only">{props.children}</span>;
}
