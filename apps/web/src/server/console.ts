// SPDX-License-Identifier: Apache-2.0
// The operator console's server side (`/console`, operator-console-spec §4): the provider's
// queue of what needs a person — new purchases, buyers who have not activated, approvals, stuck agents — read
// and decided through the Ever Ops API with the operator's session, so the API's provider scope, roles and
// second factor decide (provider isolation, T10). A missing second factor goes to the portal's factor page and
// comes back here.
import type { ProblemBody, ProviderMe, QueueItemView } from "@ever-ops/api-client";
import { action, query, redirect } from "@solidjs/router";
import { getRequestEvent } from "solid-js/web";
import { apiBase, sessionFromCookie } from "./session";

export type Loaded<T> = { ok: true; data: T } | { ok: false; problem: ProblemBody };
export type ActionResult = { ok: true; message: string } | { ok: false; problem: ProblemBody };

const FACTOR_CODES = new Set(["factor_not_enrolled", "factor_not_presented", "factor_stale"]);
const SLUG = /^[a-z0-9][a-z0-9-]{0,62}$/;
const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;
/** A path segment, or a value no API route matches. */
const slug = (value: string): string => (SLUG.test(value) ? value : "-");
const uuid = (value: string): string => (UUID.test(value) ? value : "-");

async function api<T>(method: string, path: string, body?: unknown): Promise<Loaded<T>> {
  const request = getRequestEvent()?.request;
  const session = sessionFromCookie(request?.headers.get("cookie"));
  if (!session) throw redirect(`/?next=${encodeURIComponent("/console")}`);
  const headers: Record<string, string> = { accept: "application/json", authorization: `Bearer ${session}` };
  const forwarded = request?.headers.get("x-forwarded-for");
  if (forwarded) headers["x-forwarded-for"] = forwarded;
  if (body !== undefined) headers["content-type"] = "application/json";
  if (method !== "GET") headers["idempotency-key"] = `console-${crypto.randomUUID()}`;
  const res = await fetch(`${apiBase()}${path}`, {
    method,
    headers,
    body: body === undefined ? undefined : JSON.stringify(body),
  });
  const text = await res.text();
  let json: unknown = null;
  try {
    json = text ? JSON.parse(text) : null;
  } catch {
    json = null;
  }
  if (res.ok) return { ok: true, data: json as T };
  const p = (json ?? {}) as Partial<ProblemBody>;
  const problem: ProblemBody = {
    ...p,
    status: res.status,
    code: typeof p.code === "string" ? p.code : "unknown",
    title: typeof p.title === "string" ? p.title : res.statusText,
  };
  if (res.status === 401) throw redirect(`/?next=${encodeURIComponent("/console")}`);
  if (res.status === 403 && FACTOR_CODES.has(problem.code)) {
    throw redirect(`/provider/2fa?next=${encodeURIComponent("/console")}`);
  }
  return { ok: false, problem };
}

export interface ConsolePage {
  providers: { slug: string; name: string }[];
  /** The provider whose queue is shown (`null` when the person belongs to none). */
  provider: { slug: string; name: string } | null;
  queue: Loaded<QueueItemView[]> | null;
}

/** The person's providers and the queue of the chosen one (the only one, or `?provider=`). */
export const getConsole = query(async (wanted?: string): Promise<ConsolePage> => {
  "use server";
  const me = await api<ProviderMe>("GET", "/v1/provider/me");
  // a failing read is an error page, never "you belong to no provider"
  if (!me.ok) throw new Error(`provider memberships: ${me.problem.status} ${me.problem.code}`);
  const providers = me.data.providers.map((p) => ({ slug: p.slug, name: p.name }));
  const provider = providers.find((p) => p.slug === wanted) ?? (providers.length === 1 ? providers[0] : null);
  if (!provider) return { providers, provider: null, queue: null };
  const queue = await api<{ items: QueueItemView[] }>(
    "GET",
    `/v1/provider/${slug(provider.slug)}/console/queue`,
  );
  return {
    providers,
    provider,
    queue: queue.ok ? { ok: true, data: queue.data.items } : queue,
  };
}, "console");

function target(form: FormData): string {
  return `/v1/provider/${slug(String(form.get("provider") ?? ""))}/console/queue/${uuid(String(form.get("item") ?? ""))}`;
}

function done(r: Loaded<unknown>, message: string): ActionResult {
  return r.ok ? { ok: true, message } : { ok: false, problem: r.problem };
}

/** Claims an item for the operator (ten minutes; a colleague's live claim refuses). */
export const claimItem = action(async (form: FormData): Promise<ActionResult> => {
  "use server";
  return done(await api("POST", `${target(form)}/claim`), "claimed");
}, "console-claim");

/** Approves the item's approval (the operator gate passes). */
export const approveItem = action(async (form: FormData): Promise<ActionResult> => {
  "use server";
  return done(await api("POST", `${target(form)}/approve`, {}), "approved");
}, "console-approve");

/** Rejects the item's approval with the reason the agent reads. */
export const rejectItem = action(async (form: FormData): Promise<ActionResult> => {
  "use server";
  const reason = String(form.get("reason") ?? "").trim();
  return done(await api("POST", `${target(form)}/reject`, { reason }), "rejected");
}, "console-reject");
