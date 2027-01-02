// SPDX-License-Identifier: Apache-2.0
// The production server of Ever Ops's SolidStart apps (apps/web → ops-app.ever.co, apps/admin →
// ops-admin.ever.co). SolidStart 2 builds a fetch handler, not a server; this file serves it:
//   GET  /healthz          liveness + build sha (the boot-smoke marker)
//   GET  /v1/auth/oidc/<issuer>/start, …/callback
//                          OIDC sign-in (Ever ID, Rauthy): the attempt and session cookies (oidc.mjs)
//   /v1/*, /rt/*, /og/*, /mcp  same-origin proxy to the API (EVER_OPS_API_URL); the session cookie is
//                          turned into a bearer token — the API never sees or sets cookies
//   POST /sign-in          magic-link request (honeypot field `website`) → 303; a same-origin `next`
//                          field is remembered for the landing (next.mjs)
//   GET  /auth/magic       redeem a magic link → session cookie → 303 to the remembered path, else /hello
//   POST /sign-out         revoke + clear the cookie → 303 /
//   POST /theme            the explicit theme choice: ops_theme cookie + the user row (PATCH /v1/me)
//                          for a signed-in person; dark is the default
//   POST /_server          server functions and actions: same-origin callers only (origin.mjs)
//   GET  /metrics          on its own port (EVER_OPS_WEB_METRICS_PORT 9091 / EVER_OPS_ADMIN_METRICS_PORT 9092):
//                          ever_ops_web_ttfb_seconds, ever_ops_glitchtip_events_forwarded_total, ever_ops_glitchtip_up
//   POST /_errors          GlitchTip tunnel (browser SDK `tunnel`; 204 when no DSN)
//   static files           from dist/client
//   everything else        SSR, with the stylesheet inlined when it fits the 64 KB budget
import { existsSync, readFileSync, statSync } from "node:fs";
import { createServer } from "node:http";
import { extname, resolve, sep } from "node:path";
import { Readable } from "node:stream";
import { pipeline } from "node:stream/promises";
import { sessionCookieName, sessionFrom, setCookie } from "./cookies.mjs";
import { inlineDecision, stylesheetHrefs } from "./css-inline.mjs";
import { createMetrics, routeGroup } from "./metrics.mjs";
import { rememberNext, takeNext } from "./next.mjs";
import { oidcHop } from "./oidc.mjs";
import { crossOriginAction, sameOriginRequest } from "./origin.mjs";
import { loadThemeForSession, safeBack, saveThemeForUser } from "./theme-store.mjs";

const MIME = {
  ".js": "text/javascript; charset=utf-8",
  ".mjs": "text/javascript; charset=utf-8",
  ".css": "text/css; charset=utf-8",
  ".svg": "image/svg+xml",
  ".png": "image/png",
  ".ico": "image/x-icon",
  ".json": "application/json",
  ".txt": "text/plain; charset=utf-8",
  ".webmanifest": "application/manifest+json",
};
const API_PREFIXES = ["/v1/", "/rt/", "/og/"];
const HOP_BY_HOP = new Set([
  "connection",
  "keep-alive",
  "transfer-encoding",
  "upgrade",
  "host",
  "cookie",
  "content-length",
]);

function env(name, fallback) {
  const v = process.env[name];
  return v === undefined || v.trim() === "" ? fallback : v.trim();
}

/** A small fixed-window limiter (per key). */
function limiter(limit, windowMs) {
  const hits = new Map();
  return (key) => {
    const now = Date.now();
    if (hits.size > 50_000) hits.clear();
    const e = hits.get(key);
    if (!e || now - e.start >= windowMs) {
      hits.set(key, { start: now, n: 1 });
      return true;
    }
    e.n += 1;
    return e.n <= limit;
  };
}

function readBody(req, max = 1024 * 1024) {
  return new Promise((ok, fail) => {
    const chunks = [];
    let size = 0;
    req.on("data", (c) => {
      size += c.length;
      if (size > max) {
        fail(new Error("body too large"));
        req.destroy();
      } else chunks.push(c);
    });
    req.on("end", () => ok(Buffer.concat(chunks)));
    req.on("error", fail);
  });
}

