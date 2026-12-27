// SPDX-License-Identifier: Apache-2.0
// `/provider`: a person with one provider goes straight to its desk; with several, picks one
// (admin-spec §4A: "a user with several providers picks one").
import { t } from "@ever-ops/messages";
import { Card, EmptyState, PageHeader } from "@ever-ops/ui";
import { createAsync, Navigate, type RouteDefinition } from "@solidjs/router";
import { For, Match, Switch } from "solid-js";
import { PortalShell } from "~/components/portal";
import { getPortal } from "~/server/portal";

export const route = { preload: () => getPortal(undefined) } satisfies RouteDefinition;

export default function ProviderHome() {
  const ctx = createAsync(() => getPortal(undefined), { deferStream: true });
  const providers = () => ctx()?.me.providers ?? [];
  return (
    <PortalShell title={t("portal.pick.title")}>
      <Switch>
        <Match when={ctx() && providers().length === 1}>
          <Navigate href={`/provider/${encodeURIComponent(providers()[0]?.slug ?? "")}`} />
        </Match>
        <Match when={ctx() && providers().length === 0}>
          <EmptyState title={t("portal.none.title")} text={t("portal.none.text")} />
        </Match>
        <Match when={providers().length > 1}>
          <PageHeader title={t("portal.pick.title")} />
          <ul class="m-0 grid list-none gap-3 p-0 sm:grid-cols-2">
            <For each={providers()}>
              {(p) => (
                <li>
                  <Card>
                    <a class="focus-ring rounded-sm font-semibold text-link" href={`/provider/${p.slug}`}>
                      {p.name}
                    </a>
                    <p class="m-0 text-sm text-muted">{p.roles.join(", ")}</p>
                  </Card>
                </li>
              )}
            </For>
          </ul>
        </Match>
      </Switch>
    </PortalShell>
  );
}
