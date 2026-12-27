// SPDX-License-Identifier: Apache-2.0
// Staff hello: who is signed in on the admin origin and which staff scopes they hold. Staff are
// never implied by provider membership (data-model D5); the scope list is the authority.
import { t } from "@ever-ops/messages";
import { Button, Card } from "@ever-ops/ui";
import { Title } from "@solidjs/meta";
import { createAsync, type RouteDefinition } from "@solidjs/router";
import { For, Show } from "solid-js";
import { getMe } from "~/server/me";

export const route = { preload: () => getMe() } satisfies RouteDefinition;

export default function StaffHello() {
  const me = createAsync(() => getMe(), { deferStream: true });
  return (
    <main class="mx-auto flex min-h-dvh max-w-[var(--measure)] flex-col gap-6 px-[var(--frame-gutter)] py-12">
      <Title>{t("admin.title")}</Title>
      <Show when={me()}>
        {(m) => (
          <>
            <header class="flex items-center justify-between gap-4">
              <h1 class="text-2xl font-semibold" data-testid="hello">
                {t("hello.title", { name: m().user.display_name })}
              </h1>
              <form method="post" action="/sign-out">
                <Button type="submit" variant="secondary">
                  {t("hello.signOut")}
                </Button>
              </form>
            </header>
            <p class="text-muted">{t("hello.signedInAs", { email: m().user.email })}</p>
            <Card>
              <h2 class="mb-2 font-semibold" data-testid="staff">
                {t("hello.staff", { count: m().staff_scopes.length })}
              </h2>
              <ul class="flex flex-wrap gap-2 text-xs">
                <For each={m().staff_scopes} fallback={<li class="text-muted">{t("hello.none")}</li>}>
                  {(s) => <li class="rounded-full border border-line px-2 py-0.5 font-mono">{s}</li>}
                </For>
              </ul>
            </Card>
          </>
        )}
      </Show>
    </main>
  );
}
