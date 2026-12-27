// SPDX-License-Identifier: Apache-2.0
// `/provider/:slug/catalog/agents/:agent` — the agent editor (admin-spec §4A.2): Profile, Mode
// (Operated / Automated with the consequences dialog), Operators, Releases, Pricing (read-only Ever Now
// mirror + Edit in Ever Now) and Publication (provider site feed + List on Ever Now).
import type { AgentDef, OperatorView } from "@ever-ops/api-client";
import { t } from "@ever-ops/messages";
import {
  AgentModeBadge,
  Badge,
  Button,
  Checkbox,
  DataTable,
  Dialog,
  PageHeader,
  Select,
  TextField,
} from "@ever-ops/ui";
import {
  createAsync,
  type RouteDefinition,
  useParams,
  useSearchParams,
  useSubmission,
} from "@solidjs/router";
import { createSignal, For, Show } from "solid-js";
import {
  CreatedNotice,
  can,
  FormResult,
  MirrorPanel,
  Panel,
  PortalShell,
  PublicationPanel,
  StateChips,
  TIERS,
  WhenLoaded,
} from "~/components/portal";
import { type AgentPage, getAgent, getPortal, saveAgent, setAgentMode } from "~/server/portal";

export const route = {
  preload: ({ params }) => {
    getPortal(params.provider);
    getAgent(params.provider ?? "", params.agent ?? "");
  },
} satisfies RouteDefinition;

function certifiedFor(ops: OperatorView[], agent: string) {
  return ops.filter((o) => o.certified_for.some((c) => c.agent === agent));
}

function ProfileForm(props: { provider: string; agent: AgentDef; disabled: boolean }) {
  const sub = useSubmission(saveAgent);
  const a = () => props.agent;
  return (
    <form action={saveAgent} method="post" class="flex flex-col gap-4" data-testid="agent-profile-form">
      <input type="hidden" name="provider" value={props.provider} />
      <input type="hidden" name="slug" value={a().slug} />
      <input type="hidden" name="rev" value={a().rev} />
      <div class="grid gap-4 sm:grid-cols-2">
        <TextField label={t("portal.field.name")} name="name" defaultValue={a().name} required />
        <TextField label={t("portal.field.title")} name="title" defaultValue={a().title} required />
        <Select
          disallowEmpty
          label={t("portal.field.tier")}
          name="tier"
          options={TIERS}
          defaultValue={a().tier}
        />
        <TextField label={t("portal.field.repo")} name="repo_full_name" defaultValue={a().repo_full_name} />
      </div>
      <TextField label={t("portal.field.tech")} name="tech_list" defaultValue={a().tech_list} />
      <TextField label={t("portal.field.bio")} name="bio" defaultValue={a().bio} multiline rows={3} />
      <TextField label={t("portal.field.blurb")} name="card_blurb" defaultValue={a().card_blurb} />
      <div class="grid gap-4 sm:grid-cols-3">
        <For each={[1, 2, 3]}>
          {(n) => (
            <TextField
              label={t("portal.field.goodAt", { n })}
              name={`good_at_${n}`}
              defaultValue={a().good_at[n - 1] ?? ""}
            />
          )}
        </For>
      </div>
      <TextField label={t("portal.field.skills")} name="skills" defaultValue={a().skills.join(", ")} />
      <TextField
        label={t("portal.field.experience")}
        name="experience_summary"
        defaultValue={a().experience_summary}
        multiline
        rows={2}
      />
      <div class="grid gap-4 sm:grid-cols-2">
        <TextField
          label={t("portal.field.maxInstances")}
          name="max_instances"
          inputMode="numeric"
          defaultValue={a().max_instances === undefined ? "" : String(a().max_instances)}
        />
        <div class="flex flex-col gap-2 pt-6">
          <Checkbox label={t("portal.field.featured")} name="featured" defaultChecked={a().featured} />
          <Checkbox label={t("portal.field.listed")} name="listed" defaultChecked={a().listed} />
        </div>
      </div>
      <div class="flex items-center gap-3">
        <Button type="submit" disabled={props.disabled || sub.pending}>
          {t("portal.save")}
        </Button>
        <Show when={props.disabled}>
          <span class="text-sm text-muted">
            {t("portal.reasonScope", { scope: "provider.catalog.write" })}
          </span>
        </Show>
      </div>
      <FormResult result={sub.result} pending={sub.pending} />
    </form>
  );
}

