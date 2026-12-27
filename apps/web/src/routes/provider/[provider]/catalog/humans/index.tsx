// SPDX-License-Identifier: Apache-2.0
// `/provider/:slug/catalog/humans` — the provider's people (admin-spec §4A.2): operators, their Ever Now
// human profiles and publication.
import type { PersonDef } from "@ever-ops/api-client";
import { t } from "@ever-ops/messages";
import { Badge, ButtonLink, DataTable, EmptyState, HumanBadge, PageHeader } from "@ever-ops/ui";
import { createAsync, type RouteDefinition, useParams } from "@solidjs/router";
import { Show } from "solid-js";
import { can, PortalShell, StateChips, WhenLoaded } from "~/components/portal";
import { getHumans, getPortal } from "~/server/portal";

export const route = {
  preload: ({ params }) => {
    getPortal(params.provider);
    getHumans(params.provider ?? "");
  },
} satisfies RouteDefinition;

export default function Humans() {
  const params = useParams();
  const ctx = createAsync(() => getPortal(params.provider));
  const humans = createAsync(() => getHumans(params.provider ?? ""), { deferStream: true });
  const href = (h: PersonDef) => `/provider/${params.provider}/catalog/humans/${h.slug}`;
  return (
    <PortalShell provider={params.provider} title={t("portal.humans.title")}>
      <PageHeader
        title={t("portal.humans.title")}
        description={t("portal.humans.lead")}
        actions={
          <Show when={can(ctx()?.membership, "provider.catalog.write")}>
            <ButtonLink href={`/provider/${params.provider}/catalog/humans/new`} variant="secondary">
              {t("portal.humans.new")}
            </ButtonLink>
          </Show>
        }
      />
      <WhenLoaded value={humans()}>
        {(list) => (
          <DataTable
            caption={t("portal.humans.title")}
            captionHidden
            rows={list()}
            rowKey={(h) => h.slug}
            empty={<EmptyState title={t("portal.humans.empty")} />}
            columns={[
              {
                key: "name",
                header: t("portal.col.name"),
                rowHeader: true,
                cell: (h) => (
                  <a class="focus-ring rounded-sm font-medium text-link" href={href(h)}>
                    {h.display_name}
                  </a>
                ),
              },
              { key: "title", header: t("portal.col.title"), cell: (h) => h.title },
              {
                key: "kind",
                header: t("portal.col.kind"),
                cell: (h) => (
                  <span class="inline-flex flex-wrap gap-1">
                    <HumanBadge />
                    <Show when={h.is_operator}>
                      <Badge variant="info">{t("portal.mode.operated")}</Badge>
                    </Show>
                  </span>
                ),
              },
              {
                key: "state",
                header: t("portal.col.state"),
                cell: (h) => (
                  <StateChips
                    publication={h.publication}
                    moderation={h.moderation}
                    sync={h.ever_now?.sync_state}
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
