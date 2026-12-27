// SPDX-License-Identifier: Apache-2.0
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { fireEvent, render, screen, waitFor } from "@solidjs/testing-library";
import { createSignal } from "solid-js";
import { describe, expect, it, vi } from "vitest";
import { appIdentityName, DISCLOSURE_TEMPLATES, disclosureText, type GateMode } from "../lib/disclosure.ts";
import { AgentIdentityPreview } from "./agent-identity-preview.tsx";
import { DeployPermission, GateModePicker } from "./gate.tsx";

const WAIVERS = {
  provider_decides: { version: "pd-2026-10-24", text: "Waiver for the provider-decides mode.\n\nSection 2." },
  no_gate: { version: "ng-2026-10-24", text: "Waiver for the no-gate mode.\n\nSection 2." },
};

function Picker(props: { onAccept: (m: GateMode, v: string | null) => void; initial?: GateMode }) {
  const [mode, setMode] = createSignal<GateMode>(props.initial ?? "buyer_approves");
  return (
    <GateModePicker
      value={mode()}
      providerName="Sample Agency"
      waivers={WAIVERS}
      trustedKinds={["pr.open", "issue.comment"]}
      onAccept={(m, v) => {
        setMode(m);
        props.onAccept(m, v);
      }}
    />
  );
}