function ModePanel(props: { provider: string; page: AgentPage; disabled: boolean }) {
  const sub = useSubmission(setAgentMode);
  const [open, setOpen] = createSignal(false);
  const a = () => props.page.agent;
  const certified = () =>
    certifiedFor(props.page.operators, a().slug).map((o) => ({ value: o.slug, label: o.display_name }));
  const operatorField = () => (
    <Show
      when={certified().length > 0}
      fallback={<p class="m-0 text-sm text-muted">{t("portal.mode.noCertified")}</p>}
    >
      <Select
        disallowEmpty
        label={t("portal.field.defaultOperator")}
        name="default_operator"
        options={certified()}
        defaultValue={a().default_operator?.slug ?? certified()[0]?.value}
      />
    </Show>
  );
  return (
    <div class="flex flex-col gap-4" data-testid="agent-mode">
      <p class="m-0 text-sm text-muted">{t("portal.mode.lead")}</p>
      <p class="m-0 flex items-center gap-2 text-sm">
        <AgentModeBadge mode={a().managed ? "operated" : "automated"} />
        {t("portal.mode.current", {
          mode: a().managed ? t("portal.mode.operated") : t("portal.mode.automated"),
        })}
      </p>
      <form action={setAgentMode} method="post" class="flex flex-col gap-3">
        <input type="hidden" name="provider" value={props.provider} />
        <input type="hidden" name="slug" value={a().slug} />
        <input type="hidden" name="mode" value="operated" />
        {operatorField()}
        <div>
          <Button
            type="submit"
            variant="secondary"
            disabled={props.disabled || sub.pending || certified().length === 0}
          >
            {a().managed ? t("portal.mode.saveOperator") : t("portal.mode.switchOperated")}
          </Button>
        </div>
      </form>
      <Show when={a().managed}>
        <Dialog
          title={t("portal.mode.dialogTitle")}
          open={open()}
          onOpenChange={setOpen}
          trigger={(p) => (
            <Button {...p} variant="secondary" disabled={props.disabled} class="self-start">
              {t("portal.mode.switchAutomated")}
            </Button>
          )}
        >
          <form
            action={setAgentMode}
            method="post"
            class="flex flex-col gap-4"
            data-testid="automated-dialog"
            onSubmit={() => setOpen(false)}
          >
            <input type="hidden" name="provider" value={props.provider} />
            <input type="hidden" name="slug" value={a().slug} />
            <input type="hidden" name="mode" value="automated" />
            <p class="m-0 text-sm">{t("portal.mode.consequences")}</p>
            <p class="m-0 text-sm text-muted">{t("portal.mode.instancesKeep")}</p>
            <Checkbox label={t("portal.mode.accept")} name="accept_responsibility" required />
            <div class="flex justify-end gap-2">
              <Button type="button" variant="ghost" onClick={() => setOpen(false)}>
                {t("portal.cancel")}
              </Button>
              <Button type="submit">{t("portal.mode.confirm")}</Button>
            </div>
          </form>
        </Dialog>
      </Show>
      <FormResult result={sub.result} pending={sub.pending} />
    </div>
  );
}

