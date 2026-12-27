// SPDX-License-Identifier: Apache-2.0
// The provider portal's shell and shared panels (admin-spec §4A): the navigation, the refusal shown for
// a provider the person does not belong to, form results, the read-only Ever Now price mirror and the
// publication controls. Nothing here renders an editable price: the mirror panel only reads.
import type {
  ListedAmount,
  ListingMirror,
  ListingView,
  MyProvider,
  PriceMirrorView,
  ProblemBody,
} from "@ever-ops/api-client";
import { t } from "@ever-ops/messages";
import {
  Badge,
  type BadgeVariant,
  BillingModeBadge,
  Button,
  Card,
  EmptyState,
  ErrorState,
  ListedPrice,
  Logo,
  ProviderSwitcher,
  RateChip,
  ThemeToggle,
} from "@ever-ops/ui";
import { Meta, Title } from "@solidjs/meta";
import { createAsync, useLocation, useNavigate, useSubmission } from "@solidjs/router";
import { type Accessor, For, type JSX, Show } from "solid-js";
import {
  type ActionResult,
  getPortal,
  type Kind,
  type Loaded,
  listOnEverNow,
  publish,
  pullListing,
  unpublish,
} from "~/server/portal";

type MessageKey = Parameters<typeof t>[0];

const NAV: { key: MessageKey; path: string }[] = [
  { key: "portal.nav.desk", path: "" },
  { key: "portal.nav.agents", path: "/catalog/agents" },
  { key: "portal.nav.humans", path: "/catalog/humans" },
  { key: "portal.nav.teams", path: "/catalog/teams" },
  { key: "portal.nav.prices", path: "/catalog/prices" },
  { key: "portal.nav.releases", path: "/releases" },
  { key: "portal.nav.operators", path: "/operators" },
];

/** A link target read from Ever Now or the API: http(s) only (never `javascript:`), else nothing. */
export function webUrl(value: string | null | undefined): string | undefined {
  if (!value) return undefined;
  try {
    const url = new URL(value);
    return url.protocol === "https:" || url.protocol === "http:" ? url.href : undefined;
  } catch {
    return undefined;
  }
}

/** Agent tiers (engineer / senior / lead; specialists are priced at a tier in Ever Now). */
export const TIERS = [
  { value: "engineer", label: "Engineer" },
  { value: "senior", label: "Senior" },
  { value: "lead", label: "Lead" },
  { value: "specialist", label: "Specialist" },
];

/** Whether the membership holds a scope (api-spec §1.3.2; the API decides, this only explains). */
export function can(m: MyProvider | null | undefined, scope: string): boolean {
  return Boolean(m?.scopes.includes(scope));
}

