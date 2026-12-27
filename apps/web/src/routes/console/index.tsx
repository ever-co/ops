// SPDX-License-Identifier: Apache-2.0
// `/console` — the operator console's queue (operator-console-spec §4): what needs a person at
// the provider, most urgent first — a new Ever Now purchase, a buyer who has not activated, a sale that matched
// no profile, an approval, a stuck agent. An operator claims an item; an item with an approval can be approved
// or rejected with a reason. A person of several providers picks one (`?provider=`).
import type { QueueItemView } from "@ever-ops/api-client";
import { t } from "@ever-ops/messages";
import { Badge, type BadgeVariant, Button, Card, EmptyState, PageHeader, TextField } from "@ever-ops/ui";
import { createAsync, type RouteDefinition, useSearchParams, useSubmission } from "@solidjs/router";
import { For, Show } from "solid-js";
import { AppShell, WhenRead } from "~/components/app-shell";
import { type ActionResult, approveItem, claimItem, getConsole, rejectItem } from "~/server/console";

export const route = {
  preload: ({ location }) => getConsole(location.query.provider as string | undefined),
} satisfies RouteDefinition;

const PRIORITY_VARIANT: Record<string, BadgeVariant> = {
  P0: "danger",
  P1: "danger",
  P2: "warning",
  P3: "neutral",
};

function Outcome(props: { result: ActionResult | undefined; pending: boolean }) {
  return (
    <Show when={!props.pending && props.result}>
      {(r) => (
        <Show
          when={r().ok}
          fallback={
            <p class="m-0 rounded-md bg-danger-bg p-2 text-sm text-danger-fg" role="alert">
              {(() => {
                const p = (r() as { ok: false; problem: { detail?: string; title: string } }).problem;
                return p.detail ?? p.title;
              })()}
            </p>
          }
        >
          <p class="m-0 text-sm text-ok" role="status">
            {(() => {
              const m = (r() as { ok: true; message: string }).message;
              return m === "claimed"
                ? t("console.done.claimed")
                : m === "approved"
                  ? t("console.done.approved")
                  : t("console.done.rejected");
            })()}
          </p>
        </Show>
      )}
    </Show>
  );
}

function Item(props: { provider: string; item: QueueItemView }) {
  const claim = useSubmission(claimItem, ([form]) => form.get("item") === props.item.id);
  const approve = useSubmission(approveItem, ([form]) => form.get("item") === props.item.id);
  const reject = useSubmission(rejectItem, ([form]) => form.get("item") === props.item.id);
  const i = () => props.item;
  const raised = () =>
    new Intl.DateTimeFormat("en-GB", {
      day: "numeric",
      month: "short",
      hour: "2-digit",
      minute: "2-digit",
      timeZone: "UTC",
    }).format(new Date(i().raised_at));
  return (
    <li data-testid={`queue-${i().kind}`}>
      <Card class="flex flex-col gap-3">
        <div class="flex flex-wrap items-start justify-between gap-x-4 gap-y-2">
          <div class="flex min-w-0 flex-col gap-1">
            <h2 class="m-0 text-base font-semibold">{i().title}</h2>
            <Show when={i().detail}>{(d) => <p class="m-0 text-sm text-muted">{d()}</p>}</Show>
          </div>
          <Badge variant={PRIORITY_VARIANT[i().priority] ?? "neutral"}>{i().priority}</Badge>
        </div>
        <p class="m-0 flex flex-wrap items-center gap-x-3 gap-y-1 text-sm text-muted">
          <Show when={i().engagement}>{(e) => <span class="nums text-fg">{e().code}</span>}</Show>
          <span>{i().kind}</span>
          <time datetime={i().raised_at}>{t("console.raised", { when: `${raised()} UTC` })}</time>
          <Show when={i().claimed}>
            <span>{i().claimed_by_me ? t("console.claimed.me") : t("console.claimed.other")}</span>
          </Show>
        </p>
        <div class="flex flex-wrap items-end gap-3">
          <Show when={!i().claimed}>
            <form action={claimItem} method="post">
              <input type="hidden" name="provider" value={props.provider} />
              <input type="hidden" name="item" value={i().id} />
              <Button type="submit" variant="secondary" size="sm" disabled={claim.pending}>
                {t("console.claim")}
                <span class="sr-only">{` ${i().title}`}</span>
              </Button>
            </form>
          </Show>
          <Show when={i().approval_id}>
            <form action={approveItem} method="post">
              <input type="hidden" name="provider" value={props.provider} />
              <input type="hidden" name="item" value={i().id} />
              <Button type="submit" size="sm" disabled={approve.pending}>
                {t("console.approve")}
                <span class="sr-only">{` ${i().title}`}</span>
              </Button>
            </form>
            <form action={rejectItem} method="post" class="flex flex-wrap items-end gap-2">
              <input type="hidden" name="provider" value={props.provider} />
              <input type="hidden" name="item" value={i().id} />
              <TextField label={t("console.reject.reason")} name="reason" required />
              <Button type="submit" variant="secondary" size="sm" disabled={reject.pending}>
                {t("console.reject")}
                <span class="sr-only">{` ${i().title}`}</span>
              </Button>
            </form>
          </Show>
        </div>
        <Outcome result={claim.result} pending={Boolean(claim.pending)} />
        <Outcome result={approve.result} pending={Boolean(approve.pending)} />
        <Outcome result={reject.result} pending={Boolean(reject.pending)} />
      </Card>
    </li>
  );
}

export default function Console() {
  const [params] = useSearchParams();
  const wanted = () => (typeof params.provider === "string" ? params.provider : undefined);
  const page = createAsync(() => getConsole(wanted()), { deferStream: true });
  return (
    <AppShell title={t("console.title")} area={t("console.title")}>
      <Show when={page()}>
        {(p) => (
          <Show
            when={p().provider}
            fallback={
              <Show
                when={p().providers.length > 0}
                fallback={<EmptyState title={t("console.none.title")} text={t("console.none.text")} />}
              >
                <PageHeader title={t("console.pick")} />
                <ul class="m-0 flex list-none flex-col gap-2 p-0" data-testid="console-providers">
                  <For each={p().providers}>
                    {(prov) => (
                      <li>
                        <a
                          class="focus-ring rounded-sm text-link"
                          href={`/console?provider=${encodeURIComponent(prov.slug)}`}
                        >
                          {prov.name}
                        </a>
                      </li>
                    )}
                  </For>
                </ul>
              </Show>
            }
          >
            {(prov) => (
              <>
                <PageHeader
                  title={t("console.title")}
                  description={t("console.lead", { provider: prov().name })}
                />
                <WhenRead value={p().queue ?? undefined}>
                  {(items) => (
                    <Show
                      when={items().length > 0}
                      fallback={
                        <Card>
                          <EmptyState title={t("console.empty.title")} text={t("console.empty.text")} />
                        </Card>
                      }
                    >
                      <ul class="m-0 flex list-none flex-col gap-3 p-0" data-testid="queue">
                        <For each={items()}>{(item) => <Item provider={prov().slug} item={item} />}</For>
                      </ul>
                    </Show>
                  )}
                </WhenRead>
              </>
            )}
          </Show>
        )}
      </Show>
    </AppShell>
  );
}
