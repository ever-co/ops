// SPDX-License-Identifier: Apache-2.0
// Where a magic-link sign-in lands. A page that needs a session sends the visitor to `/?next=<path>`; the
// sign-in form posts that path along, this server keeps it in a short-lived HttpOnly cookie, and the redeemed
// link lands there instead of `/hello` (the activation door of an Ever Now purchase, a deep link into an
// engagement — customer-app-spec §2, provider-front-handoff rule 3). Same-origin paths only: anything else
// is dropped (no open redirect). The OIDC hop carries the same path in its own sealed attempt (`return_to`).
import { parseCookies, setCookie } from "./cookies.mjs";
import { safeReturn } from "./oidc.mjs";

/** The cookie's name: `__Host-` on an https origin, so a sibling subdomain can never plant a landing. */
export const nextCookieName = (secure) => (secure ? "__Host-ops_next" : "ops_next");
/** How long the path is remembered: the life of a magic link and then some. */
const MAX_AGE_S = 30 * 60;

/**
 * The cookie a sign-in sets: it remembers `raw`, or — when `raw` is no same-origin path — forgets whatever was
 * remembered before. Never nothing: an earlier visitor's landing (an activation link) must not wait in this
 * browser for the next person who signs in.
 */
export function rememberNext(raw, secure) {
  const next = safeReturn(raw, "");
  return setCookie(nextCookieName(secure), next, { secure, maxAge: next ? MAX_AGE_S : 0 });
}

/** Where a completed sign-in lands (`/hello` without a remembered path) and the cookie that forgets it. */
export function takeNext(cookieHeader, secure) {
  const name = nextCookieName(secure);
  const remembered = parseCookies(cookieHeader)[name];
  return {
    location: safeReturn(remembered),
    clear: remembered === undefined ? null : setCookie(name, "", { secure, maxAge: 0 }),
  };
}
