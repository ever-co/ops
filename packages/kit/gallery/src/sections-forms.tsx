// SPDX-License-Identifier: Apache-2.0
// Gallery sections for forms, overlays, menus, tabs and the gate / deploy / identity components.
// Overlay triggers carry `data-gallery-open`: the a11y gate opens each one and runs axe on it.
import {
  Accordion,
  AgentIdentityPreview,
  Button,
  Card,
  Checkbox,
  Combobox,
  ContextMenu,
  type DeployEnvironment,
  DeployPermission,
  Dialog,
  Drawer,
  DropdownMenu,
  type GateMode,
  GateModePicker,
  HoursInput,
  HoverCard,
  IconButton,
  MoneyInput,
  Popover,
  RadioGroup,
  Select,
  Sheet,
  Switch,
  showToast,
  Tabs,
  Textarea,
  TextField,
  Toaster,
  Tooltip,
} from "@ever-ops/ui";
import type { JSX } from "solid-js";
import { createSignal } from "solid-js";
import type { GallerySection } from "./sections.tsx";

function Specimen(props: { label: string; children: JSX.Element }) {
  return (
    <figure class="m-0 flex flex-col gap-2">
      <figcaption class="text-xs font-medium tracking-wide text-muted uppercase">{props.label}</figcaption>
      <div class="flex flex-wrap items-start gap-3">{props.children}</div>
    </figure>
  );
}

const ORGS = [
  { value: "acme", label: "Acme Inc." },
  { value: "globex", label: "Globex", description: "2 engagements" },
  { value: "initech", label: "Initech", disabled: true },
];

const WAIVERS = {
  provider_decides: {
    version: "waiver-provider-decides-2026-10-24",
    text: "Sample waiver text for the gallery (the real text comes from the legal pack, versioned).\n\n1. In this mode the action kinds {provider} marked as trusted run without asking you.\n\n2. You waive claims for damages against {provider} and Ever for actions taken in this mode.\n\n3. Operated agents keep their operator's review.\n\n4. Merges and production deploys still need your approval.",
  },
  no_gate: {
    version: "waiver-no-gate-2026-10-24",
    text: "Sample waiver text for the gallery (the real text comes from the legal pack, versioned).\n\n1. In this mode the automated agents act fully autonomously.\n\n2. You waive all responsibility of the agent, {provider} and Ever for actions taken in this mode.\n\n3. Merges and production deploys still need your approval unless you give the separate standing approval.\n\n4. Operated agents keep their operator's review.",
  },
};

const x = (
  <svg aria-hidden="true" viewBox="0 0 24 24" class="size-4 fill-none stroke-current stroke-2">
    <circle cx="5" cy="12" r="1" />
    <circle cx="12" cy="12" r="1" />
    <circle cx="19" cy="12" r="1" />
  </svg>
);

function GateDemo() {
  const [mode, setMode] = createSignal<GateMode>("buyer_approves");
  const [accepted, setAccepted] = createSignal<string | null>(null);
  return (
    <div class="flex flex-col gap-3">
      <GateModePicker
        value={mode()}
        providerName="Sample Agency"
        trustedKinds={["pr.open", "issue.comment", "branch.create"]}
        waivers={WAIVERS}
        onAccept={(m, v) => {
          setMode(m);
          setAccepted(v);
        }}
      />
      <p class="m-0 text-xs text-muted" aria-live="polite">
        In force: <code class="font-mono">{mode()}</code>
        {accepted() ? ` · waiver ${accepted()}` : " · no waiver"}
      </p>
    </div>
  );
}

function DeployDemo(props: { agentMode: "operated" | "automated"; gateMode: GateMode }) {
  const [merge, setMerge] = createSignal(false);
  const [envs, setEnvs] = createSignal<DeployEnvironment[]>([
    { name: "staging", enabled: true },
    { name: "production", enabled: true, standingConsent: false },
  ]);
  return (
    <DeployPermission
      agentMode={props.agentMode}
      gateMode={props.gateMode}
      mergeEnabled={merge()}
      onMergeChange={setMerge}
      repos={[{ repo: "acme/web", environments: envs() }]}
      onDeployChange={(_, env, on) =>
        setEnvs((all) => all.map((e) => (e.name === env ? { ...e, enabled: on } : e)))
      }
      onStandingConsentChange={(_, env, given) =>
        setEnvs((all) => all.map((e) => (e.name === env ? { ...e, standingConsent: given } : e)))
      }
    />
  );
}

