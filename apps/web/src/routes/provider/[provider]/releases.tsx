// SPDX-License-Identifier: Apache-2.0
// `/provider/:slug/releases` — releases across the provider's agents (admin-spec §4A.3; read only). An
// agent repo's CI registers them from its agent.lock.json with a provider key; approve / deprecate /
// kill are not built yet.
import { t } from "@ever-ops/messages";
import { Badge, DataTable, PageHeader } from "@ever-ops/ui";
import { createAsync, type RouteDefinition, useParams } from "@solidjs/router";
import { Show } from "solid-js";
import { PortalShell, WhenLoaded } from "~/components/portal";
import { getPortal, getReleases } from "~/server/portal";

export const route = {
  preload: ({ params }) => {
    getPortal(params.provider);
    getReleases(params.provider ?? "");
  },
} satisfies RouteDefinition;

const STATUS: Record<string, "success" | "warning" | "danger"> = {
  available: "success",
  deprecated: "warning",
  blocked: "danger",
};

export default function Releases() {
  const params = useParams();
  const page = createAsync(() => getReleases(params.provider ?? ""), { deferStream: true });
  return (
    <PortalShell provider={params.provider} title={t("portal.releases.title")}>
      <PageHeader title={t("portal.releases.title")} description={t("portal.releases.lead")} />
      <WhenLoaded value={page()}>
        {(p) => (
          <DataTable
            caption={t("portal.releases.title")}
            captionHidden
            rows={p().releases}
            rowKey={(r) => r.id}
            empty={<p class="m-0 text-sm text-muted">{t("portal.releases.empty")}</p>}
            columns={[
              {
                key: "agent",
                header: t("portal.col.agent"),
                rowHeader: true,
                cell: (r) => (
                  <a
                    class="focus-ring rounded-sm text-link"
                    href={`/provider/${params.provider}/catalog/agents/${r.agent}`}
                  >
                    {p().agents.find((a) => a.slug === r.agent)?.name ?? r.agent}
                  </a>
                ),
              },
              {
                key: "version",
                header: t("portal.col.version"),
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
              {
                key: "status",
                header: t("portal.col.status"),
                cell: (r) => <Badge variant={STATUS[r.status] ?? "neutral"}>{r.status}</Badge>,
              },
              {
                key: "mode",
                header: t("portal.col.mode"),
                cell: (r) =>
                  r.managed === true
                    ? t("portal.mode.operated")
                    : r.managed === false
                      ? t("portal.mode.automated")
                      : "—",
              },
              {
                key: "released",
                header: t("portal.col.released"),
                cell: (r) => (
                  <span class="flex flex-col">
                    <span>{new Date(r.released_at).toISOString().slice(0, 10)}</span>
                    <span class="font-mono text-xs text-muted">{`${r.git_tag} · ${r.git_sha.slice(0, 7)}`}</span>
                  </span>
                ),
              },
            ]}
          />
        )}
      </WhenLoaded>
    </PortalShell>
  );
}
