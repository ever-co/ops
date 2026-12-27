// SPDX-License-Identifier: Apache-2.0
import type { JSX } from "solid-js";
import { children, For, Show } from "solid-js";
import { Dynamic } from "solid-js/web";
import { cn } from "../lib/cn.ts";
import { formatMinutes } from "../lib/time.ts";
import { Badge, type BadgeVariant } from "./badge.tsx";
import { Button } from "./button.tsx";

// ── Table / DataTable / Pagination ────────────────────────────────────────────────────────────────

export interface Column<Row> {
  key: string;
  header: string;
  /** Cell content (default: `String(row[key])`). */
  cell?: (row: Row) => JSX.Element;
  /** Sortable by this column (the caller sorts; the table shows and announces the state). */
  sortable?: boolean;
  align?: "start" | "end";
  /** The row's header cell (`th scope="row"`), usually the name column. */
  rowHeader?: boolean;
  class?: string;
}

export type SortState = { key: string; direction: "ascending" | "descending" } | null;

export interface DataTableProps<Row> {
  /** The table's caption (its accessible name); visually hidden with `captionHidden`. */
  caption: string;
  captionHidden?: boolean;
  columns: Column<Row>[];
  rows: Row[];
  rowKey: (row: Row) => string;
  sort?: SortState;
  onSortChange?: (sort: SortState) => void;
  /** Per-row actions (rendered in a last "Actions" column). */
  rowActions?: (row: Row) => JSX.Element;
  /** Shown instead of the body when there are no rows. */
  empty?: JSX.Element;
  /** Header stays visible while the body scrolls (inside a scrolling parent). */
  stickyHeader?: boolean;
  /** Under the table: cursor pagination. */
  footer?: JSX.Element;
  class?: string;
}

/**
 * A real `<table>` with a caption, `scope`d headers, sortable headers (`aria-sort` + a button), row
 * actions, an empty state and room for cursor pagination. Scrolls horizontally inside its own
 * keyboard-reachable region on narrow screens.
 */
export function DataTable<Row>(props: DataTableProps<Row>) {
  const footer = children(() => props.footer);
  const toggle = (key: string) => {
    const s = props.sort;
    const next: SortState =
      s?.key === key && s.direction === "ascending"
        ? { key, direction: "descending" }
        : { key, direction: "ascending" };
    props.onSortChange?.(next);
  };
  return (
    <div class={cn("flex flex-col gap-3", props.class)}>
      <section
        class="focus-ring overflow-x-auto rounded-md border border-line"
        // biome-ignore lint/a11y/noNoninteractiveTabindex: a region that scrolls must take keyboard focus
        tabindex="0"
        aria-label={props.caption}
      >
        <table class="w-full border-collapse text-sm">
          <caption class={cn("px-3 py-2 text-start font-medium text-fg", props.captionHidden && "sr-only")}>
            {props.caption}
          </caption>
          <thead class={cn("bg-surface-2", props.stickyHeader && "sticky top-0 z-10")}>
            <tr>
              <For each={props.columns}>
                {(c) => (
                  <th
                    scope="col"
                    aria-sort={
                      props.sort?.key === c.key ? props.sort.direction : c.sortable ? "none" : undefined
                    }
                    class={cn(
                      "h-10 border-b border-line px-3 font-medium whitespace-nowrap text-muted",
                      c.align === "end" ? "text-end" : "text-start",
                    )}
                  >
                    <Show when={c.sortable} fallback={c.header}>
                      <button
                        type="button"
                        class="focus-ring inline-flex items-center gap-1 rounded-sm hover:text-fg"
                        onClick={() => toggle(c.key)}
                      >
                        {c.header}
                        <span aria-hidden="true" class="text-xs">
                          {props.sort?.key === c.key
                            ? props.sort.direction === "ascending"
                              ? "▲"
                              : "▼"
                            : "↕"}
                        </span>
                      </button>
                    </Show>
                  </th>
                )}
              </For>
              <Show when={props.rowActions}>
                <th scope="col" class="h-10 border-b border-line px-3 text-end font-medium text-muted">
                  Actions
                </th>
              </Show>
            </tr>
          </thead>
          <tbody>
            <Show
              when={props.rows.length > 0}
              fallback={
                <tr>
                  <td colSpan={props.columns.length + (props.rowActions ? 1 : 0)} class="p-0">
                    {props.empty ?? <EmptyState title="Nothing here yet" />}
                  </td>
                </tr>
              }
            >
              <For each={props.rows}>
                {(row) => (
                  <tr
                    class="border-b border-line last:border-b-0 hover:bg-surface-2"
                    data-row={props.rowKey(row)}
                  >
                    <For each={props.columns}>
                      {(c) => (
                        <Dynamic
                          component={c.rowHeader ? "th" : "td"}
                          scope={c.rowHeader ? "row" : undefined}
                          class={cn(
                            "h-10 px-3 py-2 align-middle",
                            c.rowHeader ? "font-medium text-fg" : "text-fg",
                            c.align === "end" ? "nums text-end" : "text-start",
                            c.class,
                          )}
                        >
                          {c.cell ? c.cell(row) : String((row as Record<string, unknown>)[c.key] ?? "")}
                        </Dynamic>
                      )}
                    </For>
                    <Show when={props.rowActions}>
                      {(actions) => <td class="px-3 py-2 text-end whitespace-nowrap">{actions()(row)}</td>}
                    </Show>
                  </tr>
                )}
              </For>
            </Show>
          </tbody>
        </table>
      </section>
      <Show when={footer()}>{footer()}</Show>
    </div>
  );
}

