// SPDX-License-Identifier: Apache-2.0
// `/provider/:slug/catalog/teams` — the provider's teams (admin-spec §4A.2): lead, members by kind, the
// billing mode as mirrored from Ever Now and publication.
import type { TeamDef } from "@ever-ops/api-client";
import { t } from "@ever-ops/messages";
import { BillingModeBadge, ButtonLink, DataTable, EmptyState, PageHeader, TeamBadge } from "@ever-ops/ui";
import { createAsync, type RouteDefinition, useParams } from "@solidjs/router";
import { Show } from "solid-js";
import { can, PortalShell, StateChips, WhenLoaded } from "~/components/portal";
import { getPortal, getTeams } from "~/server/portal";

export const route = {
  preload: ({ params }) => {
    getPortal(params.provider);
    getTeams(params.provider ?? "");
  },
} satisfies RouteDefinition;

function composition(team: TeamDef): string {
  const count = (b: string) => team.members.filter((m) => m.badge === b).length;
  return `${count("human")} human · ${count("operated")} operated · ${count("automated")} automated`;
}

export default function Teams() {
  const params = useParams();
  const ctx = createAsync(() => getPortal(params.provider));
  const teams = createAsync(() => getTeams(params.provider ?? ""), { deferStream: true });
  const href = (x: TeamDef) => `/provider/${params.provider}/catalog/teams/${x.slug}`;
  return (
    <PortalShell provider={params.provider} title={t("portal.teams.title")}>
      <PageHeader
        title={t("portal.teams.title")}
        description={t("portal.teams.lead")}
        actions={
          <Show when={can(ctx()?.membership, "provider.catalog.write")}>
            <ButtonLink href={`/provider/${params.provider}/catalog/teams/new`} variant="secondary">
              {t("portal.teams.new")}
            </ButtonLink>
          </Show>
        }
      />
      <WhenLoaded value={teams()}>
        {(list) => (
          <DataTable
            caption={t("portal.teams.title")}
            captionHidden
            rows={list()}
            rowKey={(x) => x.slug}
            empty={<EmptyState title={t("portal.teams.empty")} />}
            columns={[
              {
                key: "name",
                header: t("portal.col.name"),
                rowHeader: true,
                cell: (x) => (
                  <span class="flex flex-col">
                    <a class="focus-ring rounded-sm font-medium text-link" href={href(x)}>
                      {x.name}
                    </a>
                    <span class="text-xs text-muted">{x.tagline}</span>
                  </span>
                ),
              },
              { key: "lead", header: t("portal.col.lead"), cell: (x) => x.lead.display },
              {
                key: "members",
                header: t("portal.col.members"),
                cell: (x) => (
                  <span class="flex flex-col gap-1">
                    <TeamBadge />
                    <span class="text-xs text-muted">{composition(x)}</span>
                  </span>
                ),
              },
              {
                key: "billing",
                header: t("portal.col.billing"),
                cell: (x) => <BillingModeBadge mode={x.billing_mode} explain={false} />,
              },
              {
                key: "state",
                header: t("portal.col.state"),
                cell: (x) => (
                  <StateChips
                    publication={x.publication}
                    moderation={x.moderation}
                    sync={x.ever_now?.sync_state}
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
