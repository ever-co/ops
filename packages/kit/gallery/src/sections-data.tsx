// SPDX-License-Identifier: Apache-2.0
// Gallery sections for data display: tables, time logs, comparison, steps, timeline, stat tiles,
// states, the command palette and the provider switcher.
import {
  Button,
  ButtonLink,
  Command,
  CompareTable,
  DataTable,
  EmptyState,
  ErrorState,
  Grid,
  Pagination,
  ProviderSwitcher,
  Skeleton,
  type SortState,
  StateDot,
  StatTile,
  Steps,
  TimeLogTable,
  Timeline,
} from "@ever-ops/ui";
import { createMemo, createSignal } from "solid-js";
import type { GallerySection } from "./sections.tsx";

type Engagement = {
  id: string;
  name: string;
  kind: string;
  hours: number;
  state: "working" | "paused" | "waiting";
};
const ENGAGEMENTS: Engagement[] = [
  { id: "e1", name: "Jigsaw Squad", kind: "Team", hours: 41.5, state: "working" },
  { id: "e2", name: "Eider Dune", kind: "Operated agent", hours: 12, state: "waiting" },
  { id: "e3", name: "Quill Mara", kind: "Automated agent", hours: 7.25, state: "paused" },
];

function TableDemo() {
  const [sort, setSort] = createSignal<SortState>({ key: "hours", direction: "descending" });
  const [shown, setShown] = createSignal(3);
  const rows = createMemo(() => {
    const s = sort();
    if (!s) return ENGAGEMENTS;
    const dir = s.direction === "ascending" ? 1 : -1;
    return [...ENGAGEMENTS].sort((a, b) =>
      s.key === "hours" ? (a.hours - b.hours) * dir : a.name.localeCompare(b.name) * dir,
    );
  });
  return (
    <DataTable
      caption="Engagements"
      rows={rows()}
      rowKey={(r) => r.id}
      sort={sort()}
      onSortChange={setSort}
      columns={[
        { key: "name", header: "Name", rowHeader: true, sortable: true },
        { key: "kind", header: "Kind" },
        { key: "state", header: "State", cell: (r) => <StateDot state={r.state} /> },
        {
          key: "hours",
          header: "Hours this week",
          align: "end",
          sortable: true,
          cell: (r) => `${r.hours} h`,
        },
      ]}
      rowActions={(r) => (
        <ButtonLink href={`#${r.id}`} size="sm" variant="ghost">
          Open <span class="sr-only">{r.name}</span>
        </ButtonLink>
      )}
      footer={
        <Pagination
          hasMore={shown() < 140}
          onLoadMore={() => setShown((n) => n + 25)}
          shown={shown()}
          total={140}
        />
      }
    />
  );
}

