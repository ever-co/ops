// SPDX-License-Identifier: Apache-2.0
// `/provider/:slug/operators` — the provider's operators (admin-spec §4A.3): certifications per
// agent (certify with evidence, revoke), what each person drives, and an operator invitation (the
// invitee accepts in their own session). Capacity, leave calendars and slots are not built yet.
import type { OperatorView } from "@ever-ops/api-client";
import { t } from "@ever-ops/messages";
import { Button, Card, EmptyState, PageHeader, Select, TextField } from "@ever-ops/ui";
import { createAsync, type RouteDefinition, useParams, useSubmission } from "@solidjs/router";
import { For, Show } from "solid-js";
import { can, FormResult, Panel, PortalShell, WhenLoaded } from "~/components/portal";
import {
  certify,
  decertify,
  getOperators,
  getPortal,
  inviteOperator,
  type OperatorsPage,
} from "~/server/portal";

export const route = {
  preload: ({ params }) => {
    getPortal(params.provider);
    getOperators(params.provider ?? "");
  },
} satisfies RouteDefinition;

function OperatorCard(props: { provider: string; op: OperatorView; page: OperatorsPage; manage: boolean }) {
  const add = useSubmission(certify);
  const remove = useSubmission(decertify);
  const name = (slug: string) => props.page.agents.find((a) => a.slug === slug)?.name ?? slug;
  const certifiable = () =>
    props.page.agents
      .filter((a) => a.managed && !props.op.certified_for.some((c) => c.agent === a.slug))
      .map((a) => ({ value: a.slug, label: a.name }));
  return (
    <Card class="flex flex-col gap-3" data-testid={`operator-${props.op.slug}`}>
      <div>
        <h2 class="m-0 text-lg font-semibold">{props.op.display_name}</h2>
        <p class="m-0 text-sm text-muted">{props.op.title}</p>
      </div>
      <p class="m-0 text-sm">
        {`${t("portal.col.default")}: ${props.op.default_for.map(name).join(", ") || "—"} · ${t("portal.col.seats")}: ${props.op.team_seats}`}
      </p>
      <h3 class="m-0 text-sm font-semibold">
        {`${t("portal.col.certified")} (${t("portal.operators.certifiedCount", { count: props.op.certified_for.length })})`}
      </h3>
      <ul class="m-0 flex list-none flex-col gap-1 p-0 text-sm">
        <For each={props.op.certified_for}>
          {(c) => (
            <li class="flex flex-wrap items-center justify-between gap-2">
              <span>{name(c.agent)}</span>
              <Show when={props.manage}>
                <form action={decertify} method="post">
                  <input type="hidden" name="provider" value={props.provider} />
                  <input type="hidden" name="person" value={props.op.slug} />
                  <input type="hidden" name="agent" value={c.agent} />
                  <Button type="submit" variant="ghost" size="sm" disabled={remove.pending}>
                    {t("portal.operators.revoke")}
                    <span class="sr-only">{` ${name(c.agent)}`}</span>
                  </Button>
                </form>
              </Show>
            </li>
          )}
        </For>
      </ul>
      <FormResult result={remove.result} pending={remove.pending} />
      <Show when={!props.op.member}>
        <p class="m-0 text-sm text-muted">{t("portal.operators.notMember")}</p>
      </Show>
      <Show when={props.manage && props.op.member && certifiable().length > 0}>
        <form action={certify} method="post" class="flex flex-col gap-3 border-t border-line pt-3">
          <input type="hidden" name="provider" value={props.provider} />
          <input type="hidden" name="person" value={props.op.slug} />
          <Select
            disallowEmpty
            label={t("portal.field.agent")}
            name="agent"
            options={certifiable()}
            defaultValue={certifiable()[0]?.value}
          />
          <TextField label={t("portal.field.evidence")} name="evidence_url" type="url" />
          <Button type="submit" variant="secondary" class="self-start" disabled={add.pending}>
            {t("portal.operators.certify")}
          </Button>
          <FormResult result={add.result} pending={add.pending} />
        </form>
      </Show>
    </Card>
  );
}

export default function Operators() {
  const params = useParams();
  const ctx = createAsync(() => getPortal(params.provider));
  const page = createAsync(() => getOperators(params.provider ?? ""), { deferStream: true });
  const invite = useSubmission(inviteOperator);
  const provider = () => params.provider ?? "";
  return (
    <PortalShell provider={params.provider} title={t("portal.operators.title")}>
      <PageHeader title={t("portal.operators.title")} description={t("portal.operators.lead")} />
      <WhenLoaded value={page()}>
        {(p) => (
          <>
            <Show
              when={p().operators.length > 0}
              fallback={<EmptyState title={t("portal.operators.empty")} />}
            >
              <div class="grid gap-4 md:grid-cols-2">
                <For each={p().operators}>
                  {(op) => (
                    <OperatorCard
                      provider={provider()}
                      op={op}
                      page={p()}
                      manage={can(ctx()?.membership, "provider.operators.manage")}
                    />
                  )}
                </For>
              </div>
            </Show>
            <Show when={can(ctx()?.membership, "provider.members.manage")}>
              <Panel title={t("portal.operators.invite")}>
                <p class="m-0 text-sm text-muted">{t("portal.operators.inviteLead")}</p>
                <form action={inviteOperator} method="post" class="flex flex-col gap-3">
                  <input type="hidden" name="provider" value={provider()} />
                  <div class="grid gap-3 sm:grid-cols-2">
                    <TextField label={t("portal.field.email")} name="email" type="email" required />
                    <Select
                      label={t("portal.field.person")}
                      name="person"
                      options={p()
                        .humans.filter((h) => !h.is_operator)
                        .map((h) => ({ value: h.slug, label: h.display_name }))}
                      placeholder={t("portal.team.none")}
                    />
                  </div>
                  <Button type="submit" variant="secondary" class="self-start" disabled={invite.pending}>
                    {t("portal.operators.send")}
                  </Button>
                  <FormResult result={invite.result} pending={invite.pending} />
                </form>
              </Panel>
            </Show>
          </>
        )}
      </WhenLoaded>
    </PortalShell>
  );
}