export function PortalShell(props: { provider?: string; title: string; children: JSX.Element }) {
  const ctx = createAsync(() => getPortal(props.provider), { deferStream: true });
  const location = useLocation();
  const navigate = useNavigate();
  const root = () => `/provider/${props.provider ?? ""}`;
  const current = (path: string) => {
    const here = location.pathname.replace(/\/+$/, "");
    const target = `${root()}${path}`.replace(/\/+$/, "");
    return path === "" ? here === target : here === target || here.startsWith(`${target}/`);
  };
  return (
    <div class="flex min-h-dvh flex-col">
      <Title>{`${props.title} · ${t("portal.title")} · ${t("brand.name")}`}</Title>
      <Meta name="robots" content="noindex" />
      <header class="border-b border-line bg-surface">
        <div class="mx-auto flex max-w-6xl flex-wrap items-center gap-x-6 gap-y-3 px-[var(--frame-gutter)] py-3">
          <a
            href="/provider"
            class="focus-ring flex items-center gap-2 rounded-sm text-fg no-underline"
            aria-label={`${t("brand.name")} · ${t("portal.title")}`}
          >
            <Logo label={null} />
            <span class="text-muted">· {t("portal.title")}</span>
          </a>
          <Show when={ctx()}>
            {(c) => (
              <Show when={props.provider && c().me.providers.length > 1}>
                <ProviderSwitcher
                  providers={c().me.providers.map((p) => ({ id: p.slug, name: p.name }))}
                  current={props.provider ?? ""}
                  onChange={(slug) => navigate(`/provider/${encodeURIComponent(slug)}`)}
                />
              </Show>
            )}
          </Show>
          <div class="ms-auto flex items-center gap-2">
            <ThemeToggle labels={{ toLight: t("theme.toLight"), toDark: t("theme.toDark") }} />
            <form method="post" action="/sign-out">
              <Button type="submit" variant="ghost" size="sm">
                {t("portal.signOut")}
              </Button>
            </form>
          </div>
        </div>
        <Show when={props.provider && ctx()?.membership}>
          <nav aria-label={t("portal.nav.label")} class="mx-auto max-w-6xl px-[var(--frame-gutter)]">
            <ul class="m-0 flex list-none flex-wrap gap-x-1 p-0">
              <For each={NAV}>
                {(item) => (
                  <li>
                    <a
                      href={`${root()}${item.path}`}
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
        <Show when={ctx()}>
          {(c) => (
            <Show
              when={!props.provider || c().membership}
              fallback={<Refusal problem={{ status: 403, code: "not_provider_member", title: "" }} />}
            >
              {props.children}
            </Show>
          )}
        </Show>
      </main>
    </div>
  );
}

/** What a refused or failed read shows: never the refused data, only why. */
export function Refusal(props: { problem: ProblemBody }) {
  return (
    <Show
      when={props.problem.status !== 403}
      fallback={
        <div data-testid="refused">
          <ErrorState
            title={t("portal.refused.title")}
            text={t("portal.refused.text")}
            action={
              <a class="focus-ring rounded-sm text-link" href="/provider">
                {t("portal.pick.title")}
              </a>
            }
          />
        </div>
      }
    >
      <Show
        when={props.problem.status !== 404}
        fallback={<EmptyState title={t("portal.notFound.title")} text={t("portal.notFound.text")} />}
      >
        <ErrorState title={t("portal.error.title")} text={`${props.problem.title} (${props.problem.code})`} />
      </Show>
    </Show>
  );
}

/** Renders a read's data, or the refusal / error that replaced it (never both). */
export function WhenLoaded<T>(props: {
  value: Loaded<T> | undefined;
  children: (data: Accessor<T>) => JSX.Element;
}) {
  return (
    <Show when={props.value}>
      {(r) => (
        <Show
          when={r().ok ? (r() as { ok: true; data: T }).data : undefined}
          fallback={<Refusal problem={(r() as { ok: false; problem: ProblemBody }).problem} />}
        >
          {(d) => props.children(d as Accessor<T>)}
        </Show>
      )}
    </Show>
  );
}

/** The outcome of the last submission of a form: a status line, or the API's problem in words. */
export function FormResult(props: { result: ActionResult | undefined; pending?: boolean }) {
  return (
    <Show when={!props.pending && props.result}>
      {(r) => (
        <Show
          when={r().ok === false ? (r() as { ok: false; problem: ProblemBody }).problem : null}
          fallback={
            <p class="m-0 text-sm text-ok" role="status" data-testid="form-ok">
              {(r() as { ok: true; message: string }).message}
            </p>
          }
        >
          {(p) => (
            <div
              class="rounded-md border border-danger-fg bg-danger-bg p-3 text-sm text-danger-fg"
              role="alert"
              data-testid="form-error"
              data-code={p().code}
            >
              <p class="m-0 font-semibold">{p().detail ?? p().title}</p>
              <Show when={(p().errors?.length ?? 0) > 0}>
                <ul class="m-0 mt-1 ps-5">
                  <For each={p().errors}>{(e) => <li>{`${e.field}: ${e.message}`}</li>}</For>
                </ul>
              </Show>
              <Show when={(p().checks?.length ?? 0) > 0}>
                <ul class="m-0 mt-1 ps-5">
                  <For each={p().checks}>{(c) => <li>{c}</li>}</For>
                </ul>
              </Show>
            </div>
          )}
        </Show>
      )}
    </Show>
  );
}

const PUBLICATION_VARIANT: Record<string, BadgeVariant> = {
  published: "success",
  draft: "neutral",
  hidden: "warning",
  archived: "warning",
};
const MODERATION_VARIANT: Record<string, BadgeVariant> = {
  approved: "success",
  pending: "warning",
  changes_requested: "danger",
  hidden: "danger",
};
const SYNC_VARIANT: Record<string, BadgeVariant> = {
  active: "success",
  error: "danger",
  paused: "warning",
  suspended: "danger",
  closed: "neutral",
};

/** Publication and moderation chips (admin-spec §5.1). */
export function StateChips(props: { publication: string; moderation: string; sync?: string }) {
  return (
    <span class="inline-flex flex-wrap gap-1">
      <Badge variant={PUBLICATION_VARIANT[props.publication] ?? "neutral"}>{props.publication}</Badge>
      <Badge variant={MODERATION_VARIANT[props.moderation] ?? "neutral"}>
        {props.moderation.replace("_", " ")}
      </Badge>
      <Show when={props.sync}>
        {(s) => <Badge variant={SYNC_VARIANT[s()] ?? "info"}>{`Ever Now: ${s()}`}</Badge>}
      </Show>
    </span>
  );
}

const UNIT: Record<string, "operated_agent_hour" | "agent_hour" | "team_hour" | "hour"> = {
  "operated agent-hour": "operated_agent_hour",
  "agent-hour": "agent_hour",
  "team-hour": "team_hour",
};

/** A mirrored amount in the kit's shape (still `source: ever_now` + `read_at`; the kit refuses others). */
function mirrored(amount: ListedAmount | undefined, listing: ListingMirror) {
  return amount
    ? {
        amountMinor: amount.amount_minor,
        currency: amount.currency,
        unit: UNIT[amount.unit] ?? "hour",
        source: listing.source,
        readAt: listing.read_at,
      }
    : null;
}

/**
 * The read-only mirror of one profile's Ever Now listing: the price as Ever Now holds it, its read time,
 * the billing mode for teams, and **Edit in Ever Now** (the seller console). There is no input here.
 */
export function MirrorPanel(props: {
  provider: string;
  kind: Kind;
  slug: string;
  mirror: PriceMirrorView | null;
  listing: ListingView | null;
  memberNames?: Record<string, string>;
  canPull: boolean;
}) {
  const listing = () => props.listing?.listing ?? props.mirror?.listing;
  const consoleUrl = () => webUrl(props.listing?.console_url ?? props.mirror?.console_url);
  const profileUrl = () => webUrl(props.listing?.link?.profile_url);
  const pulling = useSubmission(pullListing);
  return (
    <div class="flex flex-col gap-3" data-testid="price-mirror" data-readonly="true">
      <p class="m-0 text-sm text-muted">{t("portal.price.readOnly")}</p>
      <Show
        when={listing()}
        fallback={
          <p class="m-0 text-sm" data-testid="price-none">
            {props.listing?.link ? t("portal.price.notRead") : t("portal.price.notListed")}
          </p>
        }
      >
        {(l) => (
          <div class="flex flex-col gap-2">
            <Show when={l().hourly ?? l().team_rate}>
              {(amount) => (
                <ListedPrice
                  price={mirrored(amount(), l())}
                  billingMode={l().billing_mode}
                  blockDiscounts={l().block_discounts.map((b) => ({
                    minHours: b.hours,
                    percentOff: b.discount_bps / 100,
                  }))}
                  profileUrl={profileUrl() ?? consoleUrl() ?? "https://now.ever.co"}
                />
              )}
            </Show>
            <Show when={!l().hourly && !l().team_rate && l().billing_mode}>
              {(mode) => <BillingModeBadge mode={mode() as "per_member" | "team_rate"} />}
            </Show>
            <Show when={l().member_rates.length > 0}>
              <ul class="m-0 flex list-none flex-col gap-1 p-0 text-sm" aria-label={t("portal.col.members")}>
                <For each={l().member_rates}>
                  {(m) => (
                    <li class="flex flex-wrap items-baseline gap-2">
                      <span>{props.memberNames?.[m.member_id] ?? m.member_id}</span>
                      <RateChip price={mirrored(m.amount, l())} />
                    </li>
                  )}
                </For>
              </ul>
            </Show>
            <Show when={l().trial_minutes}>
              {(minutes) => <p class="m-0 text-sm">{t("portal.price.trial", { minutes: minutes() })}</p>}
            </Show>
            <Show when={l().next_slot_at}>
              {(at) => <p class="m-0 text-sm">{t("portal.price.nextSlot", { at: at() })}</p>}
            </Show>
          </div>
        )}
      </Show>
      <div class="flex flex-wrap items-center gap-3">
        <Show
          when={consoleUrl()}
          fallback={<p class="m-0 text-sm text-muted">{t("portal.price.noEverNow")}</p>}
        >
          {(url) => (
            <a
              class="focus-ring rounded-sm text-link"
              href={url()}
              target="_blank"
              rel="noopener noreferrer"
              data-testid="edit-in-ever-now"
            >
              {t("portal.price.editInEverNow")}
              <span class="sr-only"> {t("portal.price.opensEverNow")}</span>
            </a>
          )}
        </Show>
        <Show when={!listing() && profileUrl()}>
          {(url) => (
            <a class="focus-ring rounded-sm text-link" href={url()} target="_blank" rel="noopener noreferrer">
              {t("portal.price.viewOnEverNow")}
            </a>
          )}
        </Show>
        <Show when={props.listing?.link && props.canPull}>
          <form action={pullListing} method="post">
            <input type="hidden" name="provider" value={props.provider} />
            <input type="hidden" name="kind" value={props.kind} />
            <input type="hidden" name="slug" value={props.slug} />
            <Button type="submit" variant="secondary" size="sm" disabled={pulling.pending}>
              {t("portal.price.pull")}
            </Button>
          </form>
        </Show>
      </div>
      <FormResult result={pulling.result} pending={pulling.pending} />
    </div>
  );
}

/** Publish / unpublish on the provider site feed and "List on Ever Now" (admin-spec §4A.2 Publication). */
export function PublicationPanel(props: {
  provider: string;
  kind: Kind;
  slug: string;
  publication: string;
  moderation: string;
  listing: ListingView | null;
  everNowEnabled: boolean;
  canPublish: boolean;
}) {
  const pub = useSubmission(publish);
  const unpub = useSubmission(unpublish);
  const list = useSubmission(listOnEverNow);
  const hidden = () => (
    <>
      <input type="hidden" name="provider" value={props.provider} />
      <input type="hidden" name="kind" value={props.kind} />
      <input type="hidden" name="slug" value={props.slug} />
    </>
  );
  return (
    <div class="flex flex-col gap-3">
      <p class="m-0 text-sm">
        <StateChips
          publication={props.publication}
          moderation={props.moderation}
          sync={props.listing?.link?.sync_state}
        />
      </p>
      <Show when={props.listing?.link?.last_error}>
        {(e) => <p class="m-0 text-sm text-danger-fg">{e()}</p>}
      </Show>
      <Show when={!props.canPublish}>
        <p class="m-0 text-sm text-muted">{t("portal.reasonScope", { scope: "provider.catalog.publish" })}</p>
      </Show>
      <div class="flex flex-wrap gap-2">
        <Show
          when={props.publication === "published"}
          fallback={
            <form action={publish} method="post">
              {hidden()}
              <Button type="submit" disabled={!props.canPublish || pub.pending}>
                {t("portal.pub.publish")}
              </Button>
            </form>
          }
        >
          <form action={unpublish} method="post">
            {hidden()}
            <Button type="submit" variant="secondary" disabled={!props.canPublish || unpub.pending}>
              {t("portal.pub.unpublish")}
            </Button>
          </form>
        </Show>
        <Show when={props.everNowEnabled}>
          <form action={listOnEverNow} method="post">
            {hidden()}
            <Button type="submit" variant="secondary" disabled={!props.canPublish || list.pending}>
              {t("portal.pub.listOnEverNow")}
            </Button>
          </form>
        </Show>
      </div>
      <Show when={props.everNowEnabled}>
        <p class="m-0 text-xs text-muted">{t("portal.pub.listLead")}</p>
      </Show>
      <FormResult result={pub.result} pending={pub.pending} />
      <FormResult result={unpub.result} pending={unpub.pending} />
      <FormResult result={list.result} pending={list.pending} />
    </div>
  );
}

/** A titled card section of an editor page. */
export function Panel(props: { title: string; id?: string; children: JSX.Element; testid?: string }) {
  return (
    <Card class="flex flex-col gap-4" id={props.id} data-testid={props.testid}>
      <h2 class="m-0 text-lg font-semibold">{props.title}</h2>
      {props.children}
    </Card>
  );
}

/** "Saved." banner after a redirect with `?created=1`. */
export function CreatedNotice(props: { show: boolean }) {
  return (
    <Show when={props.show}>
      <p class="m-0 rounded-md bg-surface-2 p-3 text-sm" role="status">
        {t("portal.created")}
      </p>
    </Show>
  );
}