/** The kit's plain table is the DataTable without sorting or actions. */
export const Table = DataTable;

export interface PaginationProps {
  /** A next cursor exists → "Load more" (cursor pagination, api-spec). */
  hasMore: boolean;
  onLoadMore: () => void;
  loading?: boolean;
  /** "Showing 25 of 140" when the total is known. */
  shown?: number;
  total?: number;
  label?: string;
  class?: string;
}

/** Cursor pagination: one "Load more" button and a polite count. */
export function Pagination(props: PaginationProps) {
  return (
    <nav
      aria-label={props.label ?? "Pagination"}
      class={cn("flex flex-wrap items-center justify-between gap-3", props.class)}
    >
      <p class="m-0 text-sm text-muted" aria-live="polite">
        <Show when={props.shown !== undefined}>
          Showing <span class="nums">{props.shown}</span>
          <Show when={props.total !== undefined}>
            {" "}
            of <span class="nums">{props.total}</span>
          </Show>
        </Show>
      </p>
      <Show when={props.hasMore}>
        <Button variant="secondary" size="sm" loading={props.loading} onClick={props.onLoadMore}>
          Load more
        </Button>
      </Show>
    </nav>
  );
}

// ── TimeLogTable (human engagements) ────────────────────────────────────────────────────────

export type TimeLogStatus = "pending" | "approved" | "disputed" | "reported";

const STATUS: Record<TimeLogStatus, { label: string; variant: BadgeVariant }> = {
  pending: { label: "Pending", variant: "warning" },
  approved: { label: "Approved", variant: "success" },
  disputed: { label: "Disputed", variant: "danger" },
  reported: { label: "Reported", variant: "info" },
};

export interface TimeLogRow {
  id: string;
  person: string;
  /** ISO 8601 start and end. */
  from: string;
  to: string;
  minutes: number;
  description: string;
  taskRef?: { label: string; href?: string };
  evidence?: Array<{ label: string; href: string }>;
  status: TimeLogStatus;
}

export interface TimeLogTableProps {
  caption: string;
  rows: TimeLogRow[];
  /** The organization's time zone for the times (default UTC). */
  timeZone?: string;
  onApprove?: (id: string) => void;
  onDispute?: (id: string) => void;
  /** No approve / dispute actions (staff support view, provider view). */
  readOnly?: boolean;
  class?: string;
}

function timeRange(from: string, to: string, timeZone: string): string {
  const day = new Intl.DateTimeFormat("en-GB", {
    weekday: "short",
    day: "numeric",
    month: "short",
    timeZone,
  });
  const time = new Intl.DateTimeFormat("en-GB", { hour: "2-digit", minute: "2-digit", timeZone });
  return `${day.format(new Date(from))}, ${time.format(new Date(from))}–${time.format(new Date(to))}`;
}

/** Monday 00:00 (UTC) of the ISO week of a date: the subtotal key. */
function weekOf(iso: string): string {
  const d = new Date(iso);
  const monday = new Date(
    Date.UTC(d.getUTCFullYear(), d.getUTCMonth(), d.getUTCDate() - ((d.getUTCDay() + 6) % 7)),
  );
  return monday.toISOString().slice(0, 10);
}

/**
 * A human's time logs: when, minutes, what, task and evidence, the status as text (Pending /
 * Approved / Disputed / Reported — "Reported" = sent in a usage report or statement), approve /
 * dispute per pending row, and a subtotal row per week.
 */
