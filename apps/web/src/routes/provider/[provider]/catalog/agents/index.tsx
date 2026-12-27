// SPDX-License-Identifier: Apache-2.0
// `/provider/:slug/catalog/agents` — the provider's agents (admin-spec §4A.2): mode (Operated "Ops" /
// Automated), default operator, current release, publication and the Ever Now link. No price column:
// prices live on `/catalog/prices`, read-only.
import type { AgentDef } from "@ever-ops/api-client";
import { t } from "@ever-ops/messages";
import { AgentModeBadge, ButtonLink, DataTable, EmptyState, PageHeader } from "@ever-ops/ui";
import { createAsync, type RouteDefinition, useParams } from "@solidjs/router";
import { Show } from "solid-js";
import { can, PortalShell, StateChips, WhenLoaded } from "~/components/portal";
import { getAgents, getPortal } from "~/server/portal";

export const route = {
  preload: ({ params }) => {
    getPortal(params.provider);
    getAgents(params.provider ?? "");
  },
} satisfies RouteDefinition;

export default function Agents() {
  const params = useParams();
  const ctx = createAsync(() => getPortal(params.provider));
  const agents = createAsync(() => getAgents(params.provider ?? ""), { deferStream: true });
  const href = (a: AgentDef) => `/provider/${params.provider}/catalog/agents/${a.slug}`;
  return (
    <PortalShell provider={params.provider} title={t("portal.agents.title")}>
      <PageHeader
        title={t("portal.agents.title")}
        description={t("portal.agents.lead")}
        actions={
          <Show when={can(ctx()?.membership, "provider.catalog.write")}>
            <ButtonLink href={`/provider/${params.provider}/catalog/agents/new`} variant="secondary">
              {t("portal.agents.new")}
            </ButtonLink>
          </Show>
        }
      />
      <WhenLoaded value={agents()}>
        {(list) => (
          <DataTable
            caption={t("portal.agents.title")}
            captionHidden
            rows={list()}
            rowKey={(a) => a.slug}
            empty={<EmptyState title={t("portal.agents.empty")} />}
            columns={[
              {
                key: "name",
                header: t("portal.col.name"),
                rowHeader: true,
                cell: (a) => (
                  <span class="flex flex-col">
                    <a class="focus-ring rounded-sm font-medium text-link" href={href(a)}>
                      {a.name}
                    </a>
                    <span class="text-xs text-muted">{a.title}</span>
                  </span>
                ),
              },
              {
                key: "mode",
                header: t("portal.col.mode"),
                cell: (a) => <AgentModeBadge mode={a.managed ? "operated" : "automated"} />,
              },
              {
                key: "operator",
                header: t("portal.col.operator"),
                cell: (a) => a.default_operator?.display ?? "—",
              },
              {
                key: "release",
                header: t("portal.col.release"),
                cell: (a) =>
                  a.current_release
                    ? `${a.current_release.version} (${a.current_release.status})`
                    : t("portal.releases.none"),
              },
              {
                key: "state",
                header: t("portal.col.state"),
                cell: (a) => (
                  <StateChips
                    publication={a.publication}
                    moderation={a.moderation}
                    sync={a.ever_now?.sync_state}
                  />
                ),
              },
            ]}
          />
        )}
      </WhenLoaded>
    </PortalShell>
  );
}
