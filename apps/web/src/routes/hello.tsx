// SPDX-License-Identifier: Apache-2.0
// The signed-in hello page ("Rauthy sign-in on a hello page at ops-app-dev.ever.co in the dark
// theme"). Data comes from /v1/me through row-level security; nothing here is cached.
import { t } from "@ever-ops/messages";
import { Button, ButtonLink, Card, ThemeToggle } from "@ever-ops/ui";
import { Meta, Title } from "@solidjs/meta";
import { createAsync, type RouteDefinition } from "@solidjs/router";
import { For, Show } from "solid-js";
import { getMe } from "~/server/me";

export const route = { preload: () => getMe() } satisfies RouteDefinition;

export default function Hello() {
  const me = createAsync(() => getMe(), { deferStream: true });
  return (
    <main class="mx-auto flex min-h-dvh max-w-[var(--measure)] flex-col gap-6 px-[var(--frame-gutter)] py-12">
      <Title>{t("brand.name")}</Title>
      <Meta name="robots" content="noindex" />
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
              <h2 class="mb-2 font-semibold">{t("hello.providers")}</h2>
              <ul class="flex flex-col gap-1" data-testid="providers">
                <For each={m().providers} fallback={<li class="text-muted">{t("hello.none")}</li>}>
                  {(p) => <li>{p.display_name}</li>}
                </For>
              </ul>
            </Card>
            <Card>
              <h2 class="mb-2 font-semibold">{t("hello.orgs")}</h2>
              <ul class="flex flex-col gap-1">
                <For each={m().orgs} fallback={<li class="text-muted">{t("hello.none")}</li>}>
                  {(o) => <li>{o.name}</li>}
                </For>
              </ul>
            </Card>
            <Show when={m().providers.length > 0}>
              <ButtonLink href="/provider" class="self-start" data-testid="open-portal">
                {t("hello.portal")}
              </ButtonLink>
            </Show>
            <Show when={m().staff_scopes.length > 0}>
              <p class="text-sm text-muted">{t("hello.staff", { count: m().staff_scopes.length })}</p>
            </Show>
            <ThemeToggle back="/hello" labels={{ toLight: t("theme.toLight"), toDark: t("theme.toDark") }} />
          </>
        )}
      </Show>
    </main>
  );
}
