// SPDX-License-Identifier: Apache-2.0
// Staff sign-in (ops-admin.ever.co, its own origin; public, staff MFA). Magic links for this origin open on the admin origin and create an `admin` session.
// OIDC buttons: EVER_OPS_OIDC_ADMIN_ISSUERS only (admin-spec §2.1: staff, fresh login, 12 h); none when unset.
// `rel="external"`: the hop is served by this origin's Node server, so the router must not take the click.
import { oidcButtonLabel, signInError, t } from "@ever-ops/messages";
import { Button, ButtonLink, Card, Field, Logo } from "@ever-ops/ui";
import { Title } from "@solidjs/meta";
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

export default function StaffSignIn() {
  const [params] = useSearchParams();
  const issuers = createAsync(() => getOidcIssuers(), { deferStream: true });
  const buttons = () => oidcButtons(issuers());
  const error = () => signInError(typeof params.error === "string" ? params.error : null);
  return (
    <main class="mx-auto flex min-h-dvh max-w-[var(--measure)] flex-col justify-center gap-6 px-[var(--frame-gutter)] py-12">
      <Title>{t("admin.title")}</Title>
      <header class="flex flex-col gap-3">
        <Logo class="self-start" label={t("brand.name")} data-testid="brand" />
        <h1 class="m-0 text-xl font-medium">{t("signin.title")}</h1>
        <p class="text-muted">{t("admin.lead")}</p>
      </header>
      <Card>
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
                  href={`/v1/auth/oidc/${b.id}/start`}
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
