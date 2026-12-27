// SPDX-License-Identifier: Apache-2.0
// Session and theme cookies. One cookie per origin (architecture §12 P2): `__Host-ops_web` on ops-app.ever.co,
// `__Host-ops_admin` on ops-admin.ever.co; on a plain-http self-hosted origin the `__Host-` prefix
// (which requires Secure) is dropped. The API never sets cookies — these servers do.

export function parseCookies(header) {
  const out = {};
  for (const part of (header ?? "").split(";")) {
    const i = part.indexOf("=");
    if (i < 1) continue;
    const name = part.slice(0, i).trim();
    const value = part.slice(i + 1).trim();
    try {
      out[name] = decodeURIComponent(value);
    } catch {
      out[name] = value;
    }
  }
  return out;
}

/** The session cookie name for an origin kind and public URL. */
export function sessionCookieName(kind, publicUrl) {
  const base = kind === "admin" ? "ops_admin" : "ops_web";
  return publicUrl.startsWith("https://") ? `__Host-${base}` : base;
}

export function sessionFrom(header, kind) {
  const cookies = parseCookies(header);
  const base = kind === "admin" ? "ops_admin" : "ops_web";
  return cookies[`__Host-${base}`] ?? cookies[base] ?? null;
}

export function setCookie(name, value, { secure, maxAge, httpOnly = true }) {
  const parts = [`${name}=${encodeURIComponent(value)}`, "Path=/", "SameSite=Lax"];
  if (httpOnly) parts.push("HttpOnly");
  if (secure) parts.push("Secure");
  if (maxAge !== undefined) parts.push(`Max-Age=${maxAge}`);
  return parts.join("; ");
}
