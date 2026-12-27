// SPDX-License-Identifier: Apache-2.0
// `/engagements` — every engagement of the organizations the person belongs to (customer-app-spec §6.1):
// what works for them, who operates it, its state and start. Each row opens the overview.
import { t } from "@ever-ops/messages";
import { Card, EmptyState, formatStart, PageHeader } from "@ever-ops/ui";
import { createAsync, type RouteDefinition } from "@solidjs/router";
import { For, Show } from "solid-js";
import { AppShell, EngagementState, subjectOf, WhenRead } from "~/components/app-shell";
import { getEngagements } from "~/server/client";

export const route = { preload: () => getEngagements() } satisfies RouteDefinition;

export default function Engagements() {
  const list = createAsync(() => getEngagements(), { deferStream: true });
  return (
    <AppShell title={t("engagements.title")} area={t("engagements.title")}>
      <PageHeader title={t("engagements.title")} description={t("engagements.lead")} />
      <WhenRead value={list()}>
        {(data) => (
          <Show
            when={data().rows.length > 0}
            fallback={
              <Card>
                <EmptyState title={t("engagements.empty.title")} text={t("engagements.empty.text")} />
              </Card>
            }
          >
            <ul class="m-0 flex list-none flex-col gap-3 p-0" data-testid="engagements">
              <For each={data().rows}>
                {(row) => (
                  <li>
                    <a
                      href={`/engagements/${row.engagement.id}/overview`}
                      class="focus-ring block rounded-lg text-fg no-underline"
                      data-testid={`engagement-${row.engagement.code}`}
                    >
                      <Card class="flex flex-wrap items-center justify-between gap-x-6 gap-y-2 hover:border-line-strong">
                        <div class="flex min-w-0 flex-col gap-1">
                          <span class="font-semibold">{subjectOf(row.engagement)}</span>
                          <span class="text-sm text-muted">
                            {`${row.engagement.code} · ${t("engagement.operatedBy", { provider: row.engagement.provider.name })} · ${row.org.name}`}
                          </span>
                        </div>
                        <div class="flex flex-wrap items-center gap-3 text-sm">
                          <Show when={row.engagement.started_at ?? row.engagement.starts_at}>
                            {(at) => (
                              <time datetime={at()} class="text-muted">{`${formatStart(at())} UTC`}</time>
                            )}
                          </Show>
                          <EngagementState state={row.engagement.state} />
                        </div>
                      </Card>
                    </a>
                  </li>
                )}
              </For>
            </ul>
          </Show>
        )}
      </WhenRead>
    </AppShell>
  );
}
