// SPDX-License-Identifier: Apache-2.0
/**
 * The kit's fixed copy (ui-kit-spec §3). These strings are part of the component contract — product
 * decisions, not per-surface choices — so they live here once and are not editable per team or app:
 *
 * - badge labels exactly **Human**, **Agent**, **Team**, **Operated**, **Automated**; never
 *   "Managed Agents" as a brand;
 * - the Operated mark is the small label **"Ops"** with the word "Operated"; its description depends
 *   on the surface it renders on (Ever Now, a provider site such as sample-agency.example.com — no Ever Ops wording,
 *   or Ever Ops itself);
 * - the billing-mode labels and their one-sentence explanations (teams-spec §3);
 * - the price units ("operated agent-hour") and the "on Ever Now" label of mirrored prices
 *   (Now-vs-Ops: Ever Ops never shows a price it did not read from Ever Now).
 */

/** Where a badge renders; decides the Operated mark's description (ui-kit-spec §3 `OperatedBadge`). */
export type BadgeSurface = "ever_ops" | "ever_now" | "provider_site";

export const KIND_LABEL = { human: "Human", agent: "Agent", team: "Team" } as const;
export type Kind = keyof typeof KIND_LABEL;

export const OPERATED = {
  mark: "Ops",
  label: "Operated",
  /** Read after the visible word by assistive technology: "Operated — <description>". */
  description: {
    ever_ops: "a human operator runs this agent",
    ever_now: "a human operator runs this agent through Ever Ops",
    provider_site: "a human engineer operates this agent",
  },
  /** The hover tooltip per surface (supplementary; the word "Operated" is always visible). */
  tooltip: {
    ever_ops: "A human operator drives this agent and reviews its work before it reaches you",
    ever_now: "Operated — a human operator runs this agent through Ever Ops",
    provider_site: "Operated — a human engineer operates this agent",
  },
} as const;

export const AUTOMATED = {
  label: "Automated",
  description: "fully automated, no operator",
  tooltip: "Fully automated: no operator. You choose how its irreversible steps are approved.",
} as const;

export type AgentMode = "operated" | "automated";

export const BILLING_MODE = {
  per_member: {
    label: "Billed per member",
    sentence:
      "You pay each member's own hourly rate, only for the minutes that member actually works. Idle members cost nothing.",
  },
  team_rate: {
    label: "Billed as a team",
    sentence: "One team rate per hour. An hour counts whenever at least one team member is working.",
  },
} as const;
export type BillingMode = keyof typeof BILLING_MODE;

export const PRICE_UNIT = {
  operated_agent_hour: "per operated agent-hour",
  agent_hour: "per agent-hour",
  team_hour: "per team-hour",
  hour: "per hour",
} as const;
export type PriceUnit = keyof typeof PRICE_UNIT;

export const PRICE_SOURCE_LABEL = "on Ever Now";
export const BUY_MORE_HOURS = "Buy more hours on Ever Now";
export const OPENS_EVER_NOW = "(opens Ever Now)";
export const OPENS_EXTERNAL = "(opens another site)";

export const TEAM_ROLE_LABEL = {
  lead: "Lead",
  engineer: "Engineer",
  qa: "QA",
  pm: "PM",
  design: "Design",
  specialist: "Specialist",
} as const;
export type TeamRole = keyof typeof TEAM_ROLE_LABEL;

export const INSTANCE_STATE_LABEL = {
  provisioning: "Provisioning",
  ready: "Ready",
  working: "Working",
  waiting: "Waiting",
  paused: "Paused",
  suspended: "Suspended",
  failed: "Failed",
  archived: "Archived",
} as const;
export type InstanceStateName = keyof typeof INSTANCE_STATE_LABEL;

export const THEME_TOGGLE = { toLight: "Light theme", toDark: "Dark theme" } as const;
