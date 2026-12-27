// SPDX-License-Identifier: Apache-2.0
// `/provider/:slug` — the provider desk (admin-spec §4A.2): counts, the onboarding checklist, and what
// needs attention (moderation, drafts, "List on Ever Now" errors). Leads, trials, payouts and slots are
// not on it yet.
import { t } from "@ever-ops/messages";
import { Card, PageHeader, StatTile, Steps } from "@ever-ops/ui";
import { createAsync, type RouteDefinition, useParams } from "@solidjs/router";
import { For, Show } from "solid-js";
import { Panel, PortalShell, WhenLoaded } from "~/components/portal";
import { type Desk, getDesk, getPortal } from "~/server/portal";

export const route = {
  preload: ({ params }) => {
    getPortal(params.provider);
    getDesk(params.provider ?? "");
  },
} satisfies RouteDefinition;

function attention(d: Desk): string[] {
  const all = [
    ...d.agents.map((a) => [a.publication, a.moderation]),
    ...d.humans.map((h) => [h.publication, h.moderation]),
    ...d.teams.map((x) => [x.publication, x.moderation]),
  ];
  const pending = all.filter(([p, m]) => p === "published" && m === "pending").length;
  const changes = all.filter(([, m]) => m === "changes_requested").length;
  const drafts = all.filter(([p]) => p === "draft").length;
  const errors = d.links.filter((l) => l.sync_state === "error" || l.last_error).length;
  const out: string[] = [];
  if (pending) out.push(t("portal.desk.pending", { count: pending }));
  if (changes) out.push(t("portal.desk.changes", { count: changes }));
  if (errors) out.push(t("portal.desk.syncErrors", { count: errors }));
  if (drafts) out.push(t("portal.desk.drafts", { count: drafts }));
  return out;
}

export default function ProviderDesk() {
  const params = useParams();
  const desk = createAsync(() => getDesk(params.provider ?? ""), { deferStream: true });
  return (
    <PortalShell provider={params.provider} title={t("portal.nav.desk")}>
      <WhenLoaded value={desk()}>
        {(d) => (
          <>
            <PageHeader
              title={d().profile.display_name}
              description={t("portal.desk.lead", { provider: d().profile.display_name })}
            />
            <div class="grid gap-3 sm:grid-cols-2 lg:grid-cols-4" data-testid="desk-counts">
              <StatTile label={t("portal.desk.agents")} value={String(d().agents.length)} />
              <StatTile label={t("portal.desk.humans")} value={String(d().humans.length)} />
              <StatTile label={t("portal.desk.teams")} value={String(d().teams.length)} />
              <StatTile label={t("portal.desk.listed")} value={String(d().links.length)} />
            </div>
            <Panel title={t("portal.desk.attention")}>
              <Show
                when={attention(d()).length > 0}
                fallback={<p class="m-0 text-sm text-muted">{t("portal.desk.allClear")}</p>}
              >
                <ul class="m-0 ps-5 text-sm" data-testid="attention">
                  <For each={attention(d())}>{(line) => <li>{line}</li>}</For>
                </ul>
              </Show>
              <p class="m-0 text-sm text-muted">{t("portal.desk.pricesNote")}</p>
            </Panel>
            <Show when={d().checklist}>
              {(c) => (
                <Card class="flex flex-col gap-3">
                  <h2 class="m-0 text-lg font-semibold">{t("portal.desk.onboarding")}</h2>
                  <Show when={c().ready}>
                    <p class="m-0 text-sm text-ok">{t("portal.desk.onboardingReady")}</p>
                  </Show>
                  <Steps
                    items={c().steps.map((s) => ({
                      title: s.key.replaceAll("_", " "),
                      text: s.detail,
                      state: s.done ? ("done" as const) : ("upcoming" as const),
                    }))}
                  />
                </Card>
              )}
            </Show>
          </>
        )}
      </WhenLoaded>
    </PortalShell>
  );
}