export const FORM_SECTIONS: GallerySection[] = [
  {
    slug: "fields",
    title: "Text fields",
    summary:
      "TextField / Input / Textarea on Kobalte: label, description and error wired by ids; MoneyInput and HoursInput take integer minor units / minutes and announce the formatted value. Plain HTML forms, no client form library.",
    usage: `<TextField label="Work e-mail" name="email" type="email" error={errors.fields.work_email} />\n<HoursInput label="Weekly cap" value={600} onChange={setCap} />`,
    dos: ["Map problem+json errors with problemToFormErrors().", "Give every field a visible label."],
    donts: ["Never use a placeholder as the label.", "Never use MoneyInput for a buyer price (Ever Now's)."],
    Demo: () => (
      <div class="grid gap-4 sm:grid-cols-2">
        <TextField
          label="Work e-mail"
          name="email"
          type="email"
          description="We send the sign-in link here."
        />
        <TextField label="Repository" name="repo" prefix="github.com/" placeholder="acme/web" />
        <TextField
          label="Kickoff brief"
          name="brief"
          multiline
          description="What should the agent do first?"
        />
        <TextField label="Organization name" name="org" error="That name is taken." required />
        <MoneyInput
          label="Ever One cost cap per month"
          name="cap"
          value={25000}
          description="Usage above the cap pauses the agent."
        />
        <HoursInput label="Weekly hours cap" name="weekly" value={600} />
        <Textarea label="Notes" name="notes" autoResize />
        <TextField label="Read-only" name="ro" value="ops_org_01JC…" readOnly />
      </div>
    ),
  },
  {
    slug: "choices",
    title: "Select, combobox, checkbox, radio, switch",
    summary:
      "Kobalte primitives with the kit's frame: listbox semantics and typeahead, radio cards, switches with descriptions; hidden native inputs keep plain forms working.",
    usage: `<Select label="Organization" name="org" options={orgs} />\n<RadioGroup label="Retention" variant="cards" options={…} />\n<Switch label="Agent may merge" description="Each merge still asks." />`,
    dos: ["Use radio cards for a few consequential choices."],
    donts: ["Never pre-tick a consent."],
    Demo: () => (
      <div class="grid gap-5 sm:grid-cols-2">
        <Select label="Organization" name="org" options={ORGS} defaultValue="acme" />
        <Combobox
          label="Agent"
          name="agent"
          options={[
            { value: "eider", label: "Eider Dune" },
            { value: "lantern", label: "Lantern Quail" },
            { value: "quill", label: "Quill Mara" },
          ]}
        />
        <Checkbox
          label="E-mail me the daily report"
          description="Sent at 18:00 in your time zone."
          defaultChecked
        />
        <Checkbox label="I accept the operations terms" error="Accept the terms to continue." />
        <RadioGroup
          label="Retention after offboarding"
          variant="cards"
          defaultValue="30"
          options={[
            { value: "7", label: "7 days" },
            { value: "30", label: "30 days", description: "The default." },
            { value: "180", label: "180 days" },
          ]}
        />
        <div class="flex flex-col gap-3">
          <Switch label="Agent may merge" description="Each merge still asks for your approval." />
          <Switch label="Daily report" defaultChecked />
        </div>
      </div>
    ),
  },
  {
    slug: "overlays",
    title: "Dialog, sheet, drawer, popover, tooltip, hover card",
    summary:
      "Kobalte overlays: focus trap and labelled dialogs, Escape and outside click close (unless a step must be finished), sheets on the logical edge, tooltips only as supplements.",
    usage: `<Dialog title="Pause Eider Dune" trigger={(p) => <Button {...p}>Pause</Button>} footer={…}>…</Dialog>`,
    dos: ["Put destructive buttons inside dialogs.", "Name every dialog by its title."],
    donts: ["Never hide essential information in a tooltip."],
    Demo: () => (
      <div class="flex flex-col gap-4">
        <Specimen label="Modal">
          <Dialog
            title="Pause Eider Dune"
            description="The agent stops after its current step; its instance hibernates."
            trigger={(p) => (
              <Button {...p} variant="secondary" data-gallery-open>
                Open dialog
              </Button>
            )}
            footer={
              <>
                <Button variant="secondary">Cancel</Button>
                <Button variant="danger">Pause</Button>
              </>
            }
          >
            <p class="m-0">Hours already worked stay on the work diary.</p>
          </Dialog>
          <Sheet
            title="Engagement filters"
            trigger={(p) => (
              <Button {...p} variant="secondary" data-gallery-open>
                Open sheet
              </Button>
            )}
          >
            <Select label="Provider" options={[{ value: "sample-agency", label: "Sample Agency" }]} />
          </Sheet>
          <Drawer
            title="Approve the deploy"
            trigger={(p) => (
              <Button {...p} variant="secondary" data-gallery-open>
                Open drawer
              </Button>
            )}
          >
            <p class="m-0">acme/web → production, requested by Quill Mara.</p>
          </Drawer>
        </Specimen>
        <Specimen label="Anchored">
          <Popover
            title="Gate mode"
            trigger={(p) => (
              <Button {...p} variant="ghost" data-gallery-open>
                Open popover
              </Button>
            )}
          >
            <p class="m-0">Irreversible steps of automated agents wait for you.</p>
          </Popover>
          <Tooltip
            content="Pause the agent after its current step"
            trigger={(p) => <IconButton {...p} label="More actions" variant="secondary" icon={x} />}
          />
          <HoverCard
            trigger={(p) => (
              <a {...p} href="#eider" class="text-link">
                Eider Dune
              </a>
            )}
          >
            <p class="m-0 font-semibold">Eider Dune</p>
            <p class="m-0 text-muted">Virtual Senior Engineer · operated by Rhea S.</p>
          </HoverCard>
        </Specimen>
      </div>
    ),
  },
  {
    slug: "menus-tabs",
    title: "Menus, tabs, accordion, toast",
    summary:
      "DropdownMenu and ContextMenu from data (items, checkbox / radio items, groups, shortcuts); Tabs (line or pill); Accordion with real headings; toasts in one polite region.",
    usage: `<DropdownMenu trigger={(p) => <IconButton {...p} label="More" icon={…} />} entries={[{ kind: "item", label: "Pause" }]} />\n<Tabs label="Engagement" items={[…]} />\nshowToast({ title: "Saved" })`,
    dos: ["Offer every context-menu action somewhere visible too."],
    donts: ["Never put the only copy of an action in a context menu."],
    Demo: () => {
      const [sort, setSort] = createSignal("recent");
      const [diary, setDiary] = createSignal(true);
      return (
        <div class="flex flex-col gap-5">
          <Toaster />
          <Specimen label="Menus and toast">
            <DropdownMenu
              trigger={(p) => (
                <Button {...p} variant="secondary" data-gallery-open>
                  Engagement actions
                </Button>
              )}
              entries={[
                { kind: "item", label: "Pause", shortcut: "P" },
                { kind: "item", label: "Open the work diary" },
                { kind: "separator" },
                { kind: "checkbox", label: "Show the diary", checked: diary(), onChange: setDiary },
                {
                  kind: "radio",
                  label: "Sort",
                  value: sort(),
                  onChange: setSort,
                  options: [
                    { value: "recent", label: "Most recent" },
                    { value: "hours", label: "Most hours" },
                  ],
                },
                { kind: "separator" },
                { kind: "item", label: "Archive", danger: true },
              ]}
            />
            <Button
              variant="secondary"
              onClick={() =>
                showToast({ title: "Saved", description: "The gate mode is in force.", variant: "success" })
              }
            >
              Show a toast
            </Button>
            <ContextMenu
              class="rounded-md border border-dashed border-line-strong px-3 py-2 text-sm text-muted"
              entries={[{ kind: "item", label: "Copy the engagement link" }]}
            >
              Right-click here
            </ContextMenu>
          </Specimen>
          <Tabs
            label="Engagement"
            items={[
              {
                value: "overview",
                label: "Overview",
                content: <p class="m-0">Scope, hours and the team.</p>,
              },
              {
                value: "diary",
                label: "Diary",
                content: <p class="m-0">What the agents did, hour by hour.</p>,
              },
              { value: "approvals", label: "Approvals", content: <p class="m-0">Waiting for you: 2.</p> },
            ]}
          />
          <Tabs
            label="Hours view"
            variant="pill"
            items={[
              { value: "day", label: "Day", content: <p class="m-0">Today: 4 h 06 min.</p> },
              { value: "week", label: "Week", content: <p class="m-0">This week: 18 h 30 min.</p> },
            ]}
          />
          <Accordion
            items={[
              {
                value: "start",
                title: "When can my trial start?",
                content: (
                  <p class="m-0">At the next free operator slot; automated agents start at activation.</p>
                ),
              },
              {
                value: "money",
                title: "Where do I buy more hours?",
                content: <p class="m-0">On Ever Now, from the agent's or team's profile.</p>,
              },
            ]}
          />
        </div>
      );
    },
  },
  {
    slug: "gate-mode",
    title: "GateModePicker",
    summary:
      "Who approves irreversible steps of automated agents, chosen per engagement: You approve (default, no waiver), The provider decides and No gate — each of the latter two opens its full, versioned waiver, which must be scrolled to the end and accepted. Operated agents keep their operator's review.",
    usage: `<GateModePicker value={mode} providerName="Sample Agency" waivers={waivers} trustedKinds={kinds} onAccept={(m, version) => save(m, version)} />`,
    dos: [
      "Require an owner with a fresh sign-in (step-up) before saving.",
      "Store the waiver version with the acceptance.",
    ],
    donts: ["Never pre-select a mode with a waiver.", "Never shorten the waiver text."],
    Demo: () => <GateDemo />,
  },
  {
    slug: "deploy-permission",
    title: "DeployPermission",
    summary:
      "Merges and deploys need the client's approval in every mode: off by default per environment. Only an automated agent under No gate offers the separate standing approval of production deploys — never operated agents, never merges.",
    usage: `<DeployPermission agentMode="automated" gateMode="no_gate" repos={repos} mergeEnabled={merge} … />`,
    dos: ["Show it at activation and in the engagement settings."],
    donts: ["Never offer the standing approval to an operated agent."],
    Demo: () => (
      <div class="grid gap-4 md:grid-cols-2">
        <Card padding="md">
          <p class="m-0 text-xs font-medium tracking-wide text-muted uppercase">Automated agent · No gate</p>
          <DeployDemo agentMode="automated" gateMode="no_gate" />
        </Card>
        <Card padding="md">
          <p class="m-0 text-xs font-medium tracking-wide text-muted uppercase">Operated agent · any mode</p>
          <DeployDemo agentMode="operated" gateMode="no_gate" />
        </Card>
      </div>
    ),
  },
  {
    slug: "identity-preview",
    title: "AgentIdentityPreview",
    summary:
      'How the agent appears inside the buyer\'s tool: the shared app name "<Agent> · Ever" and the disclosure "… via Ever" from the gateway\'s templates. No product name and no Operated mark inside buyer tools.',
    usage: `<AgentIdentityPreview agentName="Eider Dune" providerName="Sample Agency" operatorName="Rhea S." mode="operated" tool="slack" />`,
    dos: ["Show it where the buyer connects a tool."],
    donts: [
      "Never type disclosure strings in an app.",
      'Never name the platform other than "via Ever" here.',
    ],
    Demo: () => (
      <div class="grid gap-4 md:grid-cols-2">
        <AgentIdentityPreview
          agentName="Eider Dune"
          providerName="Sample Agency"
          operatorName="Rhea S."
          mode="operated"
          tool="slack"
        />
        <AgentIdentityPreview
          agentName="Lantern Quail"
          providerName="Sample Agency"
          operatorName="Rhea S."
          teamName="Jigsaw Squad"
          mode="operated"
          tool="github"
        />
        <AgentIdentityPreview
          agentName="Quill Mara"
          providerName="Demo Agency"
          mode="automated"
          tool="telegram"
        />
        <AgentIdentityPreview
          agentName="Tarn Ilse"
          providerName="Demo Agency"
          mode="automated"
          gateMode="no_gate"
          tool="email"
        />
      </div>
    ),
  },
];
