// SPDX-License-Identifier: Apache-2.0
// `/provider/:slug/catalog/teams/:team` — team CRUD (admin-spec §4A.2): Profile, Members (humans and
// agents of this provider; Operated / Automated per agent with an operator per operated agent),
// Billing mode and Pricing as mirrored from Ever Now (read-only; no floor), the composition
// check and Publication. No member rate is entered here: member rates are Ever Now listing values.
import type { TeamMember } from "@ever-ops/api-client";
import { t } from "@ever-ops/messages";
import {
  AgentModeBadge,
  BillingModeBadge,
  Button,
  Checkbox,
  HumanBadge,
  PageHeader,
  Select,
  TeamBadge,
  TextField,
} from "@ever-ops/ui";
import {
  createAsync,
  type RouteDefinition,
  useParams,
  useSearchParams,
  useSubmission,
} from "@solidjs/router";
import { For, Index, Show } from "solid-js";
import {
  CreatedNotice,
  can,
  FormResult,
  MirrorPanel,
  Panel,
  PortalShell,
  PublicationPanel,
  StateChips,
  WhenLoaded,
} from "~/components/portal";
import { getPortal, getTeam, saveTeam, saveTeamMembers, type TeamPage } from "~/server/portal";

export const route = {
  preload: ({ params }) => {
    getPortal(params.provider);
    getTeam(params.provider ?? "", params.team ?? "");
  },
} satisfies RouteDefinition;

const ROLES = ["lead", "engineer", "qa", "pm", "design", "specialist"].map((r) => ({ value: r, label: r }));

