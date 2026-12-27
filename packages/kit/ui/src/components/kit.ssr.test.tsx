// SPDX-License-Identifier: Apache-2.0
// SSR snapshots of the key views (testing-strategy §2.3 "Apps S"). The theme is one attribute on
// <html>: components carry token classes only, so the same markup serves dark (the default)
// and light — asserted below — and the gallery renders both for the eye and for axe.
import type { JSX } from "solid-js";
import { renderToString } from "solid-js/web";
import { describe, expect, it } from "vitest";
import { AUTO_POD, JIGSAW_SQUAD, mirrored, NIGHT_SHIFT } from "../test/fixtures.ts";
import { AgentIdentityPreview } from "./agent-identity-preview.tsx";
import { AgentModeBadge, BillingModeBadge, OperatedBadge, StartsBadge } from "./badge.tsx";
import { AgentCard, PersonCard, TeamCard } from "./cards.tsx";
import { Steps, TimeLogTable } from "./data.tsx";
import { DeployPermission, GateModePicker } from "./gate.tsx";
import { HoursBalance } from "./hours.tsx";
import { ListedPrice } from "./price.tsx";

const SAMPLE_AGENCY = { name: "Sample Agency", website: "https://sample-agency.example.com", verified: true };
const html = (view: () => JSX.Element) => renderToString(view);

const views: Record<string, () => JSX.Element> = {
  "TeamCard billed as a team": () => (
    <TeamCard
      name="Jigsaw Squad"
      tagline="A senior TypeScript pod: one lead, two engineers, one QA"
      billingMode="team_rate"
      teamRate={mirrored(85, "team_hour")}
      members={JIGSAW_SQUAD}
      provider={SAMPLE_AGENCY}
      startsAt="2026-11-10T08:00:00Z"
      actions={[
        {
          label: "Hire on Ever Now",
          href: "https://now.ever.co/@jigsaw-squad",
          external: true,
          variant: "primary",
        },
      ]}
    />
  ),
  "TeamCard billed per member (mixed)": () => (
    <TeamCard
      name="Night Shift"
      billingMode="per_member"
      members={NIGHT_SHIFT}
      provider={{ name: "Demo Agency" }}
    />
  ),
  "TeamCard all automated": () => (
    <TeamCard
      name="Auto Pod"
      billingMode="team_rate"
      members={AUTO_POD}
      provider={{ name: "Demo Agency" }}
      accountable="Sam R."
    />
  ),
  "AgentCard operated": () => (
    <AgentCard
      name="Eider Dune"
      title="Virtual Senior Engineer"
      mode="operated"
      operatorName="Rhea S."
      provider={SAMPLE_AGENCY}
      rate={mirrored(39, "operated_agent_hour")}
      startsAt="2026-11-10T08:00:00Z"
    />
  ),
  "AgentCard automated": () => (
    <AgentCard
      name="Quill Mara"
      title="Virtual QA Engineer"
      mode="automated"
      rate={mirrored(19, "agent_hour")}
    />
  ),
  PersonCard: () => <PersonCard name="Rhea S." title="Lead Engineer" rate={mirrored(49, "hour")} />,
  "AgentModeBadge both modes": () => (
    <>
      <AgentModeBadge mode="operated" />
      <AgentModeBadge mode="automated" />
      <OperatedBadge surface="provider_site" />
    </>
  ),
  "BillingModeBadge both modes": () => (
    <>
      <BillingModeBadge mode="per_member" />
      <BillingModeBadge mode="team_rate" />
    </>
  ),
  ListedPrice: () => (
    <ListedPrice
      price={mirrored(85, "team_hour")}
      billingMode="team_rate"
      blockDiscounts={[{ minHours: 40, percentOff: 10 }]}
      profileUrl="https://now.ever.co/@jigsaw-squad"
    />
  ),
  "HoursBalance with an Ever Now profile": () => (
    <HoursBalance
      used={300}
      bought={600}
      profileUrl="https://now.ever.co/@eider-dune"
      startsAt="2026-11-10T08:00:00Z"
    />
  ),
  "HoursBalance direct": () => <HoursBalance used={300} bought={600} />,
  StartsBadge: () => (
    <>
      <StartsBadge kind="operated" startsAt="2026-11-10T08:00:00Z" timeZone="UTC" />
      <StartsBadge kind="automated" />
    </>
  ),
  GateModePicker: () => (
    <GateModePicker
      value="buyer_approves"
      providerName="Sample Agency"
      trustedKinds={["pr.open", "issue.comment"]}
      waivers={{
        provider_decides: { version: "pd-1", text: "Waiver text." },
        no_gate: { version: "ng-1", text: "Waiver text." },
      }}
      onAccept={() => {}}
    />
  ),
  "DeployPermission automated under no gate": () => (
    <DeployPermission
      agentMode="automated"
      gateMode="no_gate"
      repos={[{ repo: "acme/web", environments: [{ name: "production", enabled: true }] }]}
      mergeEnabled={false}
      onMergeChange={() => {}}
      onDeployChange={() => {}}
    />
  ),
  "AgentIdentityPreview operated and automated": () => (
    <>
      <AgentIdentityPreview
        agentName="Eider Dune"
        providerName="Sample Agency"
        operatorName="Rhea S."
        mode="operated"
        tool="slack"
      />
      <AgentIdentityPreview
        agentName="Quill Mara"
        providerName="Demo Agency"
        mode="automated"
        gateMode="no_gate"
        tool="github"
      />
    </>
  ),
  "Activation steps": () => (
    <Steps
      label="Activation"
      items={[
        { title: "Sign in", state: "done" },
        { title: "Gate mode", state: "current" },
        { title: "Connect tools" },
      ]}
    />
  ),
  TimeLogTable: () => (
    <TimeLogTable
      caption="Time logs"
      onApprove={() => {}}
      rows={[
        {
          id: "a",
          person: "Rhea S.",
          from: "2026-11-09T08:00:00Z",
          to: "2026-11-09T10:30:00Z",
          minutes: 150,
          description: "Review",
          status: "approved",
        },
        {
          id: "b",
          person: "Rhea S.",
          from: "2026-11-10T09:00:00Z",
          to: "2026-11-10T10:00:00Z",
          minutes: 60,
          description: "Pairing",
          status: "pending",
        },
      ]}
    />
  ),
};

