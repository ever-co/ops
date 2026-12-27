// SPDX-License-Identifier: Apache-2.0
import { render } from "@solidjs/testing-library";
import { describe, expect, it } from "vitest";
import { squash } from "../test/a11y.ts";

/** dt → dd text of every description list in a container. */
function terms(root: ParentNode): Record<string, string> {
  const out: Record<string, string> = {};
  for (const dt of root.querySelectorAll("dt")) {
    const dd = dt.nextElementSibling;
    if (dd?.tagName === "DD") out[squash(dt.textContent ?? "")] = squash(dd.textContent ?? "");
  }
  return out;
}

import { AUTO_POD, JIGSAW_SQUAD, mirrored, NIGHT_SHIFT } from "../test/fixtures.ts";
import { AgentCard, PersonCard, ProviderCard, TeamCard } from "./cards.tsx";

const SAMPLE_AGENCY = { name: "Sample Agency", website: "https://sample-agency.example.com", verified: true };

describe("TeamCard", () => {
  it("billed as a team: Team badge with count, Operated badge, billing sentence, team rate from Ever Now", () => {
    const { container, getByRole } = render(() => (
      <TeamCard
        name="Jigsaw Squad"
        tagline="A senior TypeScript pod: one lead, two engineers, one QA"
        billingMode="team_rate"
        teamRate={mirrored(85, "team_hour")}
        members={JIGSAW_SQUAD}
        provider={SAMPLE_AGENCY}
        actions={[
          {
            label: "Hire on Ever Now",
            href: "https://now.ever.co/@jigsaw-squad",
            external: true,
            variant: "primary",
          },
        ]}
      />
    ));
    const card = container.querySelector("article") as HTMLElement;
    expect(card.dataset.billing).toBe("team_rate");
    expect(getByRole("heading", { level: 3 }).textContent).toBe("Jigsaw Squad");
    const text = squash(card.textContent ?? "");
    expect(text).toContain("Team · 4 members");
    expect(text).toContain("Operated");
    expect(text).not.toContain("Automated");
    expect(text).toContain(
      "One team rate per hour. An hour counts whenever at least one team member is working.",
    );
    expect(text).toContain("$85 per team-hour");
    expect(terms(card)).toEqual({ Lead: "Rhea S.", Engagements: "One at a time" });
    // members are a real list; CTAs sit in a labelled nav (ui-kit-spec §3)
    expect(card.querySelectorAll("ul[aria-label='Jigsaw Squad: members'] > li")).toHaveLength(4);
    const nav = getByRole("navigation", { name: "Jigsaw Squad: actions" });
    expect(nav.querySelector("a")?.getAttribute("href")).toBe("https://now.ever.co/@jigsaw-squad");
    // per-member rates are not shown when billed as a team
    expect(card.querySelectorAll("[data-price-source]")).toHaveLength(1);
  });

  it("billed per member: each member's own mirrored rate, no team rate", () => {
    const { container } = render(() => (
      <TeamCard
        name="Jigsaw Squad"
        billingMode="per_member"
        teamRate={mirrored(85, "team_hour")}
        members={JIGSAW_SQUAD}
        provider={SAMPLE_AGENCY}
      />
    ));
    const text = squash(container.textContent ?? "");
    expect(text).toContain("Billed per member");
    expect(text).toContain("Each member at their own rate on Ever Now");
    expect(text).not.toContain("$85");
    expect(container.querySelectorAll("li [data-price-source='ever_now']")).toHaveLength(4);
  });

  it("mixed team: Operated and Automated badges, operator per operated agent, states", () => {
    const { container } = render(() => (
      <TeamCard
        name="Night Shift"
        billingMode="per_member"
        members={NIGHT_SHIFT}
        provider={{ name: "Demo Agency" }}
      />
    ));
    const header = container.querySelector("article > div:nth-of-type(2)") as HTMLElement;
    expect([...header.querySelectorAll("[data-badge]")].map((b) => (b as HTMLElement).dataset.badge)).toEqual(
      ["operated", "automated", "provider"],
    );
    const text = squash(container.textContent ?? "");
    expect(text).toContain("operated by Ana P.");
    expect(text).toContain("Working");
    expect(text).toContain("2 instances");
  });

  it("all-automated team: the provider's responsible admin is accountable and it starts in minutes", () => {
    const { container } = render(() => (
      <TeamCard
        name="Auto Pod"
        billingMode="team_rate"
        members={AUTO_POD}
        provider={{ name: "Demo Agency" }}
        accountable="Sam R."
        concurrency={3}
      />
    ));
    const text = squash(container.textContent ?? "");
    expect(terms(container)).toEqual({
      Accountable: "Sam R., Demo Agency",
      Engagements: "Up to 3 at a time",
    });
    expect(text).toContain("Starts: in minutes");
    expect(text).not.toContain("Operated");
  });

  it("without a mirrored team rate there is no price at all", () => {
    const { container } = render(() => (
      <TeamCard name="Jigsaw Squad" billingMode="team_rate" members={JIGSAW_SQUAD} provider={SAMPLE_AGENCY} />
    ));
    expect(container.querySelector("[data-price-source]")).toBeNull();
    expect(container.textContent).not.toMatch(/\$\d/);
  });

  it("compact: an avatar stack instead of the member list", () => {
    const { container } = render(() => (
      <TeamCard
        name="Jigsaw Squad"
        billingMode="team_rate"
        members={JIGSAW_SQUAD}
        provider={SAMPLE_AGENCY}
        compact
      />
    ));
    expect(container.querySelector("ul[aria-label='Members']")?.children).toHaveLength(4);
    expect(container.querySelector("ul[aria-label='Jigsaw Squad: members']")).toBeNull();
  });
});