export const DATA_SECTIONS: GallerySection[] = [
  {
    slug: "data-table",
    title: "DataTable and Pagination",
    summary:
      'A real table: caption, scoped column and row headers, sortable headers (aria-sort + a button; the caller sorts), row actions, an empty state, a keyboard-reachable horizontal scroll region, cursor pagination with "Load more".',
    usage: `<DataTable caption="Engagements" rows={rows} rowKey={(r) => r.id} columns={cols} sort={sort} onSortChange={setSort}\n  footer={<Pagination hasMore={!!next} onLoadMore={load} />} />`,
    dos: ["Give every table a caption (visually hidden if the heading says it)."],
    donts: ["Never use a table for layout.", "Never paginate by page numbers on a cursor API."],
    Demo: () => (
      <div class="flex flex-col gap-6">
        <TableDemo />
        <DataTable
          caption="Approvals waiting for you"
          rows={[] as Engagement[]}
          rowKey={(r) => r.id}
          columns={[{ key: "name", header: "Request" }]}
          empty={
            <EmptyState
              title="Nothing waits for you"
              text="New approval requests appear here and in your e-mail."
            />
          }
        />
      </div>
    ),
  },
  {
    slug: "time-log",
    title: "TimeLogTable",
    summary:
      "A human's time logs: when, who, how long, what, task and evidence, the status as text (Pending · Approved · Disputed · Reported) and a subtotal row per week; approve / dispute on pending rows unless read-only.",
    usage: `<TimeLogTable caption="Rhea S. — time logs" rows={logs} timeZone="Europe/Sofia" onApprove={approve} onDispute={dispute} />`,
    dos: ["Pass the organization's time zone."],
    donts: ["Never show a price or an amount here — hours only."],
    Demo: () => (
      <TimeLogTable
        caption="Rhea S. — time logs"
        timeZone="Europe/Sofia"
        onApprove={() => {}}
        onDispute={() => {}}
        rows={[
          {
            id: "a",
            person: "Rhea S.",
            from: "2026-11-09T08:00:00Z",
            to: "2026-11-09T10:30:00Z",
            minutes: 150,
            description: "Architecture review of the billing module",
            status: "approved",
            taskRef: { label: "ENG-12", href: "#eng-12" },
          },
          {
            id: "b",
            person: "Rhea S.",
            from: "2026-11-10T09:00:00Z",
            to: "2026-11-10T10:00:00Z",
            minutes: 60,
            description: "Pairing with Eider Dune",
            status: "pending",
            evidence: [{ label: "PR #41", href: "#pr-41" }],
          },
          {
            id: "c",
            person: "Rhea S.",
            from: "2026-11-11T13:00:00Z",
            to: "2026-11-11T13:30:00Z",
            minutes: 30,
            description: "Client call",
            status: "disputed",
          },
          {
            id: "d",
            person: "Rhea S.",
            from: "2026-11-16T09:00:00Z",
            to: "2026-11-16T09:30:00Z",
            minutes: 30,
            description: "Standup",
            status: "reported",
          },
        ]}
      />
    ),
  },
  {
    slug: "compare",
    title: "CompareTable",
    summary:
      "A comparison as a real table on wide screens and stacked cards on narrow ones (this page at 375 px shows the cards).",
    usage: `<CompareTable caption="Gate modes" columns={["You approve", "The provider decides", "No gate"]} rows={…} highlightColumn={0} />`,
    dos: ["Highlight the default column."],
    donts: ["Never compare prices here — prices are Ever Now's."],
    Demo: () => (
      <CompareTable
        caption="Gate modes"
        columns={["You approve", "The provider decides", "No gate"]}
        highlightColumn={0}
        rows={[
          {
            label: "Irreversible steps of automated agents",
            values: ["Wait for you", "Trusted kinds run", "Run"],
          },
          { label: "Waiver", values: ["None", "Claims against the provider and Ever", "All responsibility"] },
          { label: "Operated agents", values: ["Operator reviews", "Operator reviews", "Operator reviews"] },
          {
            label: "Merges and production deploys",
            values: ["Ask you", "Ask you", "Ask you (standing approval possible)"],
          },
        ]}
      />
    ),
  },
  {
    slug: "steps-timeline",
    title: "Steps and Timeline",
    summary:
      "Ordered steps (activation, onboarding, trial; the current one is aria-current) and a dated timeline (diary, audit).",
    usage: `<Steps label="Activation" items={[{ title: "Sign in", state: "done" }, { title: "Gate mode", state: "current" }, …]} />`,
    dos: ["Say what happens in each step in one line."],
    donts: ["Never number steps that can be done in any order."],
    Demo: () => (
      <div class="grid gap-6 md:grid-cols-2">
        <Steps
          label="Activation"
          items={[
            { title: "Sign in", state: "done" },
            { title: "Terms", state: "done" },
            { title: "Gate mode", text: "Who approves irreversible steps.", state: "current" },
            { title: "Connect tools", text: "Slack, GitHub, Linear." },
            { title: "Kickoff", text: "Starts: Tue 10 Nov, 10:00" },
          ]}
        />
        <Timeline
          label="Work diary"
          timeZone="Europe/Sofia"
          items={[
            {
              date: "2026-11-10T07:00:00Z",
              title: "Kickoff brief written",
              text: "Rhea S. for Jigsaw Squad",
            },
            { date: "2026-11-10T09:12:00Z", title: "PR #41 opened", text: "Eider Dune", href: "#pr-41" },
            { date: "2026-11-10T11:40:00Z", title: "Deploy to staging approved", text: "Owner: Ana P." },
          ]}
        />
      </div>
    ),
  },
  {
    slug: "stats-states",
    title: "Stat tiles, skeleton, empty and error states",
    summary:
      "Numbers with labels and trends; loading placeholders hidden from assistive technology; empty states that say what to do; error banners announced with a request ID.",
    usage: `<StatTile label="Hours left" value="5 h 00 min" action={<ButtonLink href={profile} external>Buy more hours on Ever Now</ButtonLink>} />`,
    dos: ["Say why something is empty and what to do next."],
    donts: ["Never show a spinner without text for long waits."],
    Demo: () => (
      <div class="flex flex-col gap-4">
        <Grid min="14rem">
          <StatTile label="Hours today" value="4 h 06 min" />
          <StatTile
            label="This week"
            value="18 h 30 min"
            trend={{ text: "+12 % on last week", direction: "up" }}
          />
          <StatTile
            label="Hours left"
            value="5 h 00 min"
            action={
              <ButtonLink
                href="https://now.ever.co/@jigsaw-squad"
                external
                externalHint="(opens Ever Now)"
                size="sm"
                variant="secondary"
                class="mt-2 self-start"
              >
                Buy more hours on Ever Now
              </ButtonLink>
            }
          />
        </Grid>
        <Skeleton lines={3} />
        <EmptyState
          title="No engagements yet"
          text="An engagement appears here when a purchase on Ever Now or a direct engagement is activated."
          action={<Button size="sm">Activate a purchase</Button>}
        />
        <ErrorState
          title="The engagement could not be loaded"
          text="Try again in a moment."
          requestId="01JC9ZQ2"
          action={
            <Button size="sm" variant="secondary" class="self-start">
              Try again
            </Button>
          }
        />
      </div>
    ),
  },
  {
    slug: "command",
    title: "Command palette and provider switcher",
    summary:
      "Ctrl/⌘ K opens the palette: a combobox with a grouped listbox, filtered as you type, arrows and Enter. Operators of several agencies switch provider from the header; the button names the current one.",
    usage: `<Command items={items} onSelect={go} />\n<ProviderSwitcher providers={providers} current={id} onChange={switchTo} />`,
    dos: ["Offer every palette action somewhere visible too."],
    donts: ["Never make the palette the only way to a page."],
    Demo: () => {
      const [provider, setProvider] = createSignal("sample-agency");
      return (
        <div class="flex flex-wrap items-center gap-3">
          <Command
            onSelect={() => {}}
            items={[
              { value: "/engagements", label: "Engagements", group: "Pages" },
              {
                value: "/approvals",
                label: "Approvals",
                group: "Pages",
                keywords: ["inbox"],
                hint: "2 waiting",
              },
              { value: "/hours", label: "Hours", group: "Pages" },
              { value: "pause", label: "Pause Eider Dune", group: "Actions" },
            ]}
          />
          <ProviderSwitcher
            providers={[
              { id: "sample-agency", name: "Sample Agency" },
              { id: "demo", name: "Demo Agency" },
            ]}
            current={provider()}
            onChange={setProvider}
          />
        </div>
      );
    },
  },
];