describe("SSR snapshots of the key views", () => {
  it.each(Object.keys(views))("%s", (name) => {
    expect(html(views[name] as () => JSX.Element)).toMatchSnapshot();
  });

  it("theme-neutral markup: no theme attribute, no raw colour, no inline style but CSS variables", () => {
    for (const [name, view] of Object.entries(views)) {
      const out = html(view);
      expect(out, name).not.toMatch(/data-theme|prefers-color-scheme/);
      expect(out, name).not.toMatch(/#[0-9a-f]{6}\b/i);
      // Kobalte's visually hidden native inputs (radio, checkbox) carry its own inline style; ours may not.
      const ours = out.replace(/<input [^>]*style="[^"]*clip[^"]*"[^>]*>/g, "<input>");
      for (const style of ours.matchAll(/style="([^"]*)"/g)) {
        for (const decl of (style[1] ?? "").split(";").filter(Boolean)) {
          expect(decl.trim(), `${name}: inline style`).toMatch(/^--/);
        }
      }
    }
  });

  it("no price on the server either without the Ever Now mirror", () => {
    const bad = { amountMinor: 8500, currency: "USD", unit: "team_hour", source: "ever_now" } as never;
    const out = html(() => (
      <TeamCard
        name="Jigsaw Squad"
        billingMode="team_rate"
        teamRate={bad}
        members={[]}
        provider={SAMPLE_AGENCY}
      />
    ));
    expect(out).not.toMatch(/\$\d/);
  });
});
