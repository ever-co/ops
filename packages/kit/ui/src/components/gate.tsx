// SPDX-License-Identifier: Apache-2.0
import { createSignal, For, Show } from "solid-js";
import { cn } from "../lib/cn.ts";
import type { AgentMode } from "../lib/copy.ts";
import type { GateMode } from "../lib/disclosure.ts";
import { Badge } from "./badge.tsx";
import { Button } from "./button.tsx";
import { Checkbox, RadioGroup, Switch } from "./choice.tsx";
import { Dialog } from "./overlay.tsx";

/** The picker's fixed copy (customer-app-spec §3.5). `{provider}` is filled in. */
export const GATE_MODE_COPY: Record<GateMode, { label: string; sentence: string; waiver: string | null }> = {
  buyer_approves: {
    label: "You approve",
    sentence:
      "Automated agents' actions that can't be undone (delete, spend, messages to outsiders) wait for you; operated agents' work is reviewed by their operator first.",
    waiver: null,
  },
  provider_decides: {
    label: "The provider decides",
    sentence:
      "Action kinds {provider} marked as trusted run without asking you; anything else still waits for you.",
    waiver: "I waive claims for damages against {provider} and Ever for actions taken in this mode.",
  },
  no_gate: {
    label: "No gate",
    sentence:
      "The automated agents act fully autonomously; nothing waits for you except merges and production deploys (deploys not at all if you gave the separate standing approval).",
    waiver: "I waive all responsibility of the agent, {provider} and Ever for actions taken in this mode.",
  },
};

export const OPERATOR_GATE_NOTE = "Operated agents keep their operator's review in every mode.";

const withProvider = (s: string, provider: string) => s.replaceAll("{provider}", provider);

/** A versioned waiver (the full legal text; the acceptance stores the version). */
export interface Waiver {
  version: string;
  /** The full text, paragraphs separated by blank lines. */
  text: string;
}

export interface GateModePickerProps {
  value: GateMode;
  providerName: string;
  /** The full waiver texts for the two modes that need one. */
  waivers: { provider_decides: Waiver; no_gate: Waiver };
  /** The provider's trusted action kinds (listed under "The provider decides"). */
  trustedKinds?: string[];
  /**
   * Called once a mode is in force: `buyer_approves` at once (no waiver), the other two only after
   * the full waiver text was scrolled to the end and accepted (the version is passed on).
   */
  onAccept: (mode: GateMode, waiverVersion: string | null) => void;
  /** Form field names for a plain POST (`gate_mode`, `waiver_version`). */
  name?: string;
  disabled?: boolean;
  class?: string;
}

/**
 * The engagement's gate mode: "You approve" (default, no waiver), "The provider decides" and
 * "No gate" (each with its waiver, which must be scrolled and accepted). Owner-only with a fresh
 * sign-in — the app enforces that (step-up); the picker only renders and collects.
 */
