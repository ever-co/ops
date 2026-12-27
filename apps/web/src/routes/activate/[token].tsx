// SPDX-License-Identifier: Apache-2.0
// `/activate/:token` — the activation door of an Ever Now purchase (integrations-spec §1.7; now-sync-spec §4).
// The buyer arrives from the e-mailed link. The page says what the link is for without a session (who operates
// what, the hours, the start — never a price, and the address only masked), offers the sign-in (the provider's
// preferred one first, rule 5), and for a signed-in person one button: Activate. The redemption makes the
// purchase's organization theirs and lands on the engagement. A used, expired or cancelled link says so.
import type { ActivationPreview } from "@ever-ops/api-client";
import { oidcButtonLabel, t } from "@ever-ops/messages";
import { Button, ButtonLink, Card, EmptyState, Field, formatMinutes, formatStart } from "@ever-ops/ui";
import { createAsync, type RouteDefinition, useParams, useSubmission } from "@solidjs/router";
import { For, type JSX, Show } from "solid-js";
import { AppShell } from "~/components/app-shell";
import { getActivation, redeemActivation } from "~/server/client";
import { getOidcIssuers } from "~/server/signin";

export const route = {
  preload: ({ params }) => {
    getActivation(params.token ?? "");
    getOidcIssuers();
  },
} satisfies RouteDefinition;

/** The issuers as buttons, the provider's preferred one first. */
function buttons(ids: string[] | undefined, hint: string | undefined) {
  const known = (ids ?? []).flatMap((id) => {
    const label = oidcButtonLabel(id);
    return label ? [{ id, label }] : [];
  });
  return [...known.filter((b) => b.id === hint), ...known.filter((b) => b.id !== hint)];
}

function Fact(props: { label: string; children: JSX.Element }) {
  return (
    <div class="flex flex-wrap items-baseline justify-between gap-x-4 gap-y-1 border-t border-line py-2 first:border-t-0">
      <dt class="text-sm text-muted">{props.label}</dt>
      <dd class="m-0 text-end">{props.children}</dd>
    </div>
  );
}

function Facts(props: { preview: ActivationPreview }) {
  const p = () => props.preview;
  return (
    <dl class="m-0" data-testid="activation-facts">
      <Fact label={t("activate.hours")}>
        <span class="nums">{formatMinutes(p().minutes)}</span>
      </Fact>
      <Fact label={t("activate.starts")}>
        <Show when={p().starts_at} fallback={t("activate.startsOnActivation")}>
          {(at) => <time datetime={at()}>{`${formatStart(at())} UTC`}</time>}
        </Show>
      </Fact>
      <Show when={p().email_hint}>{(hint) => <Fact label={t("activate.sentTo")}>{hint()}</Fact>}</Show>
      <Fact label={t("activate.validUntil")}>
        <time datetime={p().expires_at}>{`${formatStart(p().expires_at)} UTC`}</time>
      </Fact>
    </dl>
  );
}