describe("GateModePicker", () => {
  it("three modes with their plain sentence; You approve is the default and needs no waiver", () => {
    const onAccept = vi.fn();
    render(() => <Picker onAccept={onAccept} />);
    const radios = screen.getAllByRole("radio") as HTMLInputElement[];
    expect(radios.map((r) => r.value)).toEqual(["buyer_approves", "provider_decides", "no_gate"]);
    expect(radios[0]?.checked).toBe(true);
    expect(
      screen.getByText(/Action kinds Sample Agency marked as trusted run without asking you/),
    ).toBeTruthy();
    expect(screen.getByText("Operated agents keep their operator's review in every mode.")).toBeTruthy();
    expect(screen.getByText("pr.open")).toBeTruthy();
  });

  it("No gate opens the waiver: accept stays disabled until the text was scrolled to the end and ticked", async () => {
    const onAccept = vi.fn();
    render(() => <Picker onAccept={onAccept} />);
    fireEvent.click(screen.getAllByRole("radio")[2] as HTMLElement);
    // synchronously after the click: the dialog is mounted, its "read to the end" check not yet run
    const dialog = screen.getByRole("dialog");
    expect(dialog.textContent).toContain("No gate: waiver");
    const text = dialog.querySelector("[data-waiver-version]") as HTMLElement;
    expect(text.dataset.waiverVersion).toBe("ng-2026-10-24");
    // a long text: not yet read to the end
    Object.defineProperty(text, "scrollHeight", { configurable: true, value: 1000 });
    Object.defineProperty(text, "clientHeight", { configurable: true, value: 200 });
    await Promise.resolve();
    fireEvent.scroll(text);
    const accept = screen.getByRole("button", { name: "Accept and switch" }) as HTMLButtonElement;
    const tick = screen.getByRole("checkbox") as HTMLInputElement;
    expect(accept.disabled).toBe(true);
    expect(tick.disabled).toBe(true);
    expect(onAccept).not.toHaveBeenCalled();
    // scrolled to the end → the checkbox can be ticked → accept enabled
    text.scrollTop = 800;
    fireEvent.scroll(text);
    await waitFor(() => expect(tick.disabled).toBe(false));
    expect(screen.getByText(/I waive all responsibility of the agent, Sample Agency and Ever/)).toBeTruthy();
    fireEvent.click(tick);
    await waitFor(() => expect(accept.disabled).toBe(false));
    fireEvent.click(accept);
    expect(onAccept).toHaveBeenCalledWith("no_gate", "ng-2026-10-24");
  });

  it("keeping the current mode does not switch", async () => {
    const onAccept = vi.fn();
    render(() => <Picker onAccept={onAccept} />);
    fireEvent.click(screen.getAllByRole("radio")[1] as HTMLElement);
    await screen.findByRole("dialog");
    fireEvent.click(screen.getByRole("button", { name: "Keep the current mode" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(onAccept).not.toHaveBeenCalled();
    expect((screen.getAllByRole("radio")[0] as HTMLInputElement).checked).toBe(true);
  });

  it("back to You approve needs no waiver", () => {
    const onAccept = vi.fn();
    render(() => <Picker onAccept={onAccept} initial="no_gate" />);
    fireEvent.click(screen.getAllByRole("radio")[0] as HTMLElement);
    expect(onAccept).toHaveBeenCalledWith("buyer_approves", null);
    expect(screen.queryByRole("dialog")).toBeNull();
  });
});

describe("DeployPermission", () => {
  const repos = [{ repo: "acme/web", environments: [{ name: "production", enabled: true }] }];
  const base = { repos, mergeEnabled: false, onMergeChange: () => {}, onDeployChange: () => {} };

  it("merge and deploy switches; each deploy asks", () => {
    render(() => <DeployPermission agentMode="operated" gateMode="no_gate" {...base} />);
    const switches = screen.getAllByRole("switch");
    expect(switches).toHaveLength(2);
    expect(screen.getByText("Each merge still asks for your approval.")).toBeTruthy();
    expect(screen.getByText("Each deploy will ask for your approval.")).toBeTruthy();
  });

  it("never offers the standing approval to an operated agent, even under No gate", () => {
    render(() => <DeployPermission agentMode="operated" gateMode="no_gate" {...base} />);
    expect(screen.queryByText(/without asking each time/)).toBeNull();
  });

  it("offers it to an automated agent under No gate only, for an enabled environment", () => {
    const { unmount } = render(() => (
      <DeployPermission agentMode="automated" gateMode="buyer_approves" {...base} />
    ));
    expect(screen.queryByText(/without asking each time/)).toBeNull();
    unmount();
    render(() => <DeployPermission agentMode="automated" gateMode="no_gate" {...base} />);
    expect(
      screen.getByText("I approve production deploys to production without asking each time"),
    ).toBeTruthy();
  });

  it("a disabled environment offers no standing approval", () => {
    render(() => (
      <DeployPermission
        agentMode="automated"
        gateMode="no_gate"
        {...base}
        repos={[{ repo: "acme/web", environments: [{ name: "production", enabled: false }] }]}
      />
    ));
    expect(screen.queryByText(/without asking each time/)).toBeNull();
    expect(screen.getByText("Off: the agent cannot deploy here.")).toBeTruthy();
  });
});

describe("AgentIdentityPreview: via Ever, never the product name, never the Ops label", () => {
  it("the operated template is the canonical one of crates/core/src/disclosure.rs (no drift)", () => {
    const rust = readFileSync(
      join(import.meta.dirname, "../../../../../crates/core/src/disclosure.rs"),
      "utf8",
    );
    const canonical = rust.match(/"(Hi, I'm \{agent\}[^"]*)"/)?.[1];
    expect(canonical).toBe(DISCLOSURE_TEMPLATES.operated);
  });

  it("operated: name '<Agent> · Ever' and the disclosure with the operator", () => {
    const { container } = render(() => (
      <AgentIdentityPreview
        agentName="Eider Dune"
        providerName="Sample Agency"
        operatorName="Rhea S."
        mode="operated"
        tool="slack"
      />
    ));
    expect(container.querySelector("[data-app-name]")?.textContent).toBe("Eider Dune · Ever");
    expect(container.querySelector("[data-disclosure]")?.textContent).toBe(
      "Hi, I'm Eider Dune, an AI agent operated by Sample Agency via Ever. Rhea S. supervises my work.",
    );
    expect(container.textContent).not.toMatch(/Ever Ops\b/);
    expect(container.querySelector("[data-badge='operated']")).toBeNull();
  });

  it("automated: the intro follows the gate mode; deploys still wait unless the standing consent was given", () => {
    const base = { agent: "Quill Mara", provider: "Demo Agency", mode: "automated" as const };
    expect(disclosureText({ ...base })).toBe(
      "Hi, I'm Quill Mara, a fully automated AI agent by Demo Agency via Ever. No person reviews each step; anything that can't be undone waits for your approval.",
    );
    expect(disclosureText({ ...base, gateMode: "no_gate" })).toMatch(
      /act without step-by-step approval\. Deploys still wait for your approval\.$/,
    );
    expect(disclosureText({ ...base, gateMode: "no_gate", deployConsent: true })).not.toMatch(
      /Deploys still wait/,
    );
    expect(disclosureText({ ...base, team: "Night Shift" })).toMatch(
      /^Hi, I'm Quill Mara from Night Shift, a fully automated/,
    );
    expect(disclosureText({ agent: "A", provider: "P", operator: "O", team: "T", mode: "operated" })).toBe(
      "Hi, I'm A from T, an AI agent operated by P via Ever. O leads the team.",
    );
    expect(appIdentityName("Quill Mara")).toBe("Quill Mara · Ever");
  });
});