export function TimeLogTable(props: TimeLogTableProps) {
  const tz = () => props.timeZone ?? "UTC";
  const weeks = () => {
    const groups = new Map<string, TimeLogRow[]>();
    for (const r of props.rows) groups.set(weekOf(r.from), [...(groups.get(weekOf(r.from)) ?? []), r]);
    return [...groups.entries()];
  };
  const actions = () => !props.readOnly && (props.onApprove || props.onDispute);
  const cols = () => 6 + (actions() ? 1 : 0);
  return (
    <section
      class={cn("focus-ring overflow-x-auto rounded-md border border-line", props.class)}
      // biome-ignore lint/a11y/noNoninteractiveTabindex: a region that scrolls must take keyboard focus
      tabindex="0"
      aria-label={props.caption}
    >
      <table class="w-full border-collapse text-sm">
        <caption class="px-3 py-2 text-start font-medium text-fg">{props.caption}</caption>
        <thead class="bg-surface-2">
          <tr>
            <For each={["When", "Person", "Time", "What", "Task and evidence", "Status"]}>
              {(h) => (
                <th
                  scope="col"
                  class={cn(
                    "h-10 border-b border-line px-3 font-medium whitespace-nowrap text-muted",
                    h === "Time" ? "text-end" : "text-start",
                  )}
                >
                  {h}
                </th>
              )}
            </For>
            <Show when={actions()}>
              <th scope="col" class="h-10 border-b border-line px-3 text-end font-medium text-muted">
                Actions
              </th>
            </Show>
          </tr>
        </thead>
        <For each={weeks()}>
          {([week, rows]) => (
            <tbody>
              <For each={rows}>
                {(r) => (
                  <tr class="border-b border-line" data-log={r.id}>
                    <td class="px-3 py-2 whitespace-nowrap">
                      <time datetime={r.from}>{timeRange(r.from, r.to, tz())}</time>
                    </td>
                    <th scope="row" class="px-3 py-2 text-start font-medium whitespace-nowrap">
                      {r.person}
                    </th>
                    <td class="nums px-3 py-2 text-end whitespace-nowrap">{formatMinutes(r.minutes)}</td>
                    <td class="min-w-48 px-3 py-2">{r.description}</td>
                    <td class="px-3 py-2">
                      <div class="flex flex-col gap-0.5">
                        <Show when={r.taskRef}>
                          {(t) => (
                            <Show when={t().href} fallback={<span>{t().label}</span>}>
                              {(href) => (
                                <a href={href()} class="focus-ring rounded-sm text-link">
                                  {t().label}
                                </a>
                              )}
                            </Show>
                          )}
                        </Show>
                        <For each={r.evidence}>
                          {(e) => (
                            <a href={e.href} class="focus-ring rounded-sm text-xs text-link">
                              {e.label}
                            </a>
                          )}
                        </For>
                      </div>
                    </td>
                    <td class="px-3 py-2">
                      <Badge variant={STATUS[r.status].variant}>{STATUS[r.status].label}</Badge>
                    </td>
                    <Show when={actions()}>
                      <td class="px-3 py-2 text-end whitespace-nowrap">
                        <Show when={r.status === "pending"}>
                          <span class="inline-flex gap-2">
                            <Show when={props.onApprove}>
                              <Button
                                size="sm"
                                onClick={() => props.onApprove?.(r.id)}
                                aria-label={`Approve ${r.person}, ${timeRange(r.from, r.to, tz())}`}
                              >
                                Approve
                              </Button>
                            </Show>
                            <Show when={props.onDispute}>
                              <Button
                                size="sm"
                                variant="secondary"
                                onClick={() => props.onDispute?.(r.id)}
                                aria-label={`Dispute ${r.person}, ${timeRange(r.from, r.to, tz())}`}
                              >
                                Dispute
                              </Button>
                            </Show>
                          </span>
                        </Show>
                      </td>
                    </Show>
                  </tr>
                )}
              </For>
              <tr class="bg-surface-2" data-week={week}>
                <th scope="row" colSpan={2} class="px-3 py-2 text-start font-medium text-muted">
                  Week of{" "}
                  {new Intl.DateTimeFormat("en-GB", {
                    day: "numeric",
                    month: "short",
                    timeZone: "UTC",
                  }).format(new Date(week))}
                </th>
                <td class="nums px-3 py-2 text-end font-semibold whitespace-nowrap">
                  {formatMinutes(rows.reduce((s, r) => s + r.minutes, 0))}
                </td>
                <td colSpan={cols() - 3} />
              </tr>
            </tbody>
          )}
        </For>
      </table>
    </section>
  );
}

// ── CompareTable ──────────────────────────────────────────────────────────────────────────────────

