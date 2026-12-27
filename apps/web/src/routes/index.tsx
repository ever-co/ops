// SPDX-License-Identifier: Apache-2.0
// The public landing + sign-in page (a marketing route: full kit, ≤ 64 KB inline CSS).
// The form is a plain HTML POST to /sign-in (handled by the production server), so it works
// without JavaScript; the hidden `website` field is the honeypot. Above it, one plain link per OIDC
// issuer of EVER_OPS_OIDC_ISSUERS ("Sign in with Ever ID", "Sign in with Rauthy"), none when the list is unset;
// `rel="external"` keeps the router from taking the click (the hop is served by the Node server, not a route).
import { oidcButtonLabel, signInError, t } from "@ever-ops/messages";
import { Button, ButtonLink, Card, Field, Logo, OperatedBadge, ThemeToggle } from "@ever-ops/ui";
import { Meta, Title } from "@solidjs/meta";
import { createAsync, type RouteDefinition, useSearchParams } from "@solidjs/router";
import { For, Show } from "solid-js";
import { getOidcIssuers } from "~/server/signin";

export const route = { preload: () => getOidcIssuers() } satisfies RouteDefinition;

/** One button per OIDC issuer the API offers, in its order (an id without a label is skipped). */
function oidcButtons(ids: string[] | undefined) {
  return (ids ?? []).flatMap((id) => {
    const label = oidcButtonLabel(id);
    return label ? [{ id, label }] : [];
  });
}

export default function Landing() {
  const [params] = useSearchParams();
  const issuers = createAsync(() => getOidcIssuers(), { deferStream: true });
  const buttons = () => oidcButtons(issuers());
  const error = () => signInError(typeof params.error === "string" ? params.error : null);
  // where to land after the sign-in (a page that needed a session sent the visitor here); the server keeps
  // only same-origin paths
  const next = () => (typeof params.next === "string" && params.next.startsWith("/") ? params.next : null);
  const startHref = (id: string) => {
    const n = next();
    return n ? `/v1/auth/oidc/${id}/start?return_to=${encodeURIComponent(n)}` : `/v1/auth/oidc/${id}/start`;
  };
  return (
    <main class="mx-auto flex min-h-dvh max-w-[var(--measure)] flex-col justify-center gap-8 px-[var(--frame-gutter)] py-12">
      <Title>{`${t("brand.name")} — ${t("signin.title")}`}</Title>
      <Meta name="description" content={t("brand.tagline")} />
      <header class="flex flex-col gap-3">
        <ThemeToggle class="self-end" labels={{ toLight: t("theme.toLight"), toDark: t("theme.toDark") }} />
        <div class="flex items-center gap-3">
          <Logo label={t("brand.name")} data-testid="brand" />
          <OperatedBadge />
        </div>
        <p class="text-lg text-fg">{t("brand.tagline")}</p>
        <p class="text-muted">{t("landing.lead")}</p>
      </header>
      <Card>
        <h1 class="mb-4 text-xl font-semibold">{t("signin.title")}</h1>
        <Show when={params.sent}>
          <p class="mb-4 rounded-md bg-surface-2 p-3 text-sm" role="status" data-testid="sent">
            {t("signin.sent")}
          </p>
        </Show>
        <Show when={error()}>
          {(message) => (
            <p class="mb-4 rounded-md bg-danger-bg p-3 text-sm text-danger-fg" role="alert">
              {message()}
            </p>
          )}
        </Show>
        <Show when={buttons().length > 0}>
          <div class="flex flex-col gap-3" data-testid="oidc">
            <For each={buttons()}>
              {(b) => (
                <ButtonLink
                  href={startHref(b.id)}
                  rel="external"
                  variant="secondary"
                  data-testid={`oidc-${b.id}`}
                >
                  {b.label}
                </ButtonLink>
              )}
            </For>
          </div>
          <p class="my-4 flex items-center gap-3 text-sm text-muted">
            <span aria-hidden="true" class="flex-1 border-t border-line" />
            {t("signin.or")}
            <span aria-hidden="true" class="flex-1 border-t border-line" />
          </p>
        </Show>
        <form method="post" action="/sign-in" class="flex flex-col gap-4">
          <Show when={next()}>{(n) => <input type="hidden" name="next" value={n()} />}</Show>
          <Field label={t("signin.email")} name="email" type="email" autocomplete="email" required />
          <div aria-hidden="true" class="absolute -start-[9999px]">
            <label>
              Website
              <input name="website" type="text" tabindex="-1" autocomplete="off" />
            </label>
          </div>
          <Button type="submit">{t("signin.submit")}</Button>
        </form>
      </Card>
    </main>
  );
}
