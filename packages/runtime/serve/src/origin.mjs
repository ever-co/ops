// SPDX-License-Identifier: Apache-2.0
// Server functions and form actions (`/_server`) act with the session cookie, so only this origin's own
// pages may call them. A page on a sibling *.ever.co host is "same-site" — SameSite=Lax lets the cookie
// through — so the rule is same-ORIGIN: Fetch Metadata (`Sec-Fetch-Site: same-origin`), or, from a
// browser that sends no Fetch Metadata, an `Origin` equal to this server's public origin.

/**
 * Whether a request must be refused as a cross-origin call of a server function or action.
 * @param {{ method?: string, path: string, headers: Record<string, string | string[] | undefined>, publicUrl: string }} r
 */
export function crossOriginAction({ method, path, headers, publicUrl }) {
  if (["GET", "HEAD", undefined].includes(method) || !path.startsWith("/_server")) return false;
  return !sameOriginRequest({ headers, publicUrl });
}

/**
 * Whether a request comes from one of this origin's own pages (the rule above). The sign-in form uses it for
 * the landing it is asked to remember: another site may post the form, but only this origin's pages may say
 * where the sign-in lands.
 * @param {{ headers: Record<string, string | string[] | undefined>, publicUrl: string }} r
 */
export function sameOriginRequest({ headers, publicUrl }) {
  const site = headers["sec-fetch-site"];
  if (site !== undefined) return site === "same-origin";
  return headers.origin === new URL(publicUrl).origin;
}
