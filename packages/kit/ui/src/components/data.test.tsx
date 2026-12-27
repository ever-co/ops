// SPDX-License-Identifier: Apache-2.0
import { fireEvent, render, screen, waitFor } from "@solidjs/testing-library";
import { createSignal } from "solid-js";
import { describe, expect, it, vi } from "vitest";
import { Command } from "./command.tsx";
import {
  CompareTable,
  DataTable,
  EmptyState,
  ErrorState,
  Pagination,
  type SortState,
  StatTile,
  Steps,
  type TimeLogRow,
  TimeLogTable,
  Timeline,
} from "./data.tsx";
import { ProviderSwitcher } from "./provider-switcher.tsx";

type Eng = { id: string; name: string; hours: number };
const ROWS: Eng[] = [
  { id: "1", name: "Jigsaw Squad", hours: 41 },
  { id: "2", name: "Eider Dune", hours: 12 },
];

describe("DataTable", () => {
  it("caption, scoped headers, row headers, sortable headers with aria-sort, row actions", () => {
    const onSort = vi.fn();
    function T() {
      const [sort, setSort] = createSignal<SortState>(null);
      return (
        <DataTable
          caption="Engagements"
          rows={ROWS}
          rowKey={(r) => r.id}
          columns={[
            { key: "name", header: "Name", rowHeader: true, sortable: true },
            { key: "hours", header: "Hours", align: "end", sortable: true },
          ]}
          sort={sort()}
          onSortChange={(s) => {
            setSort(s);
            onSort(s);
          }}
          rowActions={(r) => <button type="button">Open {r.name}</button>}
        />
      );
    }
    render(() => <T />);
    const table = screen.getByRole("table", { name: "Engagements" });
    expect(table.querySelectorAll("th[scope='col']")).toHaveLength(3);
    expect(table.querySelectorAll("th[scope='row']")).toHaveLength(2);
    const nameHeader = screen.getByRole("columnheader", { name: /Name/ });
    expect(nameHeader.getAttribute("aria-sort")).toBe("none");
    fireEvent.click(screen.getByRole("button", { name: /Name/ }));
    expect(onSort).toHaveBeenLastCalledWith({ key: "name", direction: "ascending" });
    expect(nameHeader.getAttribute("aria-sort")).toBe("ascending");
    fireEvent.click(screen.getByRole("button", { name: /Name/ }));
    expect(onSort).toHaveBeenLastCalledWith({ key: "name", direction: "descending" });
    expect(screen.getByRole("button", { name: "Open Jigsaw Squad" })).toBeTruthy();
    // the scroll region is keyboard reachable and named
    expect(screen.getByRole("region", { name: "Engagements" }).getAttribute("tabindex")).toBe("0");
  });

  it("an empty table says so", () => {
    render(() => (
      <DataTable
        caption="Approvals"
        rows={[]}
        rowKey={() => ""}
        columns={[{ key: "x", header: "X" }]}
        empty={<EmptyState title="Nothing waits for you" />}
      />
    ));
    expect(screen.getByText("Nothing waits for you")).toBeTruthy();
  });

  it("pagination: Load more only with a next cursor, the count announced", () => {
    const onLoad = vi.fn();
    const { unmount } = render(() => <Pagination hasMore onLoadMore={onLoad} shown={25} total={140} />);
    expect(screen.getByRole("navigation", { name: "Pagination" }).textContent).toContain("Showing 25 of 140");
    fireEvent.click(screen.getByRole("button", { name: "Load more" }));
    expect(onLoad).toHaveBeenCalled();
    unmount();
    render(() => <Pagination hasMore={false} onLoadMore={onLoad} shown={3} />);
    expect(screen.queryByRole("button", { name: "Load more" })).toBeNull();
  });
});

describe("TimeLogTable", () => {
  const rows: TimeLogRow[] = [
    {
      id: "a",
      person: "Rhea S.",
      from: "2026-11-09T08:00:00Z",
      to: "2026-11-09T10:30:00Z",
      minutes: 150,
      description: "Architecture review",
      status: "approved",
      taskRef: { label: "ENG-12", href: "#t" },
    },
    {
      id: "b",
      person: "Rhea S.",
      from: "2026-11-10T09:00:00Z",
      to: "2026-11-10T10:00:00Z",
      minutes: 60,
      description: "Pairing",
      status: "pending",
      evidence: [{ label: "PR #41", href: "#pr" }],
    },
    {
      id: "c",
      person: "Rhea S.",
      from: "2026-11-16T09:00:00Z",
      to: "2026-11-16T09:30:00Z",
      minutes: 30,
      description: "Standup",
      status: "reported",
    },
  ];

  it("status as text, a subtotal per week, approve / dispute only on pending rows", () => {
    const onApprove = vi.fn();
    const { container } = render(() => (
      <TimeLogTable caption="Time logs" rows={rows} onApprove={onApprove} onDispute={() => {}} />
    ));
    expect([...container.querySelectorAll("[data-log] td:nth-child(6)")].map((c) => c.textContent)).toEqual([
      "Approved",
      "Pending",
      "Reported",
    ]);
    const weeks = [...container.querySelectorAll("[data-week]")];
    expect(weeks.map((w) => w.getAttribute("data-week"))).toEqual(["2026-11-09", "2026-11-16"]);
    expect(weeks[0]?.textContent).toContain("3 h 30 min");
    expect(weeks[1]?.textContent).toContain("30 min");
    const approve = screen.getAllByRole("button", { name: /^Approve/ });
    expect(approve).toHaveLength(1);
    expect(approve[0]?.getAttribute("aria-label")).toBe("Approve Rhea S., Tue 10 Nov, 09:00–10:00");
    fireEvent.click(approve[0] as HTMLElement);
    expect(onApprove).toHaveBeenCalledWith("b");
  });

  it("read-only shows no actions", () => {
    render(() => <TimeLogTable caption="Time logs" rows={rows} readOnly onApprove={() => {}} />);
    expect(screen.queryByRole("button")).toBeNull();
    expect(screen.queryByRole("columnheader", { name: "Actions" })).toBeNull();
  });
});