function send(res, status, body, headers = {}) {
  res.writeHead(status, headers);
  res.end(body);
}

function redirect(res, location, cookies = []) {
  const headers = { location, "cache-control": "no-store" };
  if (cookies.length) headers["set-cookie"] = cookies;
  send(res, 303, "", headers);
}

/**
 * Aborts when the browser goes away before its answer is complete. A read follows it at once: an API stream nobody
 * reads would otherwise stay open, with its database work and its place in the person's stream limit. A write is
 * left to finish (closing a tab does not undo what the person just sent); only its answer is dropped.
 */
function browserGone(res) {
  const gone = new AbortController();
  res.on("close", () => {
    if (!res.writableFinished) gone.abort();
  });
  return gone.signal;
}

/** Streams a body to the browser. Either side ending early ends the other; the error is the caller's to handle. */
async function stream(body, res, gone) {
  if (gone.aborted) await body?.cancel(gone.reason);
  else if (body) await pipeline(Readable.fromWeb(body), res);
  else res.end();
}

/**
 * Starts the server.
 * @param {{ appDir: string, kind: "web" | "admin", service: string }} options
 */
export async function startServer({ appDir, kind, service }) {
  const port = Number(
    env(kind === "admin" ? "EVER_OPS_ADMIN_PORT" : "EVER_OPS_WEB_PORT", kind === "admin" ? "3001" : "3000"),
  );
  const bind = env("EVER_OPS_BIND", "0.0.0.0");
  const apiUrl = env("EVER_OPS_API_URL", null);
  if (!apiUrl)
    throw new Error("EVER_OPS_API_URL is required (the internal API base, e.g. http://127.0.0.1:8080)");
  const mode = env("EVER_OPS_MODE", "selfhost");
  const publicUrl = (
    kind === "admin"
      ? env("EVER_OPS_ADMIN_URL", `${env("EVER_OPS_PUBLIC_URL", `http://localhost:${port}`)}`)
      : env("EVER_OPS_PUBLIC_URL", `http://localhost:${port}`)
  ).replace(/\/+$/, "");
  const secure = publicUrl.startsWith("https://");
  const cookieName = sessionCookieName(kind, publicUrl);
  const build = env("EVER_OPS_BUILD_SHA", "dev");
  const dsn = env(kind === "admin" ? "EVER_OPS_GLITCHTIP_ADMIN_DSN" : "EVER_OPS_GLITCHTIP_WEB_DSN", null);
  const trustedHops = Number(env("EVER_OPS_TRUSTED_PROXY_HOPS", "1"));
  const clientDir = resolve(appDir, "dist", "client");
  const { default: app } = await import(
    new URL(`file://${resolve(appDir, "dist", "server", "entry-server.js").replaceAll("\\", "/")}`).href
  );
  const ssr = app.fetch.bind(app);
  const formLimit = limiter(20, 10 * 60 * 1000);
  const errorLimit = limiter(60, 60 * 1000);
  const metrics = createMetrics({ app: service, glitchtip: Boolean(dsn) });
  const metricsPortSetting = Number(
    env(
      kind === "admin" ? "EVER_OPS_ADMIN_METRICS_PORT" : "EVER_OPS_WEB_METRICS_PORT",
      kind === "admin" ? "9092" : "9091",
    ),
  );
  const cssCache = new Map();

  const clientIp = (req) => {
    const xff = String(req.headers["x-forwarded-for"] ?? "")
      .split(",")
      .map((s) => s.trim())
      .filter(Boolean);
    if (trustedHops > 0 && xff.length >= trustedHops) return xff[xff.length - trustedHops];
    return req.socket.remoteAddress ?? "unknown";
  };

  const securityHeaders = () => {
    const h = {
      "x-frame-options": "DENY",
      "content-security-policy":
        "frame-ancestors 'none'; base-uri 'self'; object-src 'none'; form-action 'self'",
      "referrer-policy": "strict-origin-when-cross-origin",
      "x-content-type-options": "nosniff",
    };
    if (secure) h["strict-transport-security"] = "max-age=31536000; includeSubDomains";
    if (kind === "admin") h["x-robots-tag"] = "noindex, nofollow";
    return h;
  };

  async function api(method, path, { body, session, ip, userAgent } = {}) {
    const headers = { accept: "application/json" };
    if (body !== undefined) headers["content-type"] = "application/json";
    if (session) headers.authorization = `Bearer ${session}`;
    if (ip) headers["x-forwarded-for"] = ip;
    if (userAgent) headers["user-agent"] = String(userAgent).slice(0, 512);
    const res = await fetch(`${apiUrl}${path}`, {
      method,
      headers,
      body: body === undefined ? undefined : JSON.stringify(body),
    });
    const text = await res.text();
    let json = {};
    try {
      json = text ? JSON.parse(text) : {};
    } catch {
      json = {};
    }
    return { status: res.status, json };
  }

  function cssFor(href) {
    if (cssCache.has(href)) return cssCache.get(href);
    let css = null;
    const file = resolve(clientDir, `.${href.split("?")[0]}`);
    if (file.startsWith(clientDir + sep) && existsSync(file) && statSync(file).isFile()) {
      const raw = readFileSync(file, "utf8");
      const decision = inlineDecision(raw, href);
      if (decision.inline) css = raw;
      else console.warn(`CSS NOT INLINED: ${decision.reason}`);
    }
    cssCache.set(href, css);
    return css;
  }

  async function proxy(req, res, url, gone) {
    const headers = {};
    for (const [k, v] of Object.entries(req.headers)) if (!HOP_BY_HOP.has(k)) headers[k] = v;
    const session = sessionFrom(req.headers.cookie, kind);
    if (session && !headers.authorization) headers.authorization = `Bearer ${session}`;
    headers["x-forwarded-for"] = clientIp(req);
    headers["x-forwarded-proto"] = secure ? "https" : "http";
    const hasBody = !["GET", "HEAD"].includes(req.method ?? "GET");
    const upstream = await fetch(`${apiUrl}${url.pathname}${url.search}`, {
      method: req.method,
      headers,
      body: hasBody ? Readable.toWeb(req) : undefined,
      duplex: hasBody ? "half" : undefined,
      signal: hasBody ? undefined : gone,
    });
    const out = {};
    upstream.headers.forEach((v, k) => {
      if (!["content-encoding", "content-length", "transfer-encoding", "set-cookie"].includes(k)) out[k] = v;
    });
    res.writeHead(upstream.status, out);
    await stream(upstream.body, res, gone);
  }

  async function handle(req, res, gone) {
    const url = new URL(req.url ?? "/", "http://internal");
    const path = url.pathname;
    for (const [k, v] of Object.entries(securityHeaders())) res.setHeader(k, v);

    if (kind === "admin" && mode === "hosted") {
      const expected = new URL(publicUrl).host;
      if (req.headers.host !== expected && path !== "/healthz") return send(res, 421, "misdirected request");
    }
    if (path === "/healthz") {
      return send(res, 200, JSON.stringify({ status: "ok", service, build }), {
        "content-type": "application/json",
      });
    }
    const hop = await oidcHop({
      method: req.method,
      path,
      url,
      cookieHeader: req.headers.cookie,
      userAgent: req.headers["user-agent"],
      ip: clientIp(req),
      kind,
      publicUrl,
      sessionCookie: cookieName,
      api,
    });
    if (hop) {
      const cookies = [...hop.cookies];
      // the person's stored theme follows them to this device, as after a magic link
      const stored = hop.session ? await loadThemeForSession(api, hop.session, clientIp(req)) : null;
      if (stored) cookies.push(setCookie("ops_theme", stored, { secure, maxAge: 31536000, httpOnly: false }));
      return redirect(res, hop.location, cookies);
    }
    if (path === "/mcp" || API_PREFIXES.some((p) => path.startsWith(p))) return proxy(req, res, url, gone);

    if (path === "/sign-in" && req.method === "POST") {
      const ip = clientIp(req);
      if (!formLimit(ip)) return redirect(res, "/?error=rate_limited");
      const form = new URLSearchParams((await readBody(req, 16 * 1024)).toString("utf8"));
      const r = await api("POST", "/v1/auth/magic-link", {
        body: { email: form.get("email") ?? "", website: form.get("website") ?? "", origin: kind },
        ip,
      });
      // always set: this sign-in's landing, or the forgetting of an earlier one. Only this origin's own pages
      // say where a sign-in lands: a form posted from another site is signed in like any other, to /hello
      const next = sameOriginRequest({ headers: req.headers, publicUrl }) ? form.get("next") : null;
      return redirect(
        res,
        r.status === 202 ? "/?sent=1" : `/?error=${encodeURIComponent(r.json.code ?? "unknown")}`,
        [rememberNext(next, secure)],
      );
    }
    if (path === "/auth/magic" && req.method === "GET") {
      const token = url.searchParams.get("token") ?? "";
      const r = await api("POST", "/v1/auth/magic-link/redeem", {
        body: { token, origin: kind },
        ip: clientIp(req),
      });
      if (r.status !== 200 || !r.json.session?.token) {
        return redirect(res, `/?error=${encodeURIComponent(r.json.code ?? "invalid_link")}`);
      }
      const maxAge = Math.max(60, Math.floor((Date.parse(r.json.session.expires_at) - Date.now()) / 1000));
      const cookies = [setCookie(cookieName, r.json.session.token, { secure, maxAge })];
      // The person's stored choice follows them to this device (absent → the cookie is left alone → dark).
      const stored = await loadThemeForSession(api, r.json.session.token, clientIp(req));
      if (stored) cookies.push(setCookie("ops_theme", stored, { secure, maxAge: 31536000, httpOnly: false }));
      // back to the page that asked for the sign-in (an activation link, an engagement), else the hello page
      const next = takeNext(req.headers.cookie, secure);
      if (next.clear) cookies.push(next.clear);
      return redirect(res, next.location, cookies);
    }
    if (path === "/sign-out" && req.method === "POST") {
      const session = sessionFrom(req.headers.cookie, kind);
      if (session) await api("POST", "/v1/auth/sign-out", { session });
      return redirect(res, "/", [setCookie(cookieName, "", { secure, maxAge: 0 })]);
    }
    if (path === "/theme" && req.method === "POST") {
      const form = new URLSearchParams((await readBody(req, 1024)).toString("utf8"));
      const theme = form.get("theme") === "light" ? "light" : "dark";
      // Same-origin paths only: "//host" and "/\host" would be an open redirect.
      const back = safeBack(form.get("back"));
      await saveThemeForUser(api, sessionFrom(req.headers.cookie, kind), theme, clientIp(req));
      return redirect(res, back, [
        setCookie("ops_theme", theme, { secure, maxAge: 31536000, httpOnly: false }),
      ]);
    }
    if (path === "/_errors" && req.method === "POST") {
      if (!errorLimit(clientIp(req))) return send(res, 429, "");
      const body = await readBody(req, 512 * 1024);
      if (!dsn) return send(res, 204, "");
      const header = JSON.parse(body.toString("utf8").split("\n", 1)[0] || "{}");
      const configured = new URL(dsn);
      const given = header.dsn ? new URL(header.dsn) : null;
      if (!given || given.host !== configured.host || given.pathname !== configured.pathname)
        return send(res, 400, "");
      const project = configured.pathname.replace(/\//g, "");
      let up;
      try {
        up = await fetch(`${configured.protocol}//${configured.host}/api/${project}/envelope/`, {
          method: "POST",
          headers: { "content-type": "application/x-sentry-envelope" },
          body,
        });
      } catch {
        metrics.delivered(0);
        return send(res, 502, "");
      }
      metrics.delivered(up.status);
      return send(res, up.status, "");
    }

    if (req.method === "GET" || req.method === "HEAD") {
      const file = resolve(clientDir, `.${decodeURIComponent(path)}`);
      if (path !== "/" && file.startsWith(clientDir + sep) && existsSync(file) && statSync(file).isFile()) {
        const immutable = /[.-][A-Za-z0-9_-]{8,}\.(js|css|svg|png)$/.test(file);
        return send(res, 200, readFileSync(file), {
          "content-type": MIME[extname(file)] ?? "application/octet-stream",
          "cache-control": immutable ? "public, max-age=31536000, immutable" : "public, max-age=300",
        });
      }
    }

    const hasBody = !["GET", "HEAD"].includes(req.method ?? "GET");
    if (crossOriginAction({ method: req.method, path, headers: req.headers, publicUrl })) {
      return send(res, 403, "cross-origin request refused");
    }
    const headers = new Headers();
    for (const [k, v] of Object.entries(req.headers)) if (typeof v === "string") headers.set(k, v);
    // the API trusts one proxy hop: hand it the client address this server computed, never the raw header
    headers.set("x-forwarded-for", clientIp(req));
    const started = process.hrtime.bigint();
    const response = await ssr(
      new Request(`${publicUrl}${path}${url.search}`, {
        method: req.method,
        headers,
        body: hasBody ? Readable.toWeb(req) : undefined,
        duplex: hasBody ? "half" : undefined,
        signal: hasBody ? undefined : gone,
      }),
    );
    const out = {};
    response.headers.forEach((v, k) => {
      if (!["content-length", "content-encoding"].includes(k)) out[k] = v;
    });
    const setCookies = response.headers.getSetCookie?.() ?? [];
    if (setCookies.length) out["set-cookie"] = setCookies;
    if ((response.headers.get("content-type") ?? "").includes("text/html")) {
      let html = await response.text();
      for (const href of stylesheetHrefs(html)) {
        const css = cssFor(href);
        if (css === null) continue;
        const tag = new RegExp(
          `<link\\b[^>]*href=["']${href.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")}["'][^>]*>`,
          "i",
        );
        html = html.replace(tag, () => `<style data-href="${href}">${css}</style>`);
      }
      out["cache-control"] = out["cache-control"] ?? "no-store";
      metrics.ttfb(routeGroup(kind, path), Number(process.hrtime.bigint() - started) / 1e9);
      return send(res, response.status, html, out);
    }
    res.writeHead(response.status, out);
    await stream(response.body, res, gone);
  }

  const server = createServer((req, res) => {
    const gone = browserGone(res);
    handle(req, res, gone).catch((err) => {
      // a closed tab is not a failure, and nobody is left to answer
      if (gone.aborted && (err === gone.reason || err?.code === "ERR_STREAM_PREMATURE_CLOSE")) return;
      // an activation link's token is a credential: the log names the page, never the link
      const shown = (req.url ?? "").replace(/\/activate\/[^/?#]+/, "/activate/<token>");
      console.error(`${service}: ${req.method} ${shown} failed:`, err);
      if (!res.headersSent) send(res, 502, "upstream error");
      else res.end();
    });
  });
  await new Promise((ok) => server.listen(port, bind, ok));
  // /metrics on its own port: the public listener never serves it (VMPodScrape reads the pod port)
  const metricsServer = createServer((req, res) => {
    if (req.url === "/metrics") {
      return send(res, 200, metrics.render(), { "content-type": "text/plain; version=0.0.4" });
    }
    return send(res, 404, "");
  });
  // a taken or malformed metrics port never stops the app itself: the pages matter more than their numbers
  const metricsPort =
    Number.isInteger(metricsPortSetting) && metricsPortSetting > 0 ? metricsPortSetting : null;
  if (metricsPort === null)
    console.warn(`${service}: metrics port setting is not a port number; /metrics not served`);
  else
    await new Promise((ok) => {
      metricsServer.once("error", (err) => {
        console.warn(`${service}: metrics port ${metricsPort} not served: ${err.message}`);
        ok();
      });
      metricsServer.listen(metricsPort, bind, ok);
    });
  console.log(
    `${service} listening on http://${bind}:${port} (build ${build}, api ${apiUrl}, public ${publicUrl})`,
  );
  const stop = () => {
    metricsServer.close();
    server.close(() => process.exit(0));
  };
  process.on("SIGTERM", stop);
  process.on("SIGINT", stop);
  return server;
}

export { parseCookies, sessionCookieName, sessionFrom } from "./cookies.mjs";
