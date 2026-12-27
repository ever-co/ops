// SPDX-License-Identifier: Apache-2.0
// `/provider/2fa`: enrol an authenticator, or present it on this session (admin-spec §4A.1). The
// portal sends people here whenever the API answers `factor_not_enrolled` / `factor_not_presented` /
// `factor_stale`, with `next` = the page to return to (portal paths only).
import { t } from "@ever-ops/messages";
import { Button, ButtonLink, Card, PageHeader, TextField } from "@ever-ops/ui";
import { createAsync, useSearchParams, useSubmission } from "@solidjs/router";
import { For, Show } from "solid-js";
import { FormResult, PortalShell } from "~/components/portal";
import { confirmFactor, enrolFactor, getPortal, presentFactor } from "~/server/portal";

export default function SecondFactor() {
  const [params] = useSearchParams();
  const next = () => {
    const n = typeof params.next === "string" ? params.next : "/provider";
    const own = n.startsWith("/provider") || n === "/console" || n.startsWith("/console?");
    return own && !n.startsWith("//") ? n : "/provider";
  };
  const ctx = createAsync(() => getPortal(undefined), { deferStream: true });
  const enrol = useSubmission(enrolFactor);
  const confirm = useSubmission(confirmFactor);
  const present = useSubmission(presentFactor);
  const enrolment = () => {
    const r = enrol.result;
    return r?.ok && r.step === "enrolled" ? r.enrolment : null;
  };
  const recovery = () => {
    const r = confirm.result;
    return r?.ok && r.step === "confirmed" ? r : null;
  };
  const problem = (r: unknown) =>
    r && typeof r === "object" && "ok" in r && r.ok === false
      ? (r as { ok: false; problem: { status: number; code: string; title: string } })
      : undefined;
  return (
    <PortalShell title={t("portal.2fa.title")}>
      <PageHeader title={t("portal.2fa.title")} description={t("portal.2fa.lead")} />
      <Card class="flex max-w-xl flex-col gap-4">
        <Show
          when={!recovery()}
          fallback={
            <div class="flex flex-col gap-3" data-testid="recovery-codes">
              <h2 class="m-0 text-lg font-semibold">{t("portal.2fa.recoveryTitle")}</h2>
              <p class="m-0 text-sm text-muted">{t("portal.2fa.recoveryLead")}</p>
              <ul class="m-0 grid list-none grid-cols-2 gap-1 p-0 font-mono text-sm">
                <For each={recovery()?.recovery}>{(c) => <li>{c}</li>}</For>
              </ul>
              <ButtonLink href={recovery()?.next ?? "/provider"}>{t("portal.2fa.continue")}</ButtonLink>
            </div>
          }
        >
          <Show
            when={ctx()?.me.factor.enrolled}
            fallback={
              <Show
                when={enrolment()}
                fallback={
                  <form action={enrolFactor} method="post" class="flex flex-col gap-3">
                    <Button type="submit" disabled={enrol.pending}>
                      {t("portal.2fa.enrol")}
                    </Button>
                    <FormResult result={problem(enrol.result)} pending={enrol.pending} />
                  </form>
                }
              >
                {(e) => (
                  <form action={confirmFactor} method="post" class="flex flex-col gap-3">
                    <p class="m-0 text-sm">{t("portal.2fa.enrolLead")}</p>
                    <p class="m-0 text-sm">
                      {t("portal.2fa.secret")}:{" "}
                      <code class="break-all font-mono" data-testid="totp-secret">
                        {e().secret}
                      </code>
                    </p>
                    <p class="m-0 text-sm">
                      <a class="focus-ring rounded-sm text-link" href={e().otpauth_uri}>
                        {t("portal.2fa.uri")}
                      </a>
                    </p>
                    <input type="hidden" name="next" value={next()} />
                    <TextField
                      label={t("portal.2fa.code")}
                      name="code"
                      inputMode="numeric"
                      autocomplete="one-time-code"
                      required
                    />
                    <Button type="submit" disabled={confirm.pending}>
                      {t("portal.2fa.confirm")}
                    </Button>
                    <FormResult result={problem(confirm.result)} pending={confirm.pending} />
                  </form>
                )}
              </Show>
            }
          >
            <form action={presentFactor} method="post" class="flex flex-col gap-3">
              <input type="hidden" name="next" value={next()} />
              <TextField
                label={t("portal.2fa.code")}
                name="code"
                inputMode="numeric"
                autocomplete="one-time-code"
              />
              <TextField label={t("portal.2fa.recoveryCode")} name="recovery_code" autocomplete="off" />
              <Button type="submit" disabled={present.pending}>
                {t("portal.2fa.present")}
              </Button>
              <FormResult result={present.result} pending={present.pending} />
            </form>
          </Show>
        </Show>
      </Card>
    </PortalShell>
  );
}
