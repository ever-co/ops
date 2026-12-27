// SPDX-License-Identifier: Apache-2.0
/**
 * @ever-ops/api-client — the typed client of the Ever Ops API (hand-written; a
 * generator from `/v1/openapi.json` may replace it). Used by the SolidStart servers with
 * the internal API base (`EVER_OPS_API_URL`) and the session as a bearer token — the API never sets
 * a cookie (architecture §12 P2).
 */
export type Origin = "web" | "admin";

export interface Meta {
  service: string;
  version: string;
  build: string;
  mode: "hosted" | "selfhost";
  brand: string;
  flags: Record<string, boolean>;
  /** `oidc` / `oidc_admin`: the OIDC issuer ids the web / admin origin offers, in button order. */
  auth: { magic_link: boolean; mail_delivers: boolean; oidc: string[]; oidc_admin: string[] };
  commerce: false;
}

export interface Session {
  token: string;
  expires_at: string;
  user_id: string;
  new_user: boolean;
}

export interface Me {
  user: { id: string; email: string; display_name: string };
  orgs: { id: string; slug: string; name: string }[];
  providers: { id: string; slug: string; display_name: string; status: string }[];
  staff_scopes: string[];
}

/** An `application/problem+json` answer. */
export class ApiProblem extends Error {
  constructor(
    readonly status: number,
    readonly code: string,
    title: string,
  ) {
    super(title);
    this.name = "ApiProblem";
  }
}

export interface ClientOptions {
  /** Internal API base, e.g. `http://ever-ops-api:8080`. */
  baseUrl: string;
  /** Session token (bearer). */
  session?: string;
  /** The end user's address, forwarded as `X-Forwarded-For` (rate limits). */
  forwardedFor?: string;
  fetch?: typeof fetch;
}

export function createClient(options: ClientOptions) {
  const doFetch = options.fetch ?? fetch;
  const base = options.baseUrl.replace(/\/+$/, "");

  async function call<T>(method: string, path: string, body?: unknown): Promise<T> {
    const headers: Record<string, string> = { accept: "application/json" };
    if (body !== undefined) headers["content-type"] = "application/json";
    if (options.session) headers.authorization = `Bearer ${options.session}`;
    if (options.forwardedFor) headers["x-forwarded-for"] = options.forwardedFor;
    const res = await doFetch(`${base}${path}`, {
      method,
      headers,
      body: body === undefined ? undefined : JSON.stringify(body),
    });
    if (res.status === 204) return undefined as T;
    const text = await res.text();
    const json = text ? (JSON.parse(text) as Record<string, unknown>) : {};
    if (!res.ok) {
      throw new ApiProblem(
        res.status,
        typeof json.code === "string" ? json.code : "unknown",
        typeof json.title === "string" ? json.title : res.statusText,
      );
    }
    return json as T;
  }

  return {
    meta: () => call<Meta>("GET", "/v1/meta"),
    requestMagicLink: (email: string, origin: Origin = "web", website = "") =>
      call<{ status: string; delivered?: boolean }>("POST", "/v1/auth/magic-link", {
        email,
        origin,
        website,
      }),
    redeemMagicLink: (token: string, origin: Origin = "web") =>
      call<{ session: Session }>("POST", "/v1/auth/magic-link/redeem", { token, origin }),
    me: () => call<Me>("GET", "/v1/me"),
    signOut: () => call<void>("POST", "/v1/auth/sign-out"),
  };
}

export * from "./client.ts";
export * from "./provider.ts";
