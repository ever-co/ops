// SPDX-License-Identifier: Apache-2.0
// The customer area's shell (customer-app-spec §6) and the operator console's: the same header as the provider
// portal — the logo, the area, the theme toggle, sign out — with the links a person's memberships give them.
// Shared pieces of the pages below it: the loaded-or-refused switch and an engagement's state badge.
import type { Me, ProblemBody } from "@ever-ops/api-client";
import { t } from "@ever-ops/messages";
import { Badge, type BadgeVariant, Button, ErrorState, Logo, ThemeToggle } from "@ever-ops/ui";
import { Meta, Title } from "@solidjs/meta";
import { createAsync, useLocation } from "@solidjs/router";
import { type Accessor, For, type JSX, Show } from "solid-js";
import { getVisitor, type Loaded } from "~/server/client";

type MessageKey = Parameters<typeof t>[0];

function links(me: Me | null | undefined): { key: MessageKey; path: string }[] {
  if (!me) return [];
  const out: { key: MessageKey; path: string }[] = [{ key: "app.nav.engagements", path: "/engagements" }];
  if (me.providers.length > 0) {
    out.push({ key: "app.nav.console", path: "/console" }, { key: "app.nav.portal", path: "/provider" });
  }
  return out;
}

export function AppShell(props: { title: string; area: string; children: JSX.Element }) {
  const me = createAsync(() => getVisitor(), { deferStream: true });
  const location = useLocation();
  const current = (path: string) => location.pathname === path || location.pathname.startsWith(`${path}/`);
  return (
    <div class="flex min-h-dvh flex-col">
      <Title>{`${props.title} · ${t("brand.name")}`}</Title>
      <Meta name="robots" content="noindex" />
      <header class="border-b border-line bg-surface">
        <div class="mx-auto flex max-w-6xl flex-wrap items-center gap-x-6 gap-y-3 px-[var(--frame-gutter)] py-3">
          <a
            href={me() ? "/engagements" : "/"}
            class="focus-ring flex items-center gap-2 rounded-sm text-fg no-underline"
            aria-label={`${t("brand.name")} · ${props.area}`}
          >
            <Logo class="h-5" label={null} />
            <span class="text-muted">· {props.area}</span>
          </a>
          <div class="ms-auto flex items-center gap-2">
            <ThemeToggle labels={{ toLight: t("theme.toLight"), toDark: t("theme.toDark") }} />
            <Show when={me()}>
              <form method="post" action="/sign-out">
                <Button type="submit" variant="ghost" size="sm">
                  {t("app.signOut")}
                </Button>
              </form>
            </Show>
          </div>
        </div>
        <Show when={links(me()).length > 1}>
          <nav aria-label={t("app.nav.label")} class="mx-auto max-w-6xl px-[var(--frame-gutter)]">
            <ul class="m-0 flex list-none flex-wrap gap-x-1 p-0">
              <For each={links(me())}>
                {(item) => (
                  <li>
                    <a
                      href={item.path}
                      aria-current={current(item.path) ? "page" : undefined}
                      class="focus-ring inline-block rounded-t-md border-b-2 border-transparent px-3 py-2 text-sm text-muted no-underline hover:text-fg aria-[current=page]:border-fg aria-[current=page]:text-fg"
                    >
                      {t(item.key)}
                    </a>
                  </li>
                )}
              </For>
            </ul>
          </nav>
        </Show>
      </header>
      <main class="mx-auto flex w-full max-w-6xl flex-1 flex-col gap-6 px-[var(--frame-gutter)] py-8">
        {props.children}
      </main>
    </div>
  );
}

/** Renders a read's data, or what replaced it (`refused` decides how a refusal looks; the default names the code). */
export function WhenRead<T>(props: {
  value: Loaded<T> | undefined;
  refused?: (problem: ProblemBody) => JSX.Element;
  children: (data: Accessor<T>) => JSX.Element;
}) {
  return (
    <Show when={props.value}>
      {(r) => (
        <Show
          when={r().ok ? (r() as { ok: true; data: T }).data : undefined}
          fallback={(() => {
            const problem = (r() as { ok: false; problem: ProblemBody }).problem;
            return props.refused ? (
              props.refused(problem)
            ) : (
              <ErrorState title={t("app.error.title")} text={`${problem.title} (${problem.code})`} />
            );
          })()}
        >
          {(d) => props.children(d as Accessor<T>)}
        </Show>
      )}
    </Show>
  );
}

const STATE_VARIANT: Record<string, BadgeVariant> = {
  draft: "neutral",
  trial: "info",
  active: "success",
  paused: "warning",
  ended: "neutral",
};
const STATE_KEY: Record<string, MessageKey> = {
  draft: "engagement.state.draft",
  trial: "engagement.state.trial",
  active: "engagement.state.active",
  paused: "engagement.state.paused",
  ended: "engagement.state.ended",
};

/** An engagement's state in words ("Not started", "Running" …). */
export function EngagementState(props: { state: string }) {
  return (
    <Badge variant={STATE_VARIANT[props.state] ?? "neutral"} data-state={props.state}>
      {STATE_KEY[props.state] ? t(STATE_KEY[props.state] as MessageKey) : props.state}
    </Badge>
  );
}

/** The engagement's subject: the team's name, else the Ever Now handle, else its code. */
export function subjectOf(e: {
  code: string;
  team?: { name: string };
  ever_now?: { handle: string };
}): string {
  return e.team?.name ?? e.ever_now?.handle ?? e.code;
}