function ProfileForm(props: { provider: string; page: TeamPage; disabled: boolean }) {
  const sub = useSubmission(saveTeam);
  const x = () => props.page.team;
  const people = () => props.page.humans.map((h) => ({ value: h.slug, label: h.display_name }));
  return (
    <form action={saveTeam} method="post" class="flex flex-col gap-4" data-testid="team-profile-form">
      <input type="hidden" name="provider" value={props.provider} />
      <input type="hidden" name="slug" value={x().slug} />
      <input type="hidden" name="rev" value={x().rev} />
      <div class="grid gap-4 sm:grid-cols-2">
        <TextField label={t("portal.field.name")} name="name" defaultValue={x().name} required />
        <Select
          disallowEmpty
          label={t("portal.field.lead")}
          name="lead"
          options={people()}
          defaultValue={x().lead.slug}
        />
      </div>
      <TextField label={t("portal.field.tagline")} name="tagline" defaultValue={x().tagline} />
      <TextField
        label={t("portal.field.description")}
        name="description"
        defaultValue={x().description}
        multiline
        rows={4}
      />
      <TextField
        label={t("portal.field.whatWeDo")}
        name="what_we_do"
        defaultValue={x().what_we_do.join("\n")}
        multiline
        rows={3}
      />
      <div class="grid gap-4 sm:grid-cols-2">
        <TextField
          label={t("portal.field.concurrency")}
          name="concurrency"
          inputMode="numeric"
          defaultValue={String(x().concurrency)}
        />
        <div class="flex flex-col gap-2 pt-6">
          <Checkbox label={t("portal.field.featured")} name="featured" defaultChecked={x().featured} />
          <Checkbox label={t("portal.field.listed")} name="listed" defaultChecked={x().listed} />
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

function MemberRow(props: { page: TeamPage; member: TeamMember; index: number }) {
  const m = () => props.member;
  const prefix = () => `m.${props.index}`;
  const operators = () => {
    const certified = props.page.operators
      .filter((o) => o.certified_for.some((c) => c.agent === m().slug))
      .map((o) => ({ value: o.slug, label: o.display_name }));
    const current = m().operator;
    return current && !certified.some((o) => o.value === current.slug)
      ? [{ value: current.slug, label: current.display }, ...certified]
      : certified;
  };
  return (
    <fieldset
      class="m-0 flex flex-col gap-3 rounded-md border border-line p-3"
      data-testid={`member-${m().slug}`}
    >
      <legend class="flex items-center gap-2 px-1 text-sm font-medium">
        {m().name}
        <Show when={m().kind === "agent"} fallback={<HumanBadge />}>
          <AgentModeBadge mode={m().managed ? "operated" : "automated"} />
        </Show>
      </legend>
      <input type="hidden" name={`${prefix()}.kind`} value={m().kind} />
      <input type="hidden" name={`${prefix()}.ref`} value={m().slug} />
      <input
        type="hidden"
        name={`${prefix()}.mode`}
        value={m().managed === false ? "automated" : "operated"}
      />
      <div class="grid gap-3 sm:grid-cols-2">
        <Select
          disallowEmpty
          label={t("portal.field.role")}
          name={`${prefix()}.role`}
          options={ROLES}
          defaultValue={m().role}
        />
        <Show when={m().kind === "agent"}>
          <TextField
            label={t("portal.field.instances")}
            name={`${prefix()}.instances`}
            inputMode="numeric"
            defaultValue={String(m().instances)}
          />
        </Show>
      </div>
      <Show when={m().kind === "agent" && m().managed !== false}>
        <Show
          when={operators().length > 0}
          fallback={<p class="m-0 text-sm text-muted">{t("portal.mode.noCertified")}</p>}
        >
          <Select
            disallowEmpty
            label={t("portal.field.operator")}
            name={`${prefix()}.operator`}
            options={operators()}
            defaultValue={m().operator?.slug ?? operators()[0]?.value}
          />
        </Show>
      </Show>
      <Show when={m().kind === "agent" && m().managed === false}>
        <Checkbox label={t("portal.mode.accept")} name={`${prefix()}.accept_responsibility`} defaultChecked />
      </Show>
      <div class="flex flex-wrap gap-4">
        <Checkbox
          label={t("portal.field.teamOnly")}
          name={`${prefix()}.team_only`}
          defaultChecked={m().team_only}
        />
        <Checkbox label={t("portal.field.remove")} name={`${prefix()}.remove`} />
      </div>
    </fieldset>
  );
}

function MembersForm(props: { provider: string; page: TeamPage; disabled: boolean }) {
  const sub = useSubmission(saveTeamMembers);
  const x = () => props.page.team;
  const inTeam = (kind: string, slug: string) => x().members.some((m) => m.kind === kind && m.slug === slug);
  const candidates = () => [
    ...props.page.humans
      .filter((h) => !inTeam("human", h.slug))
      .map((h) => ({ value: `human:${h.slug}`, label: `${h.display_name} (human)` })),
    ...props.page.agents
      .filter((a) => !inTeam("agent", a.slug))
      .map((a) => ({
        value: `agent:${a.slug}:${a.managed ? "operated" : "automated"}`,
        label: `${a.name} (${a.managed ? t("portal.mode.operated") : t("portal.mode.automated")} agent)`,
      })),
  ];
  const operators = () => props.page.operators.map((o) => ({ value: o.slug, label: o.display_name }));
  return (
    <form action={saveTeamMembers} method="post" class="flex flex-col gap-4" data-testid="team-members-form">
      <input type="hidden" name="provider" value={props.provider} />
      <input type="hidden" name="slug" value={x().slug} />
      <input type="hidden" name="rev" value={x().rev} />
      <input type="hidden" name="count" value={String(x().members.length)} />
      <Index each={x().members}>{(m, i) => <MemberRow page={props.page} member={m()} index={i} />}</Index>
      <fieldset
        class="m-0 flex flex-col gap-3 rounded-md border border-dashed border-line p-3"
        data-testid="member-add"
      >
        <legend class="px-1 text-sm font-medium">{t("portal.team.addMember")}</legend>
        <div class="grid gap-3 sm:grid-cols-3">
          <Select
            label={t("portal.field.member")}
            name="add.member"
            options={candidates()}
            placeholder={t("portal.team.none")}
          />
          <Select
            disallowEmpty
            label={t("portal.field.role")}
            name="add.role"
            options={ROLES}
            defaultValue="engineer"
          />
        </div>
        <Select
          label={t("portal.field.operator")}
          name="add.operator"
          options={operators()}
          placeholder={t("portal.team.none")}
        />
        <p class="m-0 text-xs text-muted">{t("portal.team.addLead")}</p>
        <Checkbox label={t("portal.mode.accept")} name="add.accept_responsibility" />
      </fieldset>
      <div class="flex items-center gap-3">
        <Button type="submit" disabled={props.disabled || sub.pending}>
          {t("portal.team.saveMembers")}
        </Button>
      </div>
      <FormResult result={sub.result} pending={sub.pending} />
    </form>
  );
}

export default function TeamEditor() {
  const params = useParams();
  const [search] = useSearchParams();
  const ctx = createAsync(() => getPortal(params.provider));
  const page = createAsync(() => getTeam(params.provider ?? "", params.team ?? ""), { deferStream: true });
  const provider = () => params.provider ?? "";
  const writable = () => can(ctx()?.membership, "provider.catalog.write");
  return (
    <PortalShell provider={params.provider} title={t("portal.teams.title")}>
      <a
        class="focus-ring self-start rounded-sm text-sm text-link"
        href={`/provider/${provider()}/catalog/teams`}
      >
        {t("portal.backTo", { page: t("portal.teams.title") })}
      </a>
      <WhenLoaded value={page()}>
        {(p) => (
          <>
            <PageHeader
              title={p().team.name}
              description={p().team.tagline}
              eyebrow={
                <span class="flex flex-wrap gap-2">
                  <TeamBadge />
                  <StateChips
                    publication={p().team.publication}
                    moderation={p().team.moderation}
                    sync={p().team.ever_now?.sync_state}
                  />
                </span>
              }
            />
            <CreatedNotice show={search.created === "1"} />
            <div class="grid gap-6 lg:grid-cols-[2fr_1fr]">
              <div class="flex flex-col gap-6">
                <Panel title={t("portal.section.profile")}>
                  <ProfileForm provider={provider()} page={p()} disabled={!writable()} />
                </Panel>
                <Panel title={t("portal.section.members")}>
                  <MembersForm provider={provider()} page={p()} disabled={!writable()} />
                </Panel>
              </div>
              <div class="flex flex-col gap-6">
                <Panel title={t("portal.price.billingMode")} testid="billing-mode">
                  <BillingModeBadge mode={p().team.billing_mode} />
                  <p class="m-0 text-sm text-muted">{t("portal.team.billingLead")}</p>
                </Panel>
                <Panel title={t("portal.section.check")}>
                  <Show
                    when={p().check && !p().check?.ok}
                    fallback={<p class="m-0 text-sm text-ok">{t("portal.team.checkOk")}</p>}
                  >
                    <ul class="m-0 ps-5 text-sm" data-testid="composition-checks">
                      <For each={p().check?.checks}>{(c) => <li>{c}</li>}</For>
                    </ul>
                  </Show>
                </Panel>
                <Panel title={t("portal.section.pricing")} testid="pricing">
                  <MirrorPanel
                    provider={provider()}
                    kind="teams"
                    slug={p().team.slug}
                    mirror={p().mirror}
                    listing={p().listing}
                    memberNames={Object.fromEntries(p().team.members.map((m) => [m.id, m.name]))}
                    canPull={writable()}
                  />
                </Panel>
                <Panel title={t("portal.section.publication")}>
                  <PublicationPanel
                    provider={provider()}
                    kind="teams"
                    slug={p().team.slug}
                    publication={p().team.publication}
                    moderation={p().team.moderation}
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