export default function Activate() {
  const params = useParams();
  const page = createAsync(() => getActivation(params.token ?? ""), { deferStream: true });
  const issuers = createAsync(() => getOidcIssuers());
  const redeem = useSubmission(redeemActivation);
  const here = () => `/activate/${params.token ?? ""}`;
  const refusal = () => {
    const r = redeem.result;
    if (!r || r.ok) return null;
    return r.problem.code === "invalid_state" && r.problem.state === "redeemed"
      ? t("activate.error.other")
      : t("activate.error.failed");
  };
  return (
    <AppShell title={t("activate.title")} area={t("activate.title")}>
      <div class="mx-auto flex w-full max-w-[var(--measure)] flex-col gap-6">
        <Show when={page()}>
          {(loaded) => (
            <Show
              when={(() => {
                const pre = loaded().preview;
                return pre.ok ? pre.data : null;
              })()}
              fallback={
                <header class="flex flex-col gap-2" data-testid="activation-invalid">
                  <h1 class="m-0 text-2xl font-semibold tracking-tight">{t("activate.invalid.title")}</h1>
                  <p class="m-0 text-muted">{t("activate.invalid.text")}</p>
                </header>
              }
            >
              {(p) => (
                <>
                  <header class="flex flex-col gap-1">
                    <h1 class="m-0 text-2xl font-semibold tracking-tight" data-testid="activation-title">
                      {t("activate.heading", { profile: p().profile })}
                    </h1>
                    <p class="m-0 text-muted">{t("activate.operatedBy", { provider: p().provider.name })}</p>
                  </header>
                  <Show when={p().state === "ready"}>
                    <Card class="flex flex-col gap-4">
                      <Facts preview={p()} />
                    </Card>
                    <Show
                      when={loaded().visitor}
                      fallback={
                        <Card class="flex flex-col gap-4" data-testid="activation-signin">
                          <div>
                            <h2 class="m-0 text-lg font-semibold">{t("activate.signIn")}</h2>
                            <p class="m-0 mt-1 text-sm text-muted">{t("activate.signInLead")}</p>
                          </div>
                          <Show when={buttons(issuers(), p().signin_hint).length > 0}>
                            <div class="flex flex-col gap-3">
                              <For each={buttons(issuers(), p().signin_hint)}>
                                {(b, i) => (
                                  <ButtonLink
                                    href={`/v1/auth/oidc/${b.id}/start?return_to=${encodeURIComponent(here())}`}
                                    rel="external"
                                    variant={i() === 0 && p().signin_hint === b.id ? "primary" : "secondary"}
                                  >
                                    {b.label}
                                  </ButtonLink>
                                )}
                              </For>
                            </div>
                            <p class="m-0 flex items-center gap-3 text-sm text-muted">
                              <span aria-hidden="true" class="flex-1 border-t border-line" />
                              {t("signin.or")}
                              <span aria-hidden="true" class="flex-1 border-t border-line" />
                            </p>
                          </Show>
                          <form method="post" action="/sign-in" class="flex flex-col gap-4">
                            <input type="hidden" name="next" value={here()} />
                            <Field
                              label={t("signin.email")}
                              name="email"
                              type="email"
                              autocomplete="email"
                              required
                            />
                            <div aria-hidden="true" class="absolute -start-[9999px]">
                              <label>
                                Website
                                <input name="website" type="text" tabindex="-1" autocomplete="off" />
                              </label>
                            </div>
                            <Button type="submit" variant="secondary">
                              {t("signin.submit")}
                            </Button>
                          </form>
                        </Card>
                      }
                    >
                      {(visitor) => (
                        <Card class="flex flex-col gap-4" data-testid="activation-redeem">
                          <p class="m-0">{t("activate.signedInAs", { email: visitor().email })}</p>
                          <form action={redeemActivation} method="post" class="flex flex-col gap-3">
                            <input type="hidden" name="token" value={loaded().token ?? ""} />
                            <Button type="submit" class="self-start" disabled={redeem.pending}>
                              {t("activate.submit")}
                            </Button>
                          </form>
                          <Show when={!redeem.pending && refusal()}>
                            {(message) => (
                              <p class="m-0 rounded-md bg-danger-bg p-3 text-sm text-danger-fg" role="alert">
                                {message()}
                              </p>
                            )}
                          </Show>
                          <form
                            method="post"
                            action="/sign-out"
                            class="flex flex-wrap items-center gap-2 text-sm"
                          >
                            <span class="text-muted">{t("activate.notYou")}</span>
                            <Button type="submit" variant="ghost" size="sm">
                              {t("activate.switch")}
                            </Button>
                          </form>
                        </Card>
                      )}
                    </Show>
                  </Show>
                  <Show when={p().state === "redeemed"}>
                    <Card data-testid="activation-redeemed">
                      <EmptyState
                        title={t("activate.redeemed.title")}
                        text={t("activate.redeemed.text")}
                        action={<ButtonLink href="/engagements">{t("activate.redeemed.open")}</ButtonLink>}
                      />
                    </Card>
                  </Show>
                  <Show when={p().state === "expired"}>
                    <Card data-testid="activation-expired">
                      <EmptyState
                        title={t("activate.expired.title")}
                        text={t("activate.expired.text", { provider: p().provider.name })}
                      />
                    </Card>
                  </Show>
                  <Show when={p().state === "cancelled"}>
                    <Card data-testid="activation-cancelled">
                      <EmptyState title={t("activate.cancelled.title")} text={t("activate.cancelled.text")} />
                    </Card>
                  </Show>
                </>
              )}
            </Show>
          )}
        </Show>
      </div>
    </AppShell>
  );
}
