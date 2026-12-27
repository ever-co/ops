// SPDX-License-Identifier: Apache-2.0
/**
 * The session cookie of this origin: `__Host-ops_web` on an https origin — and only that one, so a cookie
 * planted by a sibling subdomain (`ops_web`, any path) is never read — or `ops_web` on a plain-http self-host
 * (where the `__Host-` prefix, which needs Secure, cannot exist).
 */
export function sessionFromCookie(header: string | null | undefined): string | null {
  const secure = (process.env.EVER_OPS_PUBLIC_URL ?? "").startsWith("https://");
  const wanted = secure ? "__Host-ops_web" : "ops_web";
  for (const part of (header ?? "").split(";")) {
    const i = part.indexOf("=");
    if (i < 1 || part.slice(0, i).trim() !== wanted) continue;
    const value = part.slice(i + 1).trim();
    try {
      return value ? decodeURIComponent(value) : null;
    } catch {
      return null;
    }
  }
  return null;
}

/** The internal API base the SolidStart server calls (never the browser). */
export function apiBase(): string {
  return (process.env.EVER_OPS_API_URL ?? "http://127.0.0.1:8080").replace(/\/+$/, "");
}