describe("CompareTable, Steps, Timeline, StatTile, states", () => {
  it("compare: a real table (scope col / row) and stacked cards for narrow screens", () => {
    const { container } = render(() => (
      <CompareTable
        caption="Gate modes"
        columns={["You approve", "No gate"]}
        rows={[{ label: "Waiver", values: ["None", "Yes"] }]}
        highlightColumn={0}
      />
    ));
    expect(container.querySelectorAll("th[scope='col']")).toHaveLength(2);
    expect(container.querySelector("th[scope='row']")?.textContent).toBe("Waiver");
    expect(container.querySelectorAll("section dl dt")).toHaveLength(2);
  });

  it("steps: an ordered list; the current step is aria-current=step; done steps say so", () => {
    const { container } = render(() => (
      <Steps
        label="Activation"
        items={[
          { title: "Sign in", state: "done" },
          { title: "Gate mode", state: "current" },
          { title: "Connect tools" },
        ]}
      />
    ));
    const items = container.querySelectorAll("ol > li");
    expect(items).toHaveLength(3);
    expect(items[1]?.getAttribute("aria-current")).toBe("step");
    expect(items[0]?.textContent).toContain("(done)");
  });

  it("timeline: dated items with machine-readable times", () => {
    const { container } = render(() => (
      <Timeline items={[{ date: "2026-11-10T09:00:00Z", title: "Kickoff", text: "Brief written" }]} />
    ));
    expect(container.querySelector("time")?.getAttribute("datetime")).toBe("2026-11-10T09:00:00Z");
    expect(container.textContent).toContain("10 Nov, 09:00");
  });

  it("stat tile and states", () => {
    render(() => (
      <>
        <StatTile
          label="Hours this week"
          value="18 h 30 min"
          trend={{ text: "+12 % on last week", direction: "up" }}
        />
        <ErrorState title="The engagement could not be loaded" requestId="01JC9" />
      </>
    ));
    expect(screen.getByText("18 h 30 min")).toBeTruthy();
    expect(screen.getByText("+12 % on last week")).toBeTruthy();
    expect(screen.getByRole("alert").textContent).toContain("01JC9");
  });
});

describe("Command and ProviderSwitcher", () => {
  it("mod+k opens; typing filters; arrows and Enter select", async () => {
    const onSelect = vi.fn();
    render(() => (
      <Command
        triggerLabel={null}
        onSelect={onSelect}
        items={[
          { value: "/engagements", label: "Engagements", group: "Pages" },
          { value: "/approvals", label: "Approvals", group: "Pages", keywords: ["inbox"] },
          { value: "pause", label: "Pause Eider Dune", group: "Actions" },
        ]}
      />
    ));
    fireEvent.keyDown(document, { key: "k", ctrlKey: true });
    const input = await screen.findByRole("combobox", { name: "Search pages and actions" });
    expect(screen.getAllByRole("option")).toHaveLength(3);
    fireEvent.input(input, { target: { value: "inbox" } });
    await waitFor(() => expect(screen.getAllByRole("option")).toHaveLength(1));
    expect(input.getAttribute("aria-activedescendant")).toBe(screen.getByRole("option").id);
    fireEvent.input(input, { target: { value: "" } });
    await waitFor(() => expect(screen.getAllByRole("option")).toHaveLength(3));
    fireEvent.keyDown(input, { key: "ArrowDown" });
    fireEvent.keyDown(input, { key: "Enter" });
    expect(onSelect).toHaveBeenCalledWith("/approvals");
  });

  it("provider switcher names the current provider on its button", () => {
    render(() => (
      <ProviderSwitcher
        providers={[
          { id: "sample-agency", name: "Sample Agency" },
          { id: "demo", name: "Demo Agency" },
        ]}
        current="sample-agency"
        onChange={() => {}}
      />
    ));
    expect(screen.getByRole("button").textContent).toContain("Provider: Sample Agency");
  });
});
