// SPDX-License-Identifier: Apache-2.0
// The provider portal's server side (admin-spec §4A, `ops-app.ever.co/provider/*`): every read and write goes
// through the Ever Ops API with the person's session as a bearer token, so the API's provider scope and
// row-level security decide what a person sees — the portal never widens it (provider isolation, T10).
// No function here sends a price: prices are entered in Ever Now's seller console and only mirrored
// back read-only (Ever Ops has no commerce); the API refuses a price in any body (`422`).
import type {
  AgentDef,
  Checklist,
  Composition,
  Enrolment,
  ListingView,
  MyProvider,
  OperatorView,
  Page,
  PersonDef,
  PriceMirrorView,
  ProblemBody,
  ProfileLink,
  ProviderMe,
  ProviderProfile,
  ReleaseDef,
  TeamDef,
} from "@ever-ops/api-client";
import { action, query, redirect } from "@solidjs/router";
import { getRequestEvent } from "solid-js/web";
import { apiBase, sessionFromCookie } from "./session";

export type Loaded<T> = { ok: true; data: T } | { ok: false; problem: ProblemBody };
export type ActionResult = { ok: true; message: string } | { ok: false; problem: ProblemBody };
export type Kind = "agents" | "humans" | "teams";

const FACTOR_CODES = new Set(["factor_not_enrolled", "factor_not_presented", "factor_stale"]);
const SLUG = /^[a-z0-9][a-z0-9-]{0,62}$/;
/**
 * A path segment from a slug (provider, profile, person, agent). Anything that is not a slug — `..`,
 * `%2e%2e`, a slash — becomes a value no API route matches, so a hidden field can never point a call at
 * another API path; the API then answers as for an unknown slug.
 */
const enc = (value: string): string => (SLUG.test(value) ? value : "-");

/** The page to come back to after the second factor (same-origin portal paths only). */
function nextPath(): string {
  const request = getRequestEvent()?.request;
  if (!request) return "/provider";
  const url = new URL(request.url);
  let path = url.pathname + url.search;
  if (url.pathname.startsWith("/_server")) {
    try {
      const referer = new URL(request.headers.get("referer") ?? "/provider", url);
      path = referer.pathname + referer.search;
    } catch {
      path = "/provider";
    }
  }
  return path.startsWith("/provider") && !path.startsWith("/provider/2fa") ? path : "/provider";
}

