// SPDX-License-Identifier: Apache-2.0
// Shared fixtures for the kit's tests and the gallery: Sample Agency's launch teams (teams-spec §6) with
// prices as Ever Now listing values, mirrored with a read time (the only way the kit shows a price).

import type { TeamMember } from "../components/cards.tsx";
import type { MirroredPrice } from "../lib/price.ts";

export const READ_AT = "2026-10-24T17:05:00Z";

export function mirrored(dollars: number, unit: MirroredPrice["unit"]): MirroredPrice {
  return { amountMinor: dollars * 100, currency: "USD", unit, source: "ever_now", readAt: READ_AT };
}

export const JIGSAW_SQUAD: TeamMember[] = [
  { name: "Rhea S.", kind: "human", role: "lead", rate: mirrored(49, "hour") },
  {
    name: "Eider Dune",
    kind: "agent",
    role: "engineer",
    mode: "operated",
    operatorName: "Rhea S.",
    rate: mirrored(39, "operated_agent_hour"),
  },
  {
    name: "Lantern Quail",
    kind: "agent",
    role: "engineer",
    mode: "operated",
    operatorName: "Rhea S.",
    rate: mirrored(39, "operated_agent_hour"),
  },
  {
    name: "Dapple Otter",
    kind: "agent",
    role: "qa",
    mode: "operated",
    operatorName: "Musa E.",
    rate: mirrored(19, "operated_agent_hour"),
  },
];

/** A demo agency's mixed team: a human lead, an operated agent and an automated agent. */
export const NIGHT_SHIFT: TeamMember[] = [
  { name: "Ana P.", kind: "human", role: "lead", rate: mirrored(45, "hour") },
  {
    name: "Vero Tal",
    kind: "agent",
    role: "engineer",
    mode: "operated",
    operatorName: "Ana P.",
    rate: mirrored(29, "operated_agent_hour"),
    instances: 1,
    state: "working",
  },
  {
    name: "Quill Mara",
    kind: "agent",
    role: "qa",
    mode: "automated",
    rate: mirrored(19, "agent_hour"),
    instances: 2,
    state: "waiting",
  },
];

/** An all-automated team: no human member, so the provider's responsible admin is accountable. */
export const AUTO_POD: TeamMember[] = [
  { name: "Tarn Ilse", kind: "agent", role: "engineer", mode: "automated", rate: mirrored(29, "agent_hour") },
  { name: "Wren Odo", kind: "agent", role: "qa", mode: "automated", rate: mirrored(19, "agent_hour") },
];
