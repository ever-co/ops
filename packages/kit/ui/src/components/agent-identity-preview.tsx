// SPDX-License-Identifier: Apache-2.0
// How an agent appears inside a buyer's tool (ui-kit-spec §3 `AgentIdentityPreview`).
// Rule (tools/check-ui-kit.mjs `via-ever`): this file never names the product and never renders the
// Operated mark — inside a buyer's tool the platform is "via Ever" only.
import { Show } from "solid-js";
import { cn } from "../lib/cn.ts";
import type { AgentMode } from "../lib/copy.ts";
import { appIdentityName, disclosureText, type GateMode } from "../lib/disclosure.ts";
import { Avatar } from "./avatar.tsx";
import { Card } from "./card.tsx";

export type BuyerTool = "slack" | "github" | "telegram" | "discord" | "email";

const TOOL: Record<BuyerTool, { name: string; botLabel: string }> = {
  slack: { name: "Slack", botLabel: "App" },
  github: { name: "GitHub", botLabel: "bot" },
  telegram: { name: "Telegram", botLabel: "bot" },
  discord: { name: "Discord", botLabel: "App" },
  email: { name: "e-mail", botLabel: "AI agent" },
};

export interface AgentIdentityPreviewProps {
  agentName: string;
  providerName: string;
  operatorName?: string;
  teamName?: string;
  mode: AgentMode;
  /** Automated agents: the engagement's gate mode decides the intro (default `buyer_approves`). */
  gateMode?: GateMode;
  deployConsent?: boolean;
  tool: BuyerTool;
  avatarSrc?: string;
  class?: string;
}

/** A faithful preview of the agent's name and first message in the buyer's tool. */
export function AgentIdentityPreview(props: AgentIdentityPreviewProps) {
  const tool = () => TOOL[props.tool];
  const text = () =>
    disclosureText({
      agent: props.agentName,
      provider: props.providerName,
      operator: props.operatorName,
      team: props.teamName,
      mode: props.mode,
      gateMode: props.gateMode,
      deployConsent: props.deployConsent,
    });
  return (
    <Card as="figure" padding="md" class={cn("m-0", props.class)} data-tool={props.tool}>
      <figcaption class="text-xs font-medium tracking-wide text-muted uppercase">
        How {props.agentName} appears in {tool().name}
      </figcaption>
      <div class="flex items-start gap-3 rounded-md bg-surface-2 p-3">
        <Avatar name={props.agentName} kind="agent" src={props.avatarSrc} size={32} decorative />
        <div class="flex min-w-0 flex-col gap-1">
          <p class="m-0 flex flex-wrap items-center gap-x-2 text-sm">
            <span class="font-semibold text-fg" data-app-name>
              {appIdentityName(props.agentName)}
            </span>{" "}
            <span class="rounded-sm border border-line-strong px-1 text-xs text-muted">
              {tool().botLabel}
            </span>
            <Show when={props.tool === "email"}>
              <span class="text-xs text-muted">to you</span>
            </Show>
          </p>
          <p class="m-0 text-sm text-fg" data-disclosure>
            {text()}
          </p>
        </div>
      </div>
    </Card>
  );
}
