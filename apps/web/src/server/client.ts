// SPDX-License-Identifier: Apache-2.0
// The customer area's server side (`/activate/<token>`, `/engagements`): every read and write goes through the
// Ever Ops API with the person's session as a bearer token, so the API's tenant scope and row-level security
// decide what a person sees — the app never widens it (customer-app-spec §6; provider-front-handoff-spec).
// Nothing here reads or sends a price: the hours come from the API, and buying is a link to Ever Now.
import type {
  Activated,
  ActivationPreview,
  EngagementView,
  HoursBalanceView,
  Me,
  OffboardingView,
  Page,
  ProblemBody,
  PublicTeam,
} from "@ever-ops/api-client";
import { action, query, redirect } from "@solidjs/router";
import { getRequestEvent } from "solid-js/web";
import { apiBase, sessionFromCookie } from "./session";

export type Loaded<T> = { ok: true; data: T } | { ok: false; problem: ProblemBody };
export type ActionResult = { ok: true; message: string } | { ok: false; problem: ProblemBody };

const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;
/** An activation token as the API mints it (`ops_act_` + base64url); anything else is not sent anywhere. */
const TOKEN = /^ops_act_[A-Za-z0-9_-]{20,120}$/;
const SLUG = /^[a-z0-9][a-z0-9-]{0,62}$/;

/** A UUID path segment, or a value no API route matches (a hidden field never points a call elsewhere). */
const id = (value: string): string => (UUID.test(value) ? value : "-");

function session(): { token: string | null; forwarded?: string } {
  const request = getRequestEvent()?.request;
  return {
    token: sessionFromCookie(request?.headers.get("cookie")),
    forwarded: request?.headers.get("x-forwarded-for") ?? undefined,
  };
}

/** The page being rendered (or, inside a server function, the page that called it): where a sign-in returns. */
function herePath(fallback: string): string {
  const request = getRequestEvent()?.request;
  if (!request) return fallback;
  const url = new URL(request.url);
  if (!url.pathname.startsWith("/_server")) return url.pathname + url.search;
  try {
    const referer = new URL(request.headers.get("referer") ?? fallback, url);
    return referer.pathname + referer.search;
  } catch {
    return fallback;
  }
}

/** The sign-in page, returning to `path` afterwards. */
const signInAt = (path: string): string => `/?next=${encodeURIComponent(path)}`;

/**
 * One API call. `auth: "required"` sends a signed-out visitor to the sign-in page (and back); `"optional"`
 * calls with the session when there is one.
 */