export function GateModePicker(props: GateModePickerProps) {
  const [pending, setPending] = createSignal<Exclude<GateMode, "buyer_approves"> | null>(null);
  const [readToEnd, setReadToEnd] = createSignal(false);
  const [accepted, setAccepted] = createSignal(false);
  const [version, setVersion] = createSignal<string | null>(null);

  const choose = (mode: string) => {
    const m = mode as GateMode;
    if (m === props.value) return;
    if (m === "buyer_approves") {
      setVersion(null);
      props.onAccept(m, null);
      return;
    }
    setReadToEnd(false);
    setAccepted(false);
    setPending(m);
  };
  const close = () => setPending(null);
  const accept = () => {
    const m = pending();
    if (!m || !accepted() || !readToEnd()) return;
    const v = props.waivers[m].version;
    setVersion(v);
    setPending(null);
    props.onAccept(m, v);
  };
  const onScroll = (el: HTMLElement) => {
    if (el.scrollTop + el.clientHeight >= el.scrollHeight - 4) setReadToEnd(true);
  };

  return (
    <div class={cn("flex flex-col gap-3", props.class)} data-gate-picker>
      <RadioGroup
        label="Who approves irreversible steps"
        variant="cards"
        value={props.value}
        onChange={choose}
        disabled={props.disabled}
        description={OPERATOR_GATE_NOTE}
        options={(["buyer_approves", "provider_decides", "no_gate"] as const).map((m) => ({
          value: m,
          label: (
            <span class="inline-flex flex-wrap items-center gap-2">
              {GATE_MODE_COPY[m].label}
              <Show when={m === "buyer_approves"}>
                <Badge variant="neutral">Default</Badge>
              </Show>
              <Show when={GATE_MODE_COPY[m].waiver}>
                <Badge variant="warning">Waiver</Badge>
              </Show>
            </span>
          ),
          description: (
            <>
              {withProvider(GATE_MODE_COPY[m].sentence, props.providerName)}
              <Show when={m === "provider_decides" && (props.trustedKinds?.length ?? 0) > 0}>
                <span class="mt-1 block">
                  Trusted by {props.providerName}:{" "}
                  <For each={props.trustedKinds}>
                    {(k, i) => (
                      <>
                        <code class="font-mono text-xs">{k}</code>
                        {i() < (props.trustedKinds?.length ?? 0) - 1 ? ", " : ""}
                      </>
                    )}
                  </For>
                </span>
              </Show>
            </>
          ),
        }))}
      />
      <Show when={props.name}>
        <input type="hidden" name={`${props.name}_mode`} value={props.value} />
        <input type="hidden" name={`${props.name}_waiver_version`} value={version() ?? ""} />
      </Show>
      <Dialog
        open={pending() !== null}
        onOpenChange={(open) => {
          if (!open) close();
        }}
        title={`${pending() ? GATE_MODE_COPY[pending() as GateMode].label : ""}: waiver`}
        description="Read the full text to the end, then accept it. The acceptance is recorded with this version."
        size="lg"
        footer={
          <>
            <Button variant="secondary" onClick={close}>
              Keep the current mode
            </Button>
            <Button onClick={accept} disabled={!accepted() || !readToEnd()}>
              Accept and switch
            </Button>
          </>
        }
      >
        <Show when={pending()}>
          {(m) => (
            <>
              <section
                aria-label="Waiver text"
                // biome-ignore lint/a11y/noNoninteractiveTabindex: a region that scrolls must take keyboard focus
                tabindex="0"
                class="focus-ring max-h-64 overflow-auto rounded-md border border-line bg-surface-2 p-3 whitespace-pre-line"
                onScroll={(e) => onScroll(e.currentTarget)}
                ref={(el) => queueMicrotask(() => onScroll(el))}
                data-waiver-version={props.waivers[m()].version}
              >
                {withProvider(props.waivers[m()].text, props.providerName)}
              </section>
              <p class="m-0 text-xs text-muted">
                Version {props.waivers[m()].version}
                {readToEnd() ? "" : " · scroll to the end to accept"}
              </p>
              <Checkbox
                label={withProvider(GATE_MODE_COPY[m()].waiver ?? "", props.providerName)}
                checked={accepted()}
                onChange={setAccepted}
                disabled={!readToEnd()}
              />
            </>
          )}
        </Show>
      </Dialog>
    </div>
  );
}

export interface DeployEnvironment {
  /** "production", "staging", … */
  name: string;
  enabled: boolean;
  /** Automated agents under `no_gate`: the separate standing approval. */
  standingConsent?: boolean;
}

export interface DeployPermissionProps {
  agentMode: AgentMode;
  gateMode: GateMode;
  repos: Array<{ repo: string; environments: DeployEnvironment[] }>;
  mergeEnabled: boolean;
  onMergeChange: (enabled: boolean) => void;
  onDeployChange: (repo: string, env: string, enabled: boolean) => void;
  /** Only offered for an automated agent under `no_gate` (and only for an enabled environment). */
  onStandingConsentChange?: (repo: string, env: string, given: boolean) => void;
  disabled?: boolean;
  class?: string;
}

/**
 * Merges and deploys need the client's explicit approval in every mode: off by default per
 * environment; enabling one means "each deploy will ask for your approval". Only an **automated**
 * agent under **No gate** offers the separate standing approval of production deploys — never
 * for operated agents, never for merges.
 */
export function DeployPermission(props: DeployPermissionProps) {
  const standingAllowed = () => props.agentMode === "automated" && props.gateMode === "no_gate";
  return (
    <div class={cn("flex flex-col gap-4", props.class)} data-deploy-permission>
      <Switch
        label="Agent may merge"
        description="Each merge still asks for your approval."
        checked={props.mergeEnabled}
        onChange={props.onMergeChange}
        disabled={props.disabled}
      />
      <For each={props.repos}>
        {(r) => (
          <fieldset class="m-0 flex flex-col gap-3 rounded-md border border-line p-3">
            <legend class="px-1 font-mono text-xs text-muted">{r.repo}</legend>
            <For each={r.environments}>
              {(env) => (
                <div class="flex flex-col gap-2">
                  <Switch
                    label={`Agent may deploy to ${env.name}`}
                    description={
                      env.enabled
                        ? "Each deploy will ask for your approval."
                        : "Off: the agent cannot deploy here."
                    }
                    checked={env.enabled}
                    onChange={(on) => props.onDeployChange(r.repo, env.name, on)}
                    disabled={props.disabled}
                  />
                  <Show when={standingAllowed() && env.enabled}>
                    <Checkbox
                      class="ms-1 rounded-md border border-warn-fg bg-warn-bg p-2"
                      label={`I approve production deploys to ${env.name} without asking each time`}
                      description="A separate consent, not part of the waiver. It is withdrawn automatically if the gate mode changes and never applies to merges."
                      checked={env.standingConsent ?? false}
                      onChange={(given) => props.onStandingConsentChange?.(r.repo, env.name, given)}
                      disabled={props.disabled}
                    />
                  </Show>
                </div>
              )}
            </For>
          </fieldset>
        )}
      </For>
    </div>
  );
}