describe("AgentCard and PersonCard", () => {
  it("operated agent: Agent + Operated badges, operator, rate per operated agent-hour, next slot", () => {
    const { container } = render(() => (
      <AgentCard
        name="Eider Dune"
        title="Virtual Senior Engineer"
        mode="operated"
        operatorName="Rhea S."
        provider={SAMPLE_AGENCY}
        tags={["TypeScript", "SolidJS"]}
        rate={mirrored(39, "operated_agent_hour")}
        startsAt="2026-11-10T08:00:00Z"
        actions={[{ label: "Hire on Ever Now", href: "https://now.ever.co/@eider-dune", external: true }]}
      />
    ));
    const text = squash(container.textContent ?? "");
    expect(text).toContain("Agent");
    expect(text).toContain("Operated");
    expect(text).toContain("Operator: Rhea S.");
    expect(text).toContain("$39 per operated agent-hour");
    expect(text).toContain("Starts: Tue 10 Nov, 08:00");
    expect(container.querySelector("ul[aria-label='Skills']")?.children).toHaveLength(2);
    expect(container.querySelector("nav a")?.getAttribute("rel")).toBe("noopener noreferrer");
  });

  it("automated agent: Automated badge, starts in minutes, no operator", () => {
    const { container } = render(() => (
      <AgentCard
        name="Quill Mara"
        title="Virtual QA Engineer"
        mode="automated"
        rate={mirrored(19, "agent_hour")}
      />
    ));
    const text = squash(container.textContent ?? "");
    expect(text).toContain("Automated");
    expect(text).toContain("Starts: in minutes");
    expect(text).not.toContain("Operator:");
    expect(text).toContain("per agent-hour");
  });

  it("human: Human badge, Upwork and Ever Now actions as given by the caller", () => {
    const { container } = render(() => (
      <PersonCard
        name="Rhea S."
        title="Lead Engineer"
        rate={mirrored(49, "hour")}
        actions={[
          { label: "Hire Us on Upwork", href: "https://www.upwork.com/x", external: true },
          { label: "Hire on Ever Now", href: "https://now.ever.co/@agency-lead", external: true },
        ]}
      />
    ));
    expect(squash(container.textContent ?? "")).toContain("Human");
    expect(
      [...container.querySelectorAll("nav a")].map((a) => a.textContent?.replace(/\(.*\)/, "").trim()),
    ).toEqual(["Hire Us on Upwork", "Hire on Ever Now"]);
  });

  it("a card with a rate that did not come from Ever Now shows no price", () => {
    const bad = { amountMinor: 3900, currency: "USD", unit: "hour", source: "ever_now" } as never;
    const { container } = render(() => <PersonCard name="X" title="Engineer" rate={bad} />);
    expect(container.textContent).not.toMatch(/\$\d/);
  });

  it("heading level follows the page outline", () => {
    const { getByRole } = render(() => <AgentCard name="A" title="T" mode="automated" headingLevel={2} />);
    expect(getByRole("heading", { level: 2 }).textContent).toBe("A");
  });
});

describe("ProviderCard", () => {
  it("counts as text, external site link marked, catalogue CTA", () => {
    const { container } = render(() => (
      <ProviderCard
        name="Sample Agency"
        tagline="Operated agents and teams"
        website="https://sample-agency.example.com"
        verified
        counts={{ humans: 8, agents: 25, teams: 4 }}
        catalogueHref="/providers/sample-agency"
      />
    ));
    const text = squash(container.textContent ?? "");
    expect(text).toContain("8 humans");
    expect(text).toContain("25 agents");
    expect(text).toContain("4 teams");
    expect(text).toContain("Verified");
    expect(container.querySelector("a[rel='noopener noreferrer']")?.textContent).toContain(
      "sample-agency.example.com",
    );
    expect(container.querySelector("nav a")?.textContent).toBe("View catalogue");
  });
});