async function call<T>(
  method: string,
  path: string,
  opts: { body?: unknown; auth?: "required" | "optional" | "none" } = {},
): Promise<Loaded<T>> {
  const { token, forwarded } = session();
  const auth = opts.auth ?? "required";
  if (auth === "required" && !token) throw redirect(signInAt(herePath("/engagements")));
  const headers: Record<string, string> = { accept: "application/json" };
  if (token && auth !== "none") headers.authorization = `Bearer ${token}`;
  if (forwarded) headers["x-forwarded-for"] = forwarded;
  if (opts.body !== undefined) headers["content-type"] = "application/json";
  if (method !== "GET") headers["idempotency-key"] = `app-${crypto.randomUUID()}`;
  const res = await fetch(`${apiBase()}${path}`, {
    method,
    headers,
    body: opts.body === undefined ? undefined : JSON.stringify(opts.body),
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
  if (res.status === 401 && auth === "required") throw redirect(signInAt(herePath("/engagements")));
  return { ok: false, problem };
}

// ── who is signed in ─────────────────────────────────────────────────────────────────────────────

/** The signed-in person, or `null` for a visitor (never a redirect: public pages ask too). */
export const getVisitor = query(async (): Promise<Me | null> => {
  "use server";
  if (!session().token) return null;
  const r = await call<Me>("GET", "/v1/me", { auth: "optional" });
  return r.ok ? r.data : null;
}, "visitor");

// ── the activation door ──────────────────────────────────────────────────────────────────────────

export interface ActivationPage {
  /** The token of this page's link, when it has the shape of one. */
  token: string | null;
  preview: Loaded<ActivationPreview>;
  visitor: { email: string } | null;
}

const INVALID_LINK: ProblemBody = {
  status: 404,
  code: "handoff_invalid",
  title: "This activation link is not valid",
};
const INVALID: Loaded<ActivationPreview> = { ok: false, problem: INVALID_LINK };

/** What an activation link is for (public), and who — if anybody — is signed in. */
export const getActivation = query(async (token: string): Promise<ActivationPage> => {
  "use server";
  if (!TOKEN.test(token)) return { token: null, preview: INVALID, visitor: null };
  const [preview, me] = await Promise.all([
    call<ActivationPreview>("GET", `/v1/activate/${token}`, { auth: "none" }),
    session().token ? call<Me>("GET", "/v1/me", { auth: "optional" }) : Promise.resolve(null),
  ]);
  return { token, preview, visitor: me?.ok ? { email: me.data.user.email } : null };
}, "activation");

/** Redeems the link for the signed-in person and lands on the engagement. */
export const redeemActivation = action(async (form: FormData): Promise<ActionResult> => {
  "use server";
  const token = String(form.get("token") ?? "");
  if (!TOKEN.test(token)) return { ok: false, problem: INVALID_LINK };
  const r = await call<Activated>("POST", `/v1/activate/${token}/redeem`);
  if (!r.ok) return { ok: false, problem: r.problem };
  // the API names the landing; only an engagement page of this app is followed
  const next = r.data.next;
  throw redirect(/^\/engagements\/[0-9a-f-]{36}\/overview$/i.test(next) ? next : "/engagements");
}, "activation-redeem");

// ── engagements ──────────────────────────────────────────────────────────────────────────────────

export interface EngagementRow {
  org: { id: string; name: string };
  engagement: EngagementView;
}

/** Every engagement of every organization the person belongs to, newest first. */
export const getEngagements = query(async (): Promise<Loaded<{ me: Me; rows: EngagementRow[] }>> => {
  "use server";
  const me = await call<Me>("GET", "/v1/me");
  if (!me.ok) return me;
  const lists = await Promise.all(
    me.data.orgs.map(async (org) => ({
      org,
      list: await call<Page<EngagementView>>("GET", `/v1/client/orgs/${id(org.id)}/engagements`),
    })),
  );
  const failed = lists.find((l) => !l.list.ok);
  if (failed && !failed.list.ok) return { ok: false, problem: failed.list.problem };
  const rows = lists.flatMap((l) =>
    l.list.ok
      ? l.list.data.items.map((engagement) => ({ org: { id: l.org.id, name: l.org.name }, engagement }))
      : [],
  );
  rows.sort((a, b) => b.engagement.created_at.localeCompare(a.engagement.created_at));
  return { ok: true, data: { me: me.data, rows } };
}, "engagements");

export interface EngagementOverview {
  me: Me;
  engagement: EngagementView;
  balance: HoursBalanceView | null;
  /** Approvals waiting for the customer on this engagement (`null` when the count could not be read). */
  approvalsWaiting: number | null;
  /** The team's public card (who is on it), when the team is published. */
  team: PublicTeam | null;
  /** How the engagement is being closed, once it has ended (`null` before, or when it could not be read). */
  offboarding: OffboardingView | null;
}

/**
 * One engagement's overview. An engagement outside the person's organizations answers the API's `404`: the page
 * then says so without naming anything of it (rule 5); the signed-in e-mail comes along for that page.
 */
export const getEngagement = query(
  async (engagementId: string): Promise<Loaded<EngagementOverview> & { email?: string }> => {
    "use server";
    const me = await call<Me>("GET", "/v1/me");
    if (!me.ok) return me;
    const email = me.data.user.email;
    if (!UUID.test(engagementId)) {
      return { ok: false, problem: { status: 404, code: "not_found", title: "Not found" }, email };
    }
    const e = await call<EngagementView>("GET", `/v1/client/engagements/${engagementId}`);
    if (!e.ok) return { ...e, email };
    const org = me.data.orgs.find((o) => o.slug === e.data.customer.slug);
    const teamSlug = e.data.team?.slug;
    const [balance, approvals, team, offboarding] = await Promise.all([
      call<HoursBalanceView>("GET", `/v1/client/engagements/${engagementId}/balance`),
      org
        ? call<Page<unknown>>(
            "GET",
            `/v1/client/orgs/${id(org.id)}/approvals?state=pending&approver=buyer&engagement=${engagementId}`,
          )
        : Promise.resolve(null),
      teamSlug && SLUG.test(teamSlug)
        ? call<PublicTeam>("GET", `/v1/public/teams/${teamSlug}`, { auth: "none" })
        : Promise.resolve(null),
      e.data.ended_at
        ? call<OffboardingView>("GET", `/v1/client/engagements/${engagementId}/offboarding`)
        : Promise.resolve(null),
    ]);
    return {
      ok: true,
      data: {
        me: me.data,
        engagement: e.data,
        balance: balance.ok ? balance.data : null,
        approvalsWaiting: approvals?.ok ? approvals.data.items.length : null,
        team: team?.ok ? team.data : null,
        offboarding: offboarding?.ok ? offboarding.data : null,
      },
    };
  },
  "engagement",
);

/** `/engagements/:id` is the overview (a 303, so one link shape works for every front). */
export const toOverview = query(async (engagementId: string): Promise<never> => {
  "use server";
  throw redirect(UUID.test(engagementId) ? `/engagements/${engagementId}/overview` : "/engagements", 303);
}, "engagement-root");

async function instanceCommand(
  form: FormData,
  step: "pause" | "resume",
  message: string,
): Promise<ActionResult> {
  const r = await call<unknown>(
    "POST",
    `/v1/client/instances/${id(String(form.get("instance") ?? ""))}/${step}`,
    {
      body: {},
    },
  );
  return r.ok ? { ok: true, message } : { ok: false, problem: r.problem };
}

/** Pauses one agent instance (no hours are used while it is paused). */
export const pauseInstance = action(async (form: FormData): Promise<ActionResult> => {
  "use server";
  return instanceCommand(form, "pause", "paused");
}, "instance-pause");

/** Resumes an instance the customer paused. */
export const resumeInstance = action(async (form: FormData): Promise<ActionResult> => {
  "use server";
  return instanceCommand(form, "resume", "resumed");
}, "instance-resume");