export interface CompareTableProps {
  caption: string;
  /** Column headers (e.g. tiers); the first column holds the row labels. */
  columns: string[];
  rows: Array<{ label: string; values: JSX.Element[] }>;
  /** Index into `columns` to emphasise. */
  highlightColumn?: number;
  class?: string;
}

/** A comparison: a real table with `scope` on wide screens, stacked cards on narrow ones. */
export function CompareTable(props: CompareTableProps) {
  return (
    <div class={props.class}>
      <table class="hidden w-full border-collapse text-sm md:table">
        <caption class="px-3 py-2 text-start font-medium text-fg">{props.caption}</caption>
        <thead>
          <tr>
            <td class="border-b border-line" />
            <For each={props.columns}>
              {(c, i) => (
                <th
                  scope="col"
                  class={cn(
                    "border-b border-line px-3 py-2 text-start font-semibold",
                    i() === props.highlightColumn && "bg-surface-2 text-fg",
                  )}
                >
                  {c}
                </th>
              )}
            </For>
          </tr>
        </thead>
        <tbody>
          <For each={props.rows}>
            {(r) => (
              <tr class="border-b border-line last:border-b-0">
                <th scope="row" class="px-3 py-2 text-start font-medium text-muted">
                  {r.label}
                </th>
                <For each={r.values}>
                  {(v, i) => (
                    <td class={cn("px-3 py-2", i() === props.highlightColumn && "bg-surface-2")}>{v}</td>
                  )}
                </For>
              </tr>
            )}
          </For>
        </tbody>
      </table>
      <div class="flex flex-col gap-3 md:hidden">
        <For each={props.columns}>
          {(c, i) => (
            <section
              class={cn(
                "rounded-md border p-3",
                i() === props.highlightColumn ? "border-accent" : "border-line",
              )}
              aria-label={c}
            >
              <p class="m-0 mb-2 font-semibold text-fg">{c}</p>
              <dl class="m-0 grid grid-cols-[auto_1fr] gap-x-3 gap-y-1 text-sm">
                <For each={props.rows}>
                  {(r) => (
                    <>
                      <dt class="text-muted">{r.label}</dt>
                      <dd class="m-0">{r.values[i()]}</dd>
                    </>
                  )}
                </For>
              </dl>
            </section>
          )}
        </For>
      </div>
    </div>
  );
}

// ── Steps, Timeline, StatTile ─────────────────────────────────────────────────────────────────────

export interface StepItem {
  title: string;
  text?: JSX.Element;
  icon?: JSX.Element;
  /** `done` / `current` / `upcoming` (the current one is `aria-current="step"`). */
  state?: "done" | "current" | "upcoming";
}

/** An ordered list of steps (activation, onboarding, trial). */
export function Steps(props: {
  items: StepItem[];
  orientation?: "vertical" | "horizontal";
  label?: string;
  class?: string;
}) {
  return (
    <ol
      aria-label={props.label}
      class={cn(
        "m-0 flex list-none gap-4 p-0",
        props.orientation === "horizontal" ? "flex-col sm:flex-row" : "flex-col",
        props.class,
      )}
    >
      <For each={props.items}>
        {(s, i) => (
          <li
            class="flex flex-1 items-start gap-3"
            aria-current={s.state === "current" ? "step" : undefined}
            data-state={s.state ?? "upcoming"}
          >
            <span
              class={cn(
                "nums grid size-7 shrink-0 place-items-center rounded-full border text-sm font-semibold",
                s.state === "done" && "border-ok text-ok",
                s.state === "current" && "border-accent bg-accent text-accent-ink",
                (s.state ?? "upcoming") === "upcoming" && "border-line-control text-muted",
              )}
            >
              {s.icon ?? i() + 1}
            </span>
            <div class="flex flex-col gap-0.5">
              <span class="font-medium text-fg">
                {s.title}
                <Show when={s.state === "done"}>
                  <span class="sr-only"> (done)</span>
                </Show>
              </span>
              <Show when={s.text}>
                <span class="text-sm text-muted">{s.text}</span>
              </Show>
            </div>
          </li>
        )}
      </For>
    </ol>
  );
}

export interface TimelineItem {
  /** ISO 8601. */
  date: string;
  title: string;
  text?: JSX.Element;
  href?: string;
}

