// SPDX-License-Identifier: Apache-2.0
// The per-user theme record (ui-kit-spec §1 "stored per user server-side").
//
// The explicit choice lives in the `ops_theme` cookie (read during SSR, so the first paint is right)
// and, for a signed-in person, on the user row through `PATCH /v1/me {theme}` (api-spec §5.1), so it
// follows the person to another device: at sign-in the server copies `user.theme` back into the
// cookie. Until the API serves that field (the `users` row has no theme column yet — see
// docs/ui-kit/README.md) both calls are harmless no-ops: a refused PATCH is ignored and a `/v1/me`
// without `theme` leaves the cookie alone. Neither call may delay the person by more than a moment.

/** How long the theme calls may hold up a redirect. */
export const THEME_API_TIMEOUT_MS = 1500;

function withTimeout(promise, ms) {
  let timer;
  const timeout = new Promise((resolve) => {
    timer = setTimeout(() => resolve({ status: 0, json: {}, timedOut: true }), ms);
  });
  return Promise.race([promise, timeout]).finally(() => clearTimeout(timer));
}

/**
 * Records the explicit choice on the user row (best effort).
 * @param {(method: string, path: string, opts: object) => Promise<{status: number, json: any}>} api
 * @returns {Promise<"anonymous" | "saved" | "refused" | "unreachable">}
 */
export async function saveThemeForUser(api, session, theme, ip, timeoutMs = THEME_API_TIMEOUT_MS) {
  if (!session) return "anonymous";
  try {
    const r = await withTimeout(api("PATCH", "/v1/me", { body: { theme }, session, ip }), timeoutMs);
    if (r.timedOut) return "unreachable";
    return r.status >= 200 && r.status < 300 ? "saved" : "refused";
  } catch {
    return "unreachable";
  }
}

/** The stored choice in a `/v1/me` body (`user.theme`), or null when there is none. */
export function themeFromMe(json) {
  const t = json?.user?.theme;
  return t === "light" || t === "dark" ? t : null;
}

/**
 * The user's stored theme for a fresh session (best effort; null when unknown).
 * @returns {Promise<"light" | "dark" | null>}
 */
export async function loadThemeForSession(api, session, ip, timeoutMs = THEME_API_TIMEOUT_MS) {
  if (!session) return null;
  try {
    const r = await withTimeout(api("GET", "/v1/me", { session, ip }), timeoutMs);
    return r.status === 200 ? themeFromMe(r.json) : null;
  } catch {
    return null;
  }
}

/** A same-origin path to return to after the theme form ("/" for anything else, e.g. "//evil.example"). */
export function safeBack(back) {
  return typeof back === "string" && back.startsWith("/") && !back.startsWith("//") && !back.startsWith("/\\")
    ? back
    : "/";
}
