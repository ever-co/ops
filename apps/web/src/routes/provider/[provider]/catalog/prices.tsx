// SPDX-License-Identifier: Apache-2.0
// `/provider/:slug/catalog/prices` — the **read-only** mirror of every Ever Now listing of this provider
// (admin-spec §4A.2): price, billing mode, block discounts and member rates with their read time, and
// **Edit in Ever Now**. There is no input on this page: prices are Ever Now's (Now-vs-Ops).
import { t } from "@ever-ops/messages";
import { BillingModeBadge, DataTable, PageHeader, RateChip } from "@ever-ops/ui";
import { createAsync, type RouteDefinition, useParams } from "@solidjs/router";
import { Show } from "solid-js";
import { PortalShell, WhenLoaded, webUrl } from "~/components/portal";
import { getPortal, getPrices, type PriceRow } from "~/server/portal";

export const route = {
  preload: ({ params }) => {
    getPortal(params.provider);
    getPrices(params.provider ?? "");
  },
} satisfies RouteDefinition;

const UNIT: Record<string, "operated_agent_hour" | "agent_hour" | "team_hour" | "hour"> = {
  "operated agent-hour": "operated_agent_hour",
  "agent-hour": "agent_hour",
  "team-hour": "team_hour",
};

function price(row: PriceRow) {
  const l = row.mirror?.listing;
  const amount = l?.hourly ?? l?.team_rate;
  if (!l || !amount) return null;
  return {
    amountMinor: amount.amount_minor,
    currency: amount.currency,
    unit: UNIT[amount.unit] ?? ("hour" as const),
    source: l.source,
    readAt: l.read_at,
  };
}

export default function Prices() {
  const params = useParams();
  const rows = createAsync(() => getPrices(params.provider ?? ""), { deferStream: true });
  const editor = (r: PriceRow) => `/provider/${params.provider}/catalog/${r.kind}/${r.slug}`;
  return (
    <PortalShell provider={params.provider} title={t("portal.prices.title")}>
      <PageHeader title={t("portal.prices.title")} description={t("portal.prices.lead")} />
      <WhenLoaded value={rows()}>
        {(list) => (
          <div data-testid="price-mirror" data-readonly="true">
            <DataTable
              caption={t("portal.prices.title")}
              captionHidden
              rows={list()}
              rowKey={(r) => `${r.kind}/${r.slug}`}
              columns={[
                {
                  key: "name",
                  header: t("portal.col.name"),
                  rowHeader: true,
                  cell: (r) => (
                    <a class="focus-ring rounded-sm text-link" href={editor(r)}>
                      {r.name}
                    </a>
                  ),
                },
                { key: "kind", header: t("portal.col.kind"), cell: (r) => r.kind.replace(/s$/, "") },
                {
                  key: "price",
                  header: t("portal.col.listedPrice"),
                  cell: (r) => (
                    <Show
                      when={price(r)}
                      fallback={
                        <span class="text-sm text-muted">
                          {r.link ? t("portal.price.notRead") : t("portal.price.notListed")}
                        </span>
                      }
                    >
                      {(p) => (
                        <span class="flex flex-col gap-1">
                          <RateChip price={p()} />
                          <Show when={(r.mirror?.listing?.member_rates.length ?? 0) > 0}>
                            <span class="text-xs text-muted">
                              {t("portal.price.memberRates", {
                                count: r.mirror?.listing?.member_rates.length ?? 0,
                              })}
                            </span>
                          </Show>
                        </span>
                      )}
                    </Show>
                  ),
                },
                {
                  key: "billing",
                  header: t("portal.col.billing"),
                  cell: (r) => (
                    <Show when={r.billingMode} fallback="—">
                      {(mode) => (
                        <BillingModeBadge mode={mode() as "per_member" | "team_rate"} explain={false} />
                      )}
                    </Show>
                  ),
                },
                {
                  key: "everNow",
                  header: t("portal.col.everNow"),
                  cell: (r) => (
                    <Show when={webUrl(r.mirror?.console_url)} fallback={<span class="text-muted">—</span>}>
                      {(url) => (
                        <a
                          class="focus-ring rounded-sm text-link"
                          href={url()}
                          target="_blank"
                          rel="noopener noreferrer"
                          data-testid="edit-in-ever-now"
                        >
                          {t("portal.price.editInEverNow")}
                          <span class="sr-only"> {`${r.name} ${t("portal.price.opensEverNow")}`}</span>
                        </a>
                      )}
                    </Show>
                  ),
                },
              ]}
            />
          </div>
        )}
      </WhenLoaded>
    </PortalShell>
  );
}