/** A dated, ordered list (work diary, audit trail). */
export function Timeline(props: {
  items: TimelineItem[];
  timeZone?: string;
  label?: string;
  class?: string;
}) {
  const fmt = () =>
    new Intl.DateTimeFormat("en-GB", {
      day: "numeric",
      month: "short",
      hour: "2-digit",
      minute: "2-digit",
      timeZone: props.timeZone ?? "UTC",
    });
  return (
    <ol aria-label={props.label} class={cn("m-0 flex list-none flex-col p-0", props.class)}>
      <For each={props.items}>
        {(t) => (
          <li class="relative flex gap-3 border-s border-line ps-4 pb-4 last:pb-0">
            <span aria-hidden="true" class="absolute -start-1 top-1.5 size-2 rounded-full bg-line-control" />
            <div class="flex flex-col gap-0.5">
              <time datetime={t.date} class="nums text-xs text-muted">
                {fmt().format(new Date(t.date))}
              </time>
              <Show when={t.href} fallback={<span class="font-medium text-fg">{t.title}</span>}>
                {(href) => (
                  <a href={href()} class="focus-ring self-start rounded-sm font-medium text-link">
                    {t.title}
                  </a>
                )}
              </Show>
              <Show when={t.text}>
                <span class="text-sm text-muted">{t.text}</span>
              </Show>
            </div>
          </li>
        )}
      </For>
    </ol>
  );
}

export interface StatTileProps {
  label: string;
  /** The final value (text); only this is announced. */
  value: string;
  icon?: JSX.Element;
  /** e.g. "+12 % on last week" with its direction. */
  trend?: { text: string; direction: "up" | "down" | "flat" };
  /** An action under the value (e.g. "Buy more on Ever Now" in the hours tile). */
  action?: JSX.Element;
  class?: string;
}

/** A number with its label (dashboards). */
export function StatTile(props: StatTileProps) {
  return (
    <div class={cn("flex flex-col gap-1 rounded-lg border border-line bg-surface p-4", props.class)}>
      <div class="flex items-center justify-between gap-2 text-sm text-muted">
        <span>{props.label}</span>
        <Show when={props.icon}>
          <span aria-hidden="true">{props.icon}</span>
        </Show>
      </div>
      <p class="nums m-0 text-2xl font-semibold text-fg">{props.value}</p>
      <Show when={props.trend}>
        {(t) => (
          <p
            class={cn(
              "m-0 text-xs",
              t().direction === "up" ? "text-ok" : t().direction === "down" ? "text-danger-fg" : "text-muted",
            )}
          >
            <span aria-hidden="true">
              {t().direction === "up" ? "↑ " : t().direction === "down" ? "↓ " : "→ "}
            </span>
            {t().text}
          </p>
        )}
      </Show>
      {props.action}
    </div>
  );
}

// ── Skeleton, EmptyState, ErrorState ──────────────────────────────────────────────────────────────

/** A loading placeholder (hidden from assistive technology; pair it with a busy region or a Spinner). */
export function Skeleton(props: { class?: string; lines?: number }) {
  const lines = () => props.lines ?? 1;
  return (
    <div aria-hidden="true" class={cn("flex flex-col gap-2", props.class)}>
      <For each={Array.from({ length: lines() })}>
        {(_, i) => (
          <div
            class={cn(
              "h-4 rounded-sm bg-surface-2 motion-safe:animate-pulse",
              i() === lines() - 1 && lines() > 1 ? "w-2/3" : "w-full",
            )}
          />
        )}
      </For>
    </div>
  );
}

export interface StateProps {
  title: string;
  text?: JSX.Element;
  action?: JSX.Element;
  icon?: JSX.Element;
  class?: string;
}

/** Nothing to show yet — say why and what to do. */
export function EmptyState(props: StateProps) {
  return (
    <div class={cn("flex flex-col items-center gap-2 px-4 py-8 text-center", props.class)}>
      <Show when={props.icon}>
        <span aria-hidden="true" class="text-faint">
          {props.icon}
        </span>
      </Show>
      <p class="m-0 font-medium text-fg">{props.title}</p>
      <Show when={props.text}>
        <p class="m-0 max-w-[var(--measure)] text-sm text-muted">{props.text}</p>
      </Show>
      {props.action}
    </div>
  );
}

/** Something failed — a problem banner announced to assistive technology, with a way forward. */
export function ErrorState(props: StateProps & { requestId?: string }) {
  return (
    <div
      role="alert"
      class={cn(
        "flex flex-col gap-2 rounded-md border border-danger-fg bg-danger-bg p-4 text-danger-fg",
        props.class,
      )}
    >
      <p class="m-0 font-semibold">{props.title}</p>
      <Show when={props.text}>
        <p class="m-0 text-sm">{props.text}</p>
      </Show>
      <Show when={props.requestId}>
        <p class="m-0 text-xs">
          Request ID: <code class="font-mono">{props.requestId}</code>
        </p>
      </Show>
      {props.action}
    </div>
  );
}