export default function AgentEditor() {
  const params = useParams();
  const [search] = useSearchParams();
  const ctx = createAsync(() => getPortal(params.provider));
  const page = createAsync(() => getAgent(params.provider ?? "", params.agent ?? ""), { deferStream: true });
  const provider = () => params.provider ?? "";
  return (
    <PortalShell provider={params.provider} title={t("portal.agents.title")}>
      <a
        class="focus-ring self-start rounded-sm text-sm text-link"
        href={`/provider/${provider()}/catalog/agents`}
      >
        {t("portal.backTo", { page: t("portal.agents.title") })}
      </a>
      <WhenLoaded value={page()}>
        {(p) => (
          <>
            <PageHeader
              title={p().agent.name}
              description={p().agent.title}
              eyebrow={
                <span class="flex flex-wrap gap-2">
                  <AgentModeBadge mode={p().agent.managed ? "operated" : "automated"} />
                  <StateChips
                    publication={p().agent.publication}
                    moderation={p().agent.moderation}
                    sync={p().agent.ever_now?.sync_state}
                  />
                </span>
              }
            />
            <CreatedNotice show={search.created === "1"} />
            <div class="grid gap-6 lg:grid-cols-[2fr_1fr]">
              <div class="flex flex-col gap-6">
                <Panel title={t("portal.section.profile")}>
                  <ProfileForm
                    provider={provider()}
                    agent={p().agent}
                    disabled={!can(ctx()?.membership, "provider.catalog.write")}
                  />
                </Panel>
                <Panel title={t("portal.section.releases")}>
                  <p class="m-0 text-sm text-muted">{t("portal.releases.lead")}</p>
                  <DataTable
                    caption={t("portal.section.releases")}
                    captionHidden
                    rows={p().releases}
                    rowKey={(r) => r.id}
                    empty={<p class="m-0 text-sm text-muted">{t("portal.releases.empty")}</p>}
                    columns={[
                      {
                        key: "version",
                        header: t("portal.col.version"),
                        rowHeader: true,
                        cell: (r) => (
                          <span class="flex items-center gap-2">
                            <span class="font-mono">{r.version}</span>
                            <Show when={r.current}>
                              <Badge variant="info">{t("portal.releases.current")}</Badge>
                            </Show>
                          </span>
                        ),
                      },
                      { key: "channel", header: t("portal.col.channel"), cell: (r) => r.channel },
                      { key: "status", header: t("portal.col.status"), cell: (r) => r.status },
                      {
                        key: "released",
                        header: t("portal.col.released"),
                        cell: (r) => new Date(r.released_at).toISOString().slice(0, 10),
                      },
                    ]}
                  />
                </Panel>
              </div>
              <div class="flex flex-col gap-6">
                <Panel title={t("portal.section.mode")}>
                  <ModePanel
                    provider={provider()}
                    page={p()}
                    disabled={!can(ctx()?.membership, "provider.catalog.write")}
                  />
                </Panel>
                <Panel title={t("portal.section.operators")}>
                  <ul class="m-0 flex list-none flex-col gap-1 p-0 text-sm" data-testid="agent-operators">
                    <For
                      each={certifiedFor(p().operators, p().agent.slug)}
                      fallback={<li class="text-muted">{t("portal.mode.noCertified")}</li>}
                    >
                      {(o) => <li>{o.display_name}</li>}
                    </For>
                  </ul>
                  <a
                    class="focus-ring self-start rounded-sm text-sm text-link"
                    href={`/provider/${provider()}/operators`}
                  >
                    {t("portal.nav.operators")}
                  </a>
                </Panel>
                <Panel title={t("portal.section.pricing")} testid="pricing">
                  <MirrorPanel
                    provider={provider()}
                    kind="agents"
                    slug={p().agent.slug}
                    mirror={p().mirror}
                    listing={p().listing}
                    canPull={can(ctx()?.membership, "provider.catalog.write")}
                  />
                </Panel>
                <Panel title={t("portal.section.publication")}>
                  <PublicationPanel
                    provider={provider()}
                    kind="agents"
                    slug={p().agent.slug}
                    publication={p().agent.publication}
                    moderation={p().agent.moderation}
                    listing={p().listing}
                    everNowEnabled={ctx()?.flags["ever_now.seller_workspace"] === true}
                    canPublish={can(ctx()?.membership, "provider.catalog.publish")}
                  />
                </Panel>
              </div>
            </div>
          </>
        )}
      </WhenLoaded>
    </PortalShell>
  );
}