/** One API call as the signed-in person. Signed out → `/`; a missing second factor → `/provider/2fa`. */
async function api<T>(
  method: string,
  path: string,
  body?: unknown,
  headers: Record<string, string> = {},
): Promise<Loaded<T>> {
  const request = getRequestEvent()?.request;
  const session = sessionFromCookie(request?.headers.get("cookie"));
  if (!session) throw redirect("/");
  const h: Record<string, string> = {
    accept: "application/json",
    authorization: `Bearer ${session}`,
    ...headers,
  };
  const forwarded = request?.headers.get("x-forwarded-for");
  if (forwarded) h["x-forwarded-for"] = forwarded;
  if (body !== undefined) h["content-type"] = "application/json";
  if (method !== "GET") h["idempotency-key"] ??= `portal-${crypto.randomUUID()}`;
  const res = await fetch(`${apiBase()}${path}`, {
    method,
    headers: h,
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
  if (res.status === 401) throw redirect("/");
  if (res.status === 403 && FACTOR_CODES.has(problem.code)) {
    throw redirect(`/provider/2fa?next=${enc(nextPath())}`);
  }
  return { ok: false, problem };
}

const items = <T>(r: Loaded<Page<T>>): T[] => (r.ok ? r.data.items : []);

/** The instance's public facts (`/v1/meta`: flags such as `ever_now.seller_workspace`). */
async function instanceMeta(): Promise<{ flags?: Record<string, boolean> }> {
  const res = await fetch(`${apiBase()}/v1/meta`);
  if (!res.ok) throw new Error(`/v1/meta: ${res.status}`);
  return (await res.json()) as { flags?: Record<string, boolean> };
}

// ── form helpers ──────────────────────────────────────────────────────────────────────────────────

function text(form: FormData, name: string): string | undefined {
  const v = form.get(name);
  return typeof v === "string" ? v.trim() : undefined;
}
function required(form: FormData, name: string): string {
  return text(form, name) ?? "";
}
function optional(form: FormData, name: string): string | undefined {
  const v = text(form, name);
  return v === undefined || v === "" ? undefined : v;
}
function checked(form: FormData, name: string): boolean {
  return form.get(name) !== null;
}
function lines(form: FormData, name: string): string[] {
  return (text(form, name) ?? "")
    .split(/\r?\n/)
    .map((l) => l.trim())
    .filter(Boolean);
}
function list(form: FormData, name: string): string[] {
  return (text(form, name) ?? "")
    .split(",")
    .map((l) => l.trim())
    .filter(Boolean);
}
/** A whole number field: `undefined` when empty, `NaN` when not a whole number (see `numbers`). */
function int(form: FormData, name: string): number | undefined {
  const v = optional(form, name);
  if (v === undefined) return undefined;
  const n = Number(v);
  return Number.isInteger(n) ? n : Number.NaN;
}
function kindOf(form: FormData): Kind {
  const k = required(form, "kind");
  return k === "humans" || k === "teams" ? k : "agents";
}
/** The `{provider}` path of the profile a form edits (a hidden field; the API decides who may use it). */
function base(form: FormData): string {
  return `/v1/provider/${enc(required(form, "provider"))}`;
}
/** A refusal naming the number fields that hold something other than a whole number, else `null`. */
function numbers(values: Record<string, number | undefined>): ActionResult | null {
  const bad = Object.entries(values).filter(([, v]) => v !== undefined && !Number.isInteger(v));
  if (bad.length === 0) return null;
  return {
    ok: false,
    problem: {
      status: 422,
      code: "validation",
      title: "A number field holds something other than a whole number",
      errors: bad.map(([field]) => ({ field, code: "not_a_number", message: "enter a whole number" })),
    },
  };
}
function done(r: Loaded<unknown>, message: string): ActionResult {
  return r.ok ? { ok: true, message } : { ok: false, problem: r.problem };
}

// ── reads ─────────────────────────────────────────────────────────────────────────────────────────

export interface PortalContext {
  me: ProviderMe;
  membership: MyProvider | null;
  flags: Record<string, boolean>;
}

/** The person's memberships, the current one and the instance's flags (the shell of every page). */
export const getPortal = query(async (provider?: string): Promise<PortalContext> => {
  "use server";
  const [me, meta] = await Promise.all([api<ProviderMe>("GET", "/v1/provider/me"), instanceMeta()]);
  // a failing read is an error page, never "you belong to no provider"
  if (!me.ok) throw new Error(`provider memberships: ${me.problem.status} ${me.problem.code}`);
  const data = me.data;
  return {
    me: data,
    membership: provider ? (data.providers.find((p) => p.slug === provider) ?? null) : null,
    flags: meta.flags ?? {},
  };
}, "portal");

export interface Desk {
  profile: ProviderProfile;
  checklist: Checklist | null;
  agents: AgentDef[];
  humans: PersonDef[];
  teams: TeamDef[];
  links: ProfileLink[];
}

export const getDesk = query(async (provider: string): Promise<Loaded<Desk>> => {
  "use server";
  const p = `/v1/provider/${enc(provider)}`;
  const profile = await api<ProviderProfile>("GET", `${p}/profile`);
  if (!profile.ok) return profile;
  const [checklist, agents, humans, teams, links] = await Promise.all([
    api<Checklist>("GET", `${p}/onboarding`),
    api<Page<AgentDef>>("GET", `${p}/catalog/agents`),
    api<Page<PersonDef>>("GET", `${p}/catalog/humans`),
    api<Page<TeamDef>>("GET", `${p}/catalog/teams`),
    api<Page<ProfileLink>>("GET", `${p}/catalog/ever-now-links`),
  ]);
  return {
    ok: true,
    data: {
      profile: profile.data,
      checklist: checklist.ok ? checklist.data : null,
      agents: items(agents),
      humans: items(humans),
      teams: items(teams),
      links: items(links),
    },
  };
}, "desk");

export const getAgents = query(async (provider: string): Promise<Loaded<AgentDef[]>> => {
  "use server";
  const r = await api<Page<AgentDef>>("GET", `/v1/provider/${enc(provider)}/catalog/agents`);
  return r.ok ? { ok: true, data: r.data.items } : r;
}, "agents");

export const getHumans = query(async (provider: string): Promise<Loaded<PersonDef[]>> => {
  "use server";
  const r = await api<Page<PersonDef>>("GET", `/v1/provider/${enc(provider)}/catalog/humans`);
  return r.ok ? { ok: true, data: r.data.items } : r;
}, "humans");

export const getTeams = query(async (provider: string): Promise<Loaded<TeamDef[]>> => {
  "use server";
  const r = await api<Page<TeamDef>>("GET", `/v1/provider/${enc(provider)}/catalog/teams`);
  return r.ok ? { ok: true, data: r.data.items } : r;
}, "teams");

async function listingOf(provider: string, kind: Kind, slug: string, enabled: boolean) {
  if (!enabled) return null;
  const r = await api<ListingView>(
    "GET",
    `/v1/provider/${enc(provider)}/ever-now/listings/${kind}/${enc(slug)}`,
  );
  return r.ok ? r.data : null;
}

async function everNowEnabled(): Promise<boolean> {
  return (await instanceMeta()).flags?.["ever_now.seller_workspace"] === true;
}

export interface AgentPage {
  agent: AgentDef;
  releases: ReleaseDef[];
  mirror: PriceMirrorView | null;
  listing: ListingView | null;
  operators: OperatorView[];
}

export const getAgent = query(async (provider: string, slug: string): Promise<Loaded<AgentPage>> => {
  "use server";
  const p = `/v1/provider/${enc(provider)}`;
  const agent = await api<AgentDef>("GET", `${p}/catalog/agents/${enc(slug)}`);
  if (!agent.ok) return agent;
  const [releases, mirror, listing, operators] = await Promise.all([
    api<Page<ReleaseDef>>("GET", `${p}/catalog/agents/${enc(slug)}/releases`),
    api<PriceMirrorView>("GET", `${p}/catalog/agents/${enc(slug)}/price-mirror`),
    listingOf(provider, "agents", slug, await everNowEnabled()),
    api<Page<OperatorView>>("GET", `${p}/operators`),
  ]);
  return {
    ok: true,
    data: {
      agent: agent.data,
      releases: items(releases),
      mirror: mirror.ok ? mirror.data : null,
      listing,
      operators: items(operators),
    },
  };
}, "agent");

export interface HumanPage {
  person: PersonDef;
  mirror: PriceMirrorView | null;
  listing: ListingView | null;
}

export const getHuman = query(async (provider: string, slug: string): Promise<Loaded<HumanPage>> => {
  "use server";
  const p = `/v1/provider/${enc(provider)}`;
  const person = await api<PersonDef>("GET", `${p}/catalog/humans/${enc(slug)}`);
  if (!person.ok) return person;
  const [mirror, listing] = await Promise.all([
    api<PriceMirrorView>("GET", `${p}/catalog/humans/${enc(slug)}/price-mirror`),
    listingOf(provider, "humans", slug, await everNowEnabled()),
  ]);
  return { ok: true, data: { person: person.data, mirror: mirror.ok ? mirror.data : null, listing } };
}, "human");

export interface TeamPage {
  team: TeamDef;
  check: Composition | null;
  mirror: PriceMirrorView | null;
  listing: ListingView | null;
  humans: PersonDef[];
  agents: AgentDef[];
  operators: OperatorView[];
}

export const getTeam = query(async (provider: string, slug: string): Promise<Loaded<TeamPage>> => {
  "use server";
  const p = `/v1/provider/${enc(provider)}`;
  const team = await api<TeamDef>("GET", `${p}/catalog/teams/${enc(slug)}`);
  if (!team.ok) return team;
  const [check, mirror, listing, humans, agents, operators] = await Promise.all([
    api<Composition>("GET", `${p}/catalog/teams/${enc(slug)}/check`),
    api<PriceMirrorView>("GET", `${p}/catalog/teams/${enc(slug)}/price-mirror`),
    listingOf(provider, "teams", slug, await everNowEnabled()),
    api<Page<PersonDef>>("GET", `${p}/catalog/humans`),
    api<Page<AgentDef>>("GET", `${p}/catalog/agents`),
    api<Page<OperatorView>>("GET", `${p}/operators`),
  ]);
  return {
    ok: true,
    data: {
      team: team.data,
      check: check.ok ? check.data : null,
      mirror: mirror.ok ? mirror.data : null,
      listing,
      humans: items(humans),
      agents: items(agents),
      operators: items(operators),
    },
  };
}, "team");

export interface PriceRow {
  kind: Kind;
  slug: string;
  name: string;
  billingMode?: string;
  mirror: PriceMirrorView | null;
  link: ProfileLink | null;
}

/** Every profile's mirrored Ever Now listing (read-only; admin-spec §4A.2 `/catalog/prices`). */
export const getPrices = query(async (provider: string): Promise<Loaded<PriceRow[]>> => {
  "use server";
  const p = `/v1/provider/${enc(provider)}`;
  const agents = await api<Page<AgentDef>>("GET", `${p}/catalog/agents`);
  if (!agents.ok) return agents;
  const [humans, teams, links] = await Promise.all([
    api<Page<PersonDef>>("GET", `${p}/catalog/humans`),
    api<Page<TeamDef>>("GET", `${p}/catalog/teams`),
    api<Page<ProfileLink>>("GET", `${p}/catalog/ever-now-links`),
  ]);
  const subjects: { kind: Kind; slug: string; name: string; billingMode?: string; subject: string }[] = [
    ...agents.data.items.map((a) => ({
      kind: "agents" as const,
      slug: a.slug,
      name: a.name,
      subject: "agent",
    })),
    ...items(humans).map((h) => ({
      kind: "humans" as const,
      slug: h.slug,
      name: h.display_name,
      subject: "person",
    })),
    ...items(teams).map((t) => ({
      kind: "teams" as const,
      slug: t.slug,
      name: t.name,
      billingMode: t.billing_mode,
      subject: "team",
    })),
  ];
  const mirrors = await Promise.all(
    subjects.map((s) => api<PriceMirrorView>("GET", `${p}/catalog/${s.kind}/${enc(s.slug)}/price-mirror`)),
  );
  const linkList = items(links);
  return {
    ok: true,
    data: subjects.map((s, i) => {
      const m = mirrors[i];
      return {
        kind: s.kind,
        slug: s.slug,
        name: s.name,
        billingMode: s.billingMode,
        mirror: m?.ok ? m.data : null,
        link: linkList.find((l) => l.subject_kind === s.subject && l.subject_slug === s.slug) ?? null,
      };
    }),
  };
}, "prices");

export interface ReleasesPage {
  releases: ReleaseDef[];
  agents: AgentDef[];
}

export const getReleases = query(async (provider: string): Promise<Loaded<ReleasesPage>> => {
  "use server";
  const p = `/v1/provider/${enc(provider)}`;
  const releases = await api<Page<ReleaseDef>>("GET", `${p}/releases`);
  if (!releases.ok) return releases;
  const agents = await api<Page<AgentDef>>("GET", `${p}/catalog/agents`);
  return { ok: true, data: { releases: releases.data.items, agents: items(agents) } };
}, "releases");

export interface OperatorsPage {
  operators: OperatorView[];
  agents: AgentDef[];
  humans: PersonDef[];
}

export const getOperators = query(async (provider: string): Promise<Loaded<OperatorsPage>> => {
  "use server";
  const p = `/v1/provider/${enc(provider)}`;
  const operators = await api<Page<OperatorView>>("GET", `${p}/operators`);
  if (!operators.ok) return operators;
  const [agents, humans] = await Promise.all([
    api<Page<AgentDef>>("GET", `${p}/catalog/agents`),
    api<Page<PersonDef>>("GET", `${p}/catalog/humans`),
  ]);
  return {
    ok: true,
    data: { operators: operators.data.items, agents: items(agents), humans: items(humans) },
  };
}, "operators");

// ── writes (operational facts only; no price field exists in any body) ───────────────────────────

export const saveAgent = action(async (form: FormData): Promise<ActionResult> => {
  "use server";
  const goodAt = [1, 2, 3].map((i) => required(form, `good_at_${i}`));
  const body = {
    name: required(form, "name"),
    title: required(form, "title"),
    tier: required(form, "tier"),
    repo_full_name: required(form, "repo_full_name"),
    tech_list: required(form, "tech_list"),
    bio: required(form, "bio"),
    card_blurb: required(form, "card_blurb"),
    good_at: goodAt.every((g) => g === "") ? undefined : goodAt,
    skills: list(form, "skills"),
    experience_summary: required(form, "experience_summary"),
    max_instances: int(form, "max_instances"),
    featured: checked(form, "featured"),
    listed: checked(form, "listed"),
  };
  const invalid = numbers({ max_instances: body.max_instances });
  if (invalid) return invalid;
  const r = await api("PATCH", `${base(form)}/catalog/agents/${enc(required(form, "slug"))}`, body, {
    "if-match": required(form, "rev"),
  });
  return done(r, "Saved.");
}, "save-agent");

export const setAgentMode = action(async (form: FormData): Promise<ActionResult> => {
  "use server";
  const managed = required(form, "mode") !== "automated";
  const body = managed
    ? { managed: true, default_operator: optional(form, "default_operator") }
    : { managed: false, accept_responsibility: checked(form, "accept_responsibility") };
  const r = await api("POST", `${base(form)}/catalog/agents/${enc(required(form, "slug"))}/managed`, body);
  return done(r, managed ? "The agent is Operated." : "The agent is Automated.");
}, "agent-mode");

export const saveHuman = action(async (form: FormData): Promise<ActionResult> => {
  "use server";
  const body = {
    first_name: required(form, "first_name"),
    last_name: required(form, "last_name"),
    display_name: required(form, "display_name"),
    title: required(form, "title"),
    bio: required(form, "bio"),
    country: optional(form, "country"),
    upwork_url: optional(form, "upwork_url"),
    ever_now_url: optional(form, "ever_now_url"),
    sold_alone_in_ops: checked(form, "sold_alone_in_ops"),
  };
  const r = await api("PATCH", `${base(form)}/catalog/humans/${enc(required(form, "slug"))}`, body, {
    "if-match": required(form, "rev"),
  });
  return done(r, "Saved.");
}, "save-human");

export const saveTeam = action(async (form: FormData): Promise<ActionResult> => {
  "use server";
  const body = {
    name: required(form, "name"),
    tagline: required(form, "tagline"),
    description: required(form, "description"),
    what_we_do: lines(form, "what_we_do"),
    concurrency: int(form, "concurrency"),
    lead: optional(form, "lead"),
    featured: checked(form, "featured"),
    listed: checked(form, "listed"),
  };
  const invalid = numbers({ concurrency: body.concurrency });
  if (invalid) return invalid;
  const r = await api("PATCH", `${base(form)}/catalog/teams/${enc(required(form, "slug"))}`, body, {
    "if-match": required(form, "rev"),
  });
  return done(r, "Saved.");
}, "save-team");

/**
 * The member list editor: every current row (`m.<i>.*`, dropped with `m.<i>.remove`) plus one new row
 * (`add.*`). The API checks the composition rules (same provider, operator certified for an operated
 * agent, the provider's acceptance for an automated one); a member rate does not exist here.
 */
export const saveTeamMembers = action(async (form: FormData): Promise<ActionResult> => {
  "use server";
  const count = Math.min(int(form, "count") ?? 0, 200);
  const members: Record<string, unknown>[] = [];
  const counts: Record<string, number | undefined> = {};
  const row = (prefix: string) => {
    // The new row names its member as `<kind>:<slug>[:<mode>]` in one choice. An agent seat's mode is
    // the agent's own (set on the agent), never chosen here.
    const [pickedKind, pickedRef, pickedMode] = (optional(form, `${prefix}.member`) ?? "").split(":");
    const picked = Boolean(pickedKind && pickedRef);
    const kind = picked ? pickedKind : required(form, `${prefix}.kind`);
    const ref = picked ? pickedRef : required(form, `${prefix}.ref`);
    if (!ref || (kind !== "human" && kind !== "agent")) return;
    const managed = (picked ? pickedMode : required(form, `${prefix}.mode`)) !== "automated";
    const instances = kind === "agent" ? (int(form, `${prefix}.instances`) ?? 1) : undefined;
    counts[`${ref}.instances`] = instances;
    members.push({
      member_kind: kind,
      ref,
      role: required(form, `${prefix}.role`) || "engineer",
      instances,
      operator: kind === "agent" && managed ? optional(form, `${prefix}.operator`) : undefined,
      accept_responsibility:
        kind === "agent" && !managed ? checked(form, `${prefix}.accept_responsibility`) : undefined,
      team_only: checked(form, `${prefix}.team_only`),
    });
  };
  for (let i = 0; i < count; i++) if (!checked(form, `m.${i}.remove`)) row(`m.${i}`);
  row("add");
  const invalid = numbers(counts);
  if (invalid) return invalid;
  const r = await api(
    "PUT",
    `${base(form)}/catalog/teams/${enc(required(form, "slug"))}/members`,
    { members },
    { "if-match": required(form, "rev") },
  );
  return done(r, "Members saved.");
}, "team-members");

export const publish = action(async (form: FormData): Promise<ActionResult> => {
  "use server";
  const r = await api(
    "POST",
    `${base(form)}/catalog/${kindOf(form)}/${enc(required(form, "slug"))}/publish?channel=provider_site`,
  );
  return done(r, "Published on the provider site feed.");
}, "publish");

export const unpublish = action(async (form: FormData): Promise<ActionResult> => {
  "use server";
  const r = await api(
    "POST",
    `${base(form)}/catalog/${kindOf(form)}/${enc(required(form, "slug"))}/unpublish?channel=provider_site`,
  );
  return done(r, "Unpublished.");
}, "unpublish");

/** "List on Ever Now": no body — only operational facts leave Ever Ops; prices are set in Ever Now. */
export const listOnEverNow = action(async (form: FormData): Promise<ActionResult> => {
  "use server";
  const r = await api(
    "POST",
    `${base(form)}/ever-now/listings/${kindOf(form)}/${enc(required(form, "slug"))}`,
  );
  return done(r, "Listing requested on Ever Now.");
}, "list-on-ever-now");

export const pullListing = action(async (form: FormData): Promise<ActionResult> => {
  "use server";
  const r = await api(
    "POST",
    `${base(form)}/ever-now/listings/${kindOf(form)}/${enc(required(form, "slug"))}/pull`,
  );
  return done(r, "Ever Now's listing will be read again in a few seconds.");
}, "pull-listing");

export const certify = action(async (form: FormData): Promise<ActionResult> => {
  "use server";
  const r = await api("POST", `${base(form)}/operators/${enc(required(form, "person"))}/certifications`, {
    agent_slug: required(form, "agent"),
    evidence_url: optional(form, "evidence_url"),
  });
  return done(r, "Certified.");
}, "certify");

export const decertify = action(async (form: FormData): Promise<ActionResult> => {
  "use server";
  const r = await api(
    "DELETE",
    `${base(form)}/operators/${enc(required(form, "person"))}/certifications/${enc(required(form, "agent"))}`,
  );
  return done(r, "Certification revoked.");
}, "decertify");

export const inviteOperator = action(async (form: FormData): Promise<ActionResult> => {
  "use server";
  const r = await api("POST", `${base(form)}/invitations`, {
    email: required(form, "email"),
    person: optional(form, "person"),
    roles: ["operator"],
  });
  return done(r, "Invitation sent. The person accepts it in their own session.");
}, "invite-operator");

export const createAgent = action(async (form: FormData): Promise<ActionResult> => {
  "use server";
  const automated = required(form, "mode") === "automated";
  const runtime = required(form, "runtime_default") || "claude-code";
  const slug = required(form, "slug");
  const provider = required(form, "provider");
  const r = await api("POST", `${base(form)}/catalog/agents`, {
    slug,
    name: required(form, "name"),
    title: required(form, "title"),
    tier: required(form, "tier"),
    repo_full_name: required(form, "repo_full_name"),
    avatar_path: optional(form, "avatar_path") ?? `/agents/${slug}.png`,
    runtimes_supported: [runtime],
    runtime_default: runtime,
    tech_list: required(form, "tech_list"),
    managed: !automated,
    default_operator: automated ? undefined : optional(form, "default_operator"),
    accept_responsibility: automated ? checked(form, "accept_responsibility") : undefined,
  });
  if (r.ok) throw redirect(`/provider/${enc(provider)}/catalog/agents/${enc(slug)}?created=1`);
  return done(r, "");
}, "create-agent");

export const createHuman = action(async (form: FormData): Promise<ActionResult> => {
  "use server";
  const slug = required(form, "slug");
  const provider = required(form, "provider");
  const r = await api("POST", `${base(form)}/catalog/humans`, {
    slug,
    first_name: required(form, "first_name"),
    last_name: required(form, "last_name"),
    display_name: required(form, "display_name"),
    kind: required(form, "kind") || "employee",
    title: required(form, "title"),
    ever_now_url: optional(form, "ever_now_url"),
  });
  if (r.ok) throw redirect(`/provider/${enc(provider)}/catalog/humans/${enc(slug)}?created=1`);
  return done(r, "");
}, "create-human");

export const createTeam = action(async (form: FormData): Promise<ActionResult> => {
  "use server";
  const slug = required(form, "slug");
  const provider = required(form, "provider");
  const r = await api("POST", `${base(form)}/catalog/teams`, {
    slug,
    name: required(form, "name"),
    lead: required(form, "lead"),
    tagline: optional(form, "tagline"),
  });
  if (r.ok) throw redirect(`/provider/${enc(provider)}/catalog/teams/${enc(slug)}?created=1`);
  return done(r, "");
}, "create-team");

// ── second factor ───────────────────────────────────────────────────────────────────────────

export type FactorResult =
  | { ok: true; step: "enrolled"; enrolment: Enrolment }
  | { ok: true; step: "confirmed"; recovery: string[]; next: string }
  | { ok: false; problem: ProblemBody };

function safeNext(form: FormData): string {
  const next = required(form, "next");
  // the portal's own pages, and the operator console (its queue asks for the same factor)
  const own = next.startsWith("/provider") || next === "/console" || next.startsWith("/console?");
  return own && !next.startsWith("//") && !next.includes("\\") ? next : "/provider";
}

export const enrolFactor = action(async (): Promise<FactorResult> => {
  "use server";
  const r = await api<Enrolment>("POST", "/v1/provider/2fa/enrol");
  return r.ok ? { ok: true, step: "enrolled", enrolment: r.data } : r;
}, "factor-enrol");

export const confirmFactor = action(async (form: FormData): Promise<FactorResult> => {
  "use server";
  const r = await api<{ recovery_codes: string[] }>("POST", "/v1/provider/2fa/confirm", {
    code: required(form, "code"),
  });
  if (!r.ok) return r;
  return { ok: true, step: "confirmed", recovery: r.data.recovery_codes, next: safeNext(form) };
}, "factor-confirm");

export const presentFactor = action(async (form: FormData): Promise<ActionResult> => {
  "use server";
  const recovery = optional(form, "recovery_code");
  const r = recovery
    ? await api("POST", "/v1/provider/2fa/recovery", { recovery_code: recovery })
    : await api("POST", "/v1/provider/2fa/present", { code: required(form, "code") });
  if (r.ok) throw redirect(safeNext(form));
  return done(r, "");
}, "factor-present");
