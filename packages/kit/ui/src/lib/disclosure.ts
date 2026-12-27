// SPDX-License-Identifier: Apache-2.0
/**
 * How an agent introduces itself inside a buyer's tool (connector-gateway-spec `disclose.intro`;
 * the "via Ever" rule): the platform is named **"via Ever"** only — never with the product's own name — and the
 * shared app identity is "<Agent> · Ever". The operated template is the canonical one in
 * `crates/core/src/disclosure.rs` (a test keeps the two equal); the apps never type these strings.
 */
import type { AgentMode } from "./copy.ts";

export type GateMode = "buyer_approves" | "provider_decides" | "no_gate";

export const DISCLOSURE_TEMPLATES = {
  operated: "Hi, I'm {agent}, an AI agent operated by {provider} via Ever. {operator} supervises my work.",
  operatedTeam:
    "Hi, I'm {agent} from {team}, an AI agent operated by {provider} via Ever. {operator} leads the team.",
  automated: {
    buyer_approves:
      "Hi, I'm {agent}{fromTeam}, a fully automated AI agent by {provider} via Ever. No person reviews each step; anything that can't be undone waits for your approval.",
    provider_decides:
      "Hi, I'm {agent}{fromTeam}, a fully automated AI agent by {provider} via Ever. No person reviews each step; {provider} has cleared some kinds of steps in advance, and anything else that can't be undone waits for your approval.",
    no_gate:
      "Hi, I'm {agent}{fromTeam}, a fully automated AI agent by {provider} via Ever. No person reviews each step and, as your team chose, I act without step-by-step approval.",
  },
  deploysStillWait: "Deploys still wait for your approval.",
  appName: "{agent} · Ever",
} as const;

export interface DisclosureInput {
  agent: string;
  provider: string;
  mode: AgentMode;
  operator?: string;
  team?: string;
  /** Automated agents: the engagement's gate mode (default `buyer_approves`). */
  gateMode?: GateMode;
  /** Automated under `no_gate`: the owner's standing production-deploy consent. */
  deployConsent?: boolean;
}

function fill(template: string, vars: Record<string, string>): string {
  return template.replace(/\{(\w+)\}/g, (_, k: string) => vars[k] ?? "");
}

/** The intro line the agent posts in the buyer's tool. */
export function disclosureText(d: DisclosureInput): string {
  const vars = {
    agent: d.agent,
    provider: d.provider,
    operator: d.operator ?? "",
    team: d.team ?? "",
    fromTeam: d.team ? ` from ${d.team}` : "",
  };
  if (d.mode === "operated") {
    return fill(d.team ? DISCLOSURE_TEMPLATES.operatedTeam : DISCLOSURE_TEMPLATES.operated, vars);
  }
  const mode = d.gateMode ?? "buyer_approves";
  const text = fill(DISCLOSURE_TEMPLATES.automated[mode], vars);
  return mode === "no_gate" && !d.deployConsent ? `${text} ${DISCLOSURE_TEMPLATES.deploysStillWait}` : text;
}

/** "Eider Dune · Ever" — the shared app identity in the buyer's tool. */
export function appIdentityName(agent: string): string {
  return fill(DISCLOSURE_TEMPLATES.appName, { agent });
}
