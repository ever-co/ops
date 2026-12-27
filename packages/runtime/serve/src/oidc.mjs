// SPDX-License-Identifier: Apache-2.0
// The two browser hops of an OIDC sign-in on this origin's server (Ever ID, Rauthy):
//
//   GET /v1/auth/oidc/<issuer>/start[?return_to=/path][&reauth=1]
//       → POST /v1/auth/oidc/<issuer>/authorize (API) → the sealed attempt in an HttpOnly cookie → 303 to the issuer
//   GET /v1/auth/oidc/<issuer>/callback?code&state     (the redirect URI registered at the issuer)
//       → POST /v1/auth/oidc/<issuer>/exchange (API) → attempt cookie cleared, session cookie set → 303 return path
//
// The API does the protocol (PKCE, state, nonce, the token request, ID-token checks, identity linking); this
// server only keeps the cookies — the API never sets one (architecture §12 P2). The attempt cookie is
// `__Host-ops_oidc` (admin: `__Host-ops_admin_oidc`) on https: only that exact name is read, so a cookie
// planted by a sibling subdomain is ignored. Failures land on the sign-in page as `/?error=<code>`.
import { parseCookies, setCookie } from "./cookies.mjs";

/** `/v1/auth/oidc/<issuer>/<step>`: the issuer id is a closed set of lower-case names. */
export const OIDC_ROUTE = /^\/v1\/auth\/oidc\/([a-z_]{1,32})\/(start|callback)$/;

/** The attempt cookie of an origin kind and public URL. */
export function oidcCookieName(kind, publicUrl) {
  const base = kind === "admin" ? "ops_admin_oidc" : "ops_oidc";
  return publicUrl.startsWith("https://") ? `__Host-${base}` : base;
}

/** Anything but printable ASCII: a control character, a space, or a character a `Location` header cannot carry. */
const notPlain = (ch) => {
  const c = ch.charCodeAt(0);
  return c <= 32 || c >= 127;
};

/**
 * A same-origin path to land on (the API's rule): `/…`, never `//host` or a backslash, and printable ASCII only
 * (a path with other characters arrives percent-encoded). The last rule is not cosmetic: the path becomes a
 * `Location` header, and Node refuses to write one with a character outside Latin-1 — after a magic link was
 * already spent on it.
 */
export function safeReturn(raw, fallback = "/hello") {
  return typeof raw === "string" &&
    raw.startsWith("/") &&
    !raw.startsWith("//") &&
    !raw.includes("\\") &&
    ![...raw].some(notPlain) &&
    raw.length <= 512
    ? raw
    : fallback;
}

/**
 * Handles one OIDC hop; `null` when the request is not one.
 * @param {{
 *   method: string | undefined, path: string, url: URL, cookieHeader: string | undefined,
 *   userAgent: string | undefined, ip: string, kind: "web" | "admin", publicUrl: string,
 *   sessionCookie: string,
 *   api: (method: string, path: string, opts: object) => Promise<{ status: number, json: any }>,
 * }} ctx
 * @returns {Promise<null | { location: string, cookies: string[], session?: string }>}
 */
export async function oidcHop(ctx) {
  const match = OIDC_ROUTE.exec(ctx.path);
  if (!match || ctx.method !== "GET") return null;
  const [, issuer, step] = match;
  const secure = ctx.publicUrl.startsWith("https://");
  const name = oidcCookieName(ctx.kind, ctx.publicUrl);
  const clear = setCookie(name, "", { secure, maxAge: 0 });
  const fail = (code) => ({
    location: `/?error=${encodeURIComponent(typeof code === "string" && code ? code : "unknown")}`,
    cookies: [clear],
  });
  // An unreachable API lands on the sign-in page too: never the server's 502 path, whose log line would carry
  // the callback URL with its code and state.
  const call = async (path, opts) => {
    try {
      return await ctx.api("POST", path, opts);
    } catch {
      return { status: 503, json: { code: "upstream_unavailable" } };
    }
  };

  if (step === "start") {
    const r = await call(`/v1/auth/oidc/${issuer}/authorize`, {
      body: {
        origin: ctx.kind,
        return_to: safeReturn(ctx.url.searchParams.get("return_to")),
        reauth: ctx.url.searchParams.get("reauth") === "1",
      },
      ip: ctx.ip,
    });
    const target = r.json?.authorize_url;
    if (
      r.status !== 200 ||
      typeof target !== "string" ||
      !/^https?:\/\//.test(target) ||
      !r.json.state_cookie
    )
      return fail(r.json?.code);
    const maxAge = Number.isInteger(r.json.max_age_s) ? r.json.max_age_s : 600;
    return { location: target, cookies: [setCookie(name, r.json.state_cookie, { secure, maxAge })] };
  }

  // callback: the issuer's own refusal (the person cancelled, or the issuer failed) never reaches the API
  const issuerError = ctx.url.searchParams.get("error");
  if (issuerError) return fail(issuerError === "access_denied" ? "oidc_denied" : "oidc_failed");
  const attempt = parseCookies(ctx.cookieHeader)[name];
  const code = ctx.url.searchParams.get("code");
  const state = ctx.url.searchParams.get("state");
  if (!attempt || !code || !state) return fail("oidc_state_invalid");
  const r = await call(`/v1/auth/oidc/${issuer}/exchange`, {
    body: { origin: ctx.kind, code, state, state_cookie: attempt },
    ip: ctx.ip,
    userAgent: ctx.userAgent,
  });
  const token = r.json?.session?.token;
  if (r.status !== 200 || typeof token !== "string") return fail(r.json?.code);
  const left = Date.parse(r.json.session.expires_at) - Date.now();
  const maxAge = Number.isFinite(left) ? Math.max(60, Math.floor(left / 1000)) : 3600;
  return {
    location: safeReturn(r.json.return_to),
    // the attempt is cleared before the session is set (on one response the later Set-Cookie wins)
    cookies: [clear, setCookie(ctx.sessionCookie, token, { secure, maxAge })],
    session: token,
  };
}
