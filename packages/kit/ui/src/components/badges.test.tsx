// SPDX-License-Identifier: Apache-2.0
import { render } from "@solidjs/testing-library";
import { describe, expect, it } from "vitest";
import { BILLING_MODE } from "../lib/copy.ts";
import { spokenText, squash } from "../test/a11y.ts";
import {
  AgentBadge,
  AgentModeBadge,
  Badge,
  BillingModeBadge,
  HumanBadge,
  OperatedBadge,
  ProviderBadge,
  StartsBadge,
  TeamBadge,
} from "./badge.tsx";
import { StateDot } from "./state.tsx";

const spoken = (el: Element) => squash(spokenText(el));

describe("badge labels are exactly Human / Agent / Team / Operated / Automated", () => {
  it("kind badges", () => {
    const { container } = render(() => (
      <>
        <HumanBadge />
        <AgentBadge />
        <TeamBadge />
      </>
    ));
    expect([...container.querySelectorAll("span")].map((s) => s.textContent)).toEqual([
      "Human",
      "Agent",
      "Team",
    ]);
  });

  it("the Team badge carries the member count as text", () => {
    const { container } = render(() => <TeamBadge count={4} />);
    expect(spoken(container)).toBe("Team 4 members");
  });

  it("never uses the 'Managed Agents' brand", () => {
    const { container } = render(() => (
      <>
        <AgentModeBadge mode="operated" />
        <AgentModeBadge mode="automated" />
      </>
    ));
    expect(container.textContent).not.toMatch(/managed agents?/i);
  });
});

describe("OperatedBadge — the Ops label with the word Operated", () => {
  it("shows the mark and the word; the mark alone is hidden from assistive technology", () => {
    const { container } = render(() => <OperatedBadge />);
    const badge = container.firstElementChild as HTMLElement;
    expect(badge.textContent).toContain("Ops");
    expect(badge.textContent).toContain("Operated");
    const mark = [...badge.querySelectorAll("[aria-hidden='true']")].map((e) => e.textContent);
    expect(mark).toEqual(["Ops"]);
  });

  it("reads 'Operated — a human operator runs this agent' on Ever Ops (the default surface)", () => {
    const { container } = render(() => <OperatedBadge />);
    expect(spoken(container)).toBe("Operated — a human operator runs this agent");
    expect((container.firstElementChild as HTMLElement).title).toBe(
      "A human operator drives this agent and reviews its work before it reaches you",
    );
  });

  it("has no Ever Ops wording on a provider site such as sample-agency.example.com", () => {
    const { container } = render(() => <OperatedBadge surface="provider_site" />);
    const el = container.firstElementChild as HTMLElement;
    expect(spoken(container)).toBe("Operated — a human engineer operates this agent");
    expect(`${el.title} ${el.textContent}`).not.toMatch(/Ever Ops/);
  });

  it("says 'through Ever Ops' on Ever Now", () => {
    const { container } = render(() => <OperatedBadge surface="ever_now" />);
    expect(spoken(container)).toBe("Operated — a human operator runs this agent through Ever Ops");
  });

  it("AgentModeBadge picks the face by mode", () => {
    const { container } = render(() => (
      <>
        <AgentModeBadge mode="operated" />
        <AgentModeBadge mode="automated" />
      </>
    ));
    const [a, b] = [...container.children] as HTMLElement[];
    expect(a?.dataset.badge).toBe("operated");
    expect(b?.dataset.badge).toBe("automated");
    expect(spoken(b as HTMLElement)).toBe("Automated — fully automated, no operator");
    expect(b?.title).toBe(
      "Fully automated: no operator. You choose how its irreversible steps are approved.",
    );
  });

  it("can link to 'what this means' and is then focusable", () => {
    const { container } = render(() => <OperatedBadge href="/help/operated" />);
    const a = container.querySelector("a");
    expect(a?.getAttribute("href")).toBe("/help/operated");
  });
});

describe("BillingModeBadge — the fixed copy", () => {
  it("per member: label and the exact sentence", () => {
    const { container } = render(() => <BillingModeBadge mode="per_member" />);
    expect(container.textContent).toContain("Billed per member");
    expect(container.querySelector("p")?.textContent).toBe(
      "You pay each member's own hourly rate, only for the minutes that member actually works. Idle members cost nothing.",
    );
  });

  it("as a team: label and the exact sentence", () => {
    const { container } = render(() => <BillingModeBadge mode="team_rate" />);
    expect(container.textContent).toContain("Billed as a team");
    expect(container.querySelector("p")?.textContent).toBe(
      "One team rate per hour. An hour counts whenever at least one team member is working.",
    );
  });

  it("without explain, the sentence is the tooltip and still spoken", () => {
    const { container } = render(() => <BillingModeBadge mode="team_rate" explain={false} />);
    const el = container.firstElementChild as HTMLElement;
    expect(el.querySelector("p")).toBeNull();
    expect(el.title).toBe(BILLING_MODE.team_rate.sentence);
    expect(spoken(el)).toBe(`Billed as a team: ${BILLING_MODE.team_rate.sentence}`);
  });
});

describe("StartsBadge", () => {
  it("operated: the next free slot in the organization's time zone", () => {
    const { container } = render(() => (
      <StartsBadge kind="operated" startsAt="2026-11-10T08:00:00Z" timeZone="Europe/Sofia" />
    ));
    expect(squash(container.textContent ?? "")).toBe("Starts: Tue 10 Nov, 10:00");
    expect(container.querySelector("time")?.getAttribute("datetime")).toBe("2026-11-10T08:00:00.000Z");
  });

  it("automated: in minutes", () => {
    const { container } = render(() => <StartsBadge kind="automated" startsAt="2026-11-10T08:00:00Z" />);
    expect(squash(container.textContent ?? "")).toBe("Starts: in minutes");
  });
});

describe("ProviderBadge and StateDot", () => {
  it("operated by <provider>, verified spoken, external link marked", () => {
    const { container } = render(() => (
      <ProviderBadge name="Sample Agency" verified website="https://sample-agency.example.com" />
    ));
    const a = container.querySelector("a");
    expect(a?.getAttribute("rel")).toBe("noopener noreferrer");
    expect(spoken(container)).toBe("operated by Sample Agency (verified provider) (opens another site)");
  });

  it("states carry their label text beside the dot", () => {
    const { container } = render(() => <StateDot state="suspended" />);
    expect(spoken(container)).toBe("Suspended");
    expect(container.querySelector("[aria-hidden='true']")).not.toBeNull();
  });

  it("generic badges render as span, or a with href", () => {
    const { container } = render(() => (
      <>
        <Badge variant="success">Approved</Badge>
        <Badge href="/x">Linked</Badge>
      </>
    ));
    expect(container.firstElementChild?.tagName).toBe("SPAN");
    expect(container.lastElementChild?.tagName).toBe("A");
  });
});
