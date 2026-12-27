// SPDX-License-Identifier: Apache-2.0
import { describe, expect, it } from "vitest";
import { parseCookies, sessionCookieName, sessionFrom, setCookie } from "./cookies.mjs";
import { CSS_INLINE_MAX_BYTES, inlineDecision, stylesheetHrefs } from "./css-inline.mjs";
import { createMetrics, routeGroup } from "./metrics.mjs";
import { crossOriginAction, sameOriginRequest } from "./origin.mjs";

describe("cookies", () => {
  it("one cookie per origin; __Host- only on https", () => {
    expect(sessionCookieName("web", "https://ops-app.ever.co")).toBe("__Host-ops_web");
    expect(sessionCookieName("admin", "https://ops-admin.ever.co")).toBe("__Host-ops_admin");
    expect(sessionCookieName("web", "http://localhost:3000")).toBe("ops_web");
  });

  it("reads either form and parses safely", () => {
    expect(sessionFrom("a=1; __Host-ops_web=ops_sess_x", "web")).toBe("ops_sess_x");
    expect(sessionFrom("ops_web=ops_sess_y", "web")).toBe("ops_sess_y");
    expect(sessionFrom("ops_web=ops_sess_y", "admin")).toBeNull();
    expect(parseCookies("bad; x=%E0%A4%A")).toEqual({ x: "%E0%A4%A" });
  });

  it("sets HttpOnly, SameSite=Lax and Secure as asked", () => {
    expect(setCookie("ops_web", "v", { secure: true, maxAge: 10 })).toBe(
      "ops_web=v; Path=/; SameSite=Lax; HttpOnly; Secure; Max-Age=10",
    );
    expect(setCookie("ops_theme", "light", { secure: false, httpOnly: false })).toBe(
      "ops_theme=light; Path=/; SameSite=Lax",
    );
  });
});

describe("inline CSS budget", () => {
  it("is 64 KB: 64 KB passes, 65 KB fails (the control)", () => {
    expect(CSS_INLINE_MAX_BYTES).toBe(65536);
    expect(inlineDecision("a".repeat(65536)).inline).toBe(true);
    expect(inlineDecision("a".repeat(65 * 1024)).inline).toBe(false);
  });

  it("finds stylesheet links", () => {
    const html =
      '<link rel="modulepreload" href="/a.js"><link rel="stylesheet" href="/_build/assets/x.css"><link href="/y.css" rel=stylesheet>';
    expect(stylesheetHrefs(html)).toEqual(["/_build/assets/x.css", "/y.css"]);
  });
});

describe("theme record per user (ui-kit-spec §1)", async () => {
  const { loadThemeForSession, safeBack, saveThemeForUser, themeFromMe } = await import("./theme-store.mjs");
  const fakeApi = (handler) => {
    const calls = [];
    const api = async (method, path, opts) => {
      calls.push({ method, path, opts });
      return handler(method, path, opts);
    };
    return { api, calls };
  };

  it("a signed-in choice is sent to PATCH /v1/me; anonymous choices stay in the cookie only", async () => {
    const { api, calls } = fakeApi(() => ({ status: 200, json: {} }));
    expect(await saveThemeForUser(api, "ops_sess_x", "light", "1.2.3.4")).toBe("saved");
    expect(calls).toEqual([
      {
        method: "PATCH",
        path: "/v1/me",
        opts: { body: { theme: "light" }, session: "ops_sess_x", ip: "1.2.3.4" },
      },
    ]);
    expect(await saveThemeForUser(api, null, "light")).toBe("anonymous");
    expect(calls).toHaveLength(1);
  });

  it("an API without the field (405), a failing or a slow API never block the choice", async () => {
    expect(await saveThemeForUser(fakeApi(() => ({ status: 405, json: {} })).api, "s", "dark")).toBe(
      "refused",
    );
    const throwing = async () => {
      throw new Error("ECONNREFUSED");
    };
    expect(await saveThemeForUser(throwing, "s", "dark")).toBe("unreachable");
    const slow = () => new Promise((r) => setTimeout(() => r({ status: 200, json: {} }), 200));
    expect(await saveThemeForUser(slow, "s", "dark", undefined, 20)).toBe("unreachable");
  });

  it("at sign-in the stored choice is read back; absent or unknown → null (the default stays dark)", async () => {
    const withTheme = fakeApi(() => ({ status: 200, json: { user: { theme: "light" } } }));
    expect(await loadThemeForSession(withTheme.api, "s")).toBe("light");
    expect(withTheme.calls[0]?.method).toBe("GET");
    expect(
      await loadThemeForSession(fakeApi(() => ({ status: 200, json: { user: {} } })).api, "s"),
    ).toBeNull();
    expect(await loadThemeForSession(fakeApi(() => ({ status: 401, json: {} })).api, "s")).toBeNull();
    expect(themeFromMe({ user: { theme: "system" } })).toBeNull();
    expect(themeFromMe(undefined)).toBeNull();
  });

  it("the theme form only returns to same-origin paths (no open redirect)", () => {
    expect(safeBack("/hello")).toBe("/hello");
    expect(safeBack("/c/team-card?x=1")).toBe("/c/team-card?x=1");
    for (const bad of [
      "//evil.example",
      String.raw`/\evil.example`,
      "https://evil.example",
      "",
      null,
      undefined,
    ]) {
      expect(safeBack(bad)).toBe("/");
    }
  });
});

describe("where a magic-link sign-in lands (activation links, deep links)", async () => {
  const { nextCookieName, rememberNext, takeNext } = await import("./next.mjs");
  const NEXT_COOKIE = nextCookieName(true);

  it("a same-origin path is remembered in an HttpOnly cookie and taken once", () => {
    expect(NEXT_COOKIE).toBe("__Host-ops_next");
    expect(nextCookieName(false)).toBe("ops_next");
    const kept = rememberNext("/activate/ops_act_abc", true);
    expect(kept).toContain(`${NEXT_COOKIE}=%2Factivate%2Fops_act_abc`);
    expect(kept).toContain("HttpOnly");
    expect(kept).toContain("Secure");
    expect(kept).toContain("Max-Age=1800");
    const taken = takeNext(`${NEXT_COOKIE}=%2Factivate%2Fops_act_abc`, true);
    expect(taken.location).toBe("/activate/ops_act_abc");
    expect(taken.clear).toContain("Max-Age=0");
    // on an https origin a cookie without the `__Host-` prefix (a sibling subdomain can set one) is not read
    expect(takeNext("ops_next=%2Factivate%2Fops_act_abc", true)).toEqual({ location: "/hello", clear: null });
  });

  it("a sign-in without a path forgets the one an earlier visitor of this browser left", () => {
    expect(takeNext("ops_theme=dark", false)).toEqual({ location: "/hello", clear: null });
    for (const none of [null, ""]) {
      const forgotten = rememberNext(none, false);
      expect(forgotten).toContain("ops_next=;");
      expect(forgotten).toContain("Max-Age=0");
    }
  });

  it("another site is never remembered and never landed on (the control)", () => {
    for (const bad of ["https://evil.example/", "//evil.example", "/\\evil.example", "javascript:alert(1)"]) {
      expect(rememberNext(bad, true)).toContain("Max-Age=0");
      const taken = takeNext(`${NEXT_COOKIE}=${encodeURIComponent(bad)}`, true);
      expect(taken.location).toBe("/hello");
      expect(taken.clear).toContain("Max-Age=0");
    }
  });

  it("only this origin's own pages say where a sign-in lands", () => {
    const publicUrl = "https://ops-app.ever.co";
    expect(sameOriginRequest({ headers: { "sec-fetch-site": "same-origin" }, publicUrl })).toBe(true);
    // a sibling host is same-site, not same-origin: its form may be posted, its landing is not kept
    for (const site of ["same-site", "cross-site", "none"]) {
      expect(sameOriginRequest({ headers: { "sec-fetch-site": site }, publicUrl })).toBe(false);
    }
    // a browser without Fetch Metadata: the Origin header decides
    expect(sameOriginRequest({ headers: { origin: "https://ops-app.ever.co" }, publicUrl })).toBe(true);
    expect(sameOriginRequest({ headers: { origin: "https://evil.example" }, publicUrl })).toBe(false);
    expect(sameOriginRequest({ headers: {}, publicUrl })).toBe(false);
  });

  it("a path a Location header cannot carry is never remembered (it would fail after the link is spent)", () => {
    for (const bad of ["/\u20ac", "/caf\u00e9", "/a b", "/a\tb", "/\ud83d\ude00"]) {
      expect(rememberNext(bad, true)).toContain("Max-Age=0");
      expect(takeNext(`${NEXT_COOKIE}=${encodeURIComponent(bad)}`, true).location).toBe("/hello");
    }
    // the same path percent-encoded is plain ASCII and fine
    expect(takeNext(`${NEXT_COOKIE}=${encodeURIComponent("/caf%C3%A9")}`, true).location).toBe("/caf%C3%A9");
  });
});

describe("server functions and actions: same-origin callers only (provider portal)", () => {
  const publicUrl = "https://ops-app.ever.co";
  const call = (headers, method = "POST", path = "/_server") =>
    crossOriginAction({ method, path, headers, publicUrl });
  it("the origin's own pages pass", () => {
    expect(call({ "sec-fetch-site": "same-origin", origin: publicUrl })).toBe(false);
    expect(call({ origin: publicUrl })).toBe(false);
  });
  it("a sibling subdomain, another site or no origin at all is refused (the control)", () => {
    expect(call({ "sec-fetch-site": "same-site", origin: "https://evil.ever.co" })).toBe(true);
    expect(call({ "sec-fetch-site": "cross-site", origin: "https://evil.example" })).toBe(true);
    expect(call({ origin: "https://ops-admin.ever.co" })).toBe(true);
    expect(call({})).toBe(true);
  });
  it("reads and other paths are not server-function writes", () => {
    expect(call({}, "GET")).toBe(false);
    expect(call({}, "POST", "/sign-in")).toBe(false);
  });
});

describe("web metrics (observability-spec §2.1: ever_ops_web_ttfb_seconds, ever_ops_glitchtip_*)", () => {
  it("route groups are the registry's closed set", () => {
    expect(routeGroup("web", "/")).toBe("public");
    expect(routeGroup("web", "/provider/sample-agency/catalog/agents")).toBe("provider");
    expect(routeGroup("web", "/console")).toBe("console");
    expect(routeGroup("web", "/console/queue/1")).toBe("console");
    expect(routeGroup("web", "/hello")).toBe("app");
    expect(routeGroup("admin", "/")).toBe("admin");
  });
  it("renders a cumulative histogram and the GlitchTip counters, registry names only", () => {
    const m = createMetrics({ app: "ever-ops-web", glitchtip: true });
    m.ttfb("provider", 0.02);
    m.ttfb("provider", 0.3);
    m.delivered(202);
    m.delivered(400); // a junk envelope from anyone: not GlitchTip being down
    m.delivered(503);
    const text = m.render();
    expect(text).toContain('ever_ops_web_ttfb_seconds_bucket{route_group="provider",le="0.025"} 1');
    expect(text).toContain('ever_ops_web_ttfb_seconds_bucket{route_group="provider",le="+Inf"} 2');
    expect(text).toContain('ever_ops_glitchtip_events_forwarded_total{app="ever-ops-web"} 1');
    expect(text).toContain('ever_ops_glitchtip_up{app="ever-ops-web"} 0');
    for (const line of text.split("\n").filter((l) => l && !l.startsWith("#")))
      expect(line.startsWith("ever_ops_")).toBe(true);
  });
  it("without a DSN there is no up gauge (GlitchTip is optional for self-hosters)", () => {
    expect(createMetrics({ app: "ever-ops-web", glitchtip: false }).render()).not.toContain(
      "ever_ops_glitchtip_up",
    );
  });
});

describe("OIDC sign-in hops (Ever ID, Rauthy)", async () => {
  const { OIDC_ROUTE, oidcCookieName, oidcHop, safeReturn } = await import("./oidc.mjs");
  const fakeApi = (handler) => {
    const calls = [];
    const api = async (method, path, opts) => {
      calls.push({ method, path, opts });
      return handler(method, path, opts);
    };
    return { api, calls };
  };
  const at = (path, { method = "GET", cookieHeader, api, kind = "web" } = {}) => {
    const url = new URL(path, "http://internal");
    return {
      method,
      path: url.pathname,
      url,
      cookieHeader,
      userAgent: "test-browser",
      ip: "1.2.3.4",
      kind,
      publicUrl: kind === "admin" ? "https://ops-admin.example" : "https://ops.example",
      sessionCookie: kind === "admin" ? "__Host-ops_admin" : "__Host-ops_web",
      api,
    };
  };
  const future = () => new Date(Date.now() + 30 * 86400 * 1000).toISOString();

  it("one attempt cookie per origin; __Host- only on https", () => {
    expect(oidcCookieName("web", "https://ops-app.ever.co")).toBe("__Host-ops_oidc");
    expect(oidcCookieName("admin", "https://ops-admin.ever.co")).toBe("__Host-ops_admin_oidc");
    expect(oidcCookieName("web", "http://localhost:3000")).toBe("ops_oidc");
    expect(OIDC_ROUTE.test("/v1/auth/oidc/ever_id/callback")).toBe(true);
    expect(OIDC_ROUTE.test("/v1/auth/oidc/ever_id/exchange")).toBe(false);
  });

  it("only GET on the two hop paths; everything else goes on to the proxy", async () => {
    const { api, calls } = fakeApi(() => ({ status: 200, json: {} }));
    expect(await oidcHop(at("/v1/auth/oidc/ever_id/authorize", { api }))).toBeNull();
    expect(await oidcHop(at("/v1/auth/oidc/ever_id/start", { api, method: "POST" }))).toBeNull();
    expect(await oidcHop(at("/v1/auth/oidc/Ever_ID/start", { api }))).toBeNull();
    expect(await oidcHop(at("/v1/me", { api }))).toBeNull();
    expect(calls).toEqual([]);
  });

  it("start: the API's sealed attempt goes into an HttpOnly cookie and the browser to the issuer", async () => {
    const { api, calls } = fakeApi(() => ({
      status: 200,
      json: {
        authorize_url: "https://auth.ever.co/oauth/v2/authorize?x=1",
        state_cookie: "n.ct",
        max_age_s: 600,
      },
    }));
    const hop = await oidcHop(at("/v1/auth/oidc/ever_id/start?return_to=/console", { api }));
    expect(hop.location).toBe("https://auth.ever.co/oauth/v2/authorize?x=1");
    expect(hop.cookies).toEqual([
      "__Host-ops_oidc=n.ct; Path=/; SameSite=Lax; HttpOnly; Secure; Max-Age=600",
    ]);
    expect(calls[0].method).toBe("POST");
    expect(calls[0].path).toBe("/v1/auth/oidc/ever_id/authorize");
    expect(calls[0].opts.body).toEqual({ origin: "web", return_to: "/console", reauth: false });
    // a foreign return path never reaches the API; step-up is passed on
    await oidcHop(at("/v1/auth/oidc/rauthy/start?return_to=//evil.example&reauth=1", { api }));
    expect(calls[1].path).toBe("/v1/auth/oidc/rauthy/authorize");
    expect(calls[1].opts.body).toEqual({ origin: "web", return_to: "/hello", reauth: true });
    // the staff origin asks for its own issuer list
    await oidcHop(at("/v1/auth/oidc/ever_id/start", { api, kind: "admin" }));
    expect(calls[2].opts.body.origin).toBe("admin");
  });

  it("start: an issuer that is not offered lands back on the sign-in page", async () => {
    const { api } = fakeApi(() => ({ status: 404, json: { code: "not_found" } }));
    const hop = await oidcHop(at("/v1/auth/oidc/rauthy/start", { api }));
    expect(hop.location).toBe("/?error=not_found");
    expect(hop.cookies).toEqual(["__Host-ops_oidc=; Path=/; SameSite=Lax; HttpOnly; Secure; Max-Age=0"]);
  });

  it("callback: exchanges with the attempt, clears it, then sets the session", async () => {
    const { api, calls } = fakeApi(() => ({
      status: 200,
      json: { session: { token: "ops_sess_x", expires_at: future() }, return_to: "/console" },
    }));
    const hop = await oidcHop(
      at("/v1/auth/oidc/ever_id/callback?code=c&state=s", {
        api,
        cookieHeader: "ops_oidc=planted; __Host-ops_oidc=n.ct",
      }),
    );
    expect(calls[0].path).toBe("/v1/auth/oidc/ever_id/exchange");
    expect(calls[0].opts.body).toEqual({ origin: "web", code: "c", state: "s", state_cookie: "n.ct" });
    expect(calls[0].opts.userAgent).toBe("test-browser");
    expect(hop.location).toBe("/console");
    expect(hop.cookies[0]).toBe("__Host-ops_oidc=; Path=/; SameSite=Lax; HttpOnly; Secure; Max-Age=0");
    expect(hop.cookies[1]).toMatch(
      /^__Host-ops_web=ops_sess_x; Path=\/; SameSite=Lax; HttpOnly; Secure; Max-Age=\d+$/,
    );
    expect(hop.session).toBe("ops_sess_x");
  });

  it("callback: refusals land on the sign-in page with their code and never set a session", async () => {
    const { api, calls } = fakeApi(() => ({ status: 409, json: { code: "identity_link_conflict" } }));
    const cases = [
      // no attempt cookie, or only one a sibling subdomain could plant (no __Host- prefix on https)
      ["/v1/auth/oidc/ever_id/callback?code=c&state=s", undefined, "/?error=oidc_state_invalid"],
      ["/v1/auth/oidc/ever_id/callback?code=c&state=s", "ops_oidc=planted", "/?error=oidc_state_invalid"],
      ["/v1/auth/oidc/ever_id/callback?state=s", "__Host-ops_oidc=n.ct", "/?error=oidc_state_invalid"],
      // the issuer's own refusal
      [
        "/v1/auth/oidc/ever_id/callback?error=access_denied&state=s",
        "__Host-ops_oidc=n.ct",
        "/?error=oidc_denied",
      ],
      ["/v1/auth/oidc/ever_id/callback?error=server_error", "__Host-ops_oidc=n.ct", "/?error=oidc_failed"],
    ];
    for (const [path, cookieHeader, location] of cases) {
      const hop = await oidcHop(at(path, { api, cookieHeader }));
      expect(hop.location).toBe(location);
      expect(hop.cookies).toHaveLength(1);
      expect(hop.session).toBeUndefined();
    }
    expect(calls).toEqual([]);
    const hop = await oidcHop(
      at("/v1/auth/oidc/ever_id/callback?code=c&state=s", { api, cookieHeader: "__Host-ops_oidc=n.ct" }),
    );
    expect(hop.location).toBe("/?error=identity_link_conflict");
    expect(hop.session).toBeUndefined();
  });

  it("an unreachable API lands on the sign-in page, attempt cleared", async () => {
    const { api } = fakeApi(() => {
      throw new Error("connect ECONNREFUSED");
    });
    const start = await oidcHop(at("/v1/auth/oidc/ever_id/start", { api }));
    expect(start.location).toBe("/?error=upstream_unavailable");
    const back = await oidcHop(
      at("/v1/auth/oidc/ever_id/callback?code=c&state=s", { api, cookieHeader: "__Host-ops_oidc=n.ct" }),
    );
    expect(back.location).toBe("/?error=upstream_unavailable");
    expect(back.cookies).toHaveLength(1);
    expect(back.session).toBeUndefined();
  });

  it("return paths stay on this origin", () => {
    expect(safeReturn("/console?x=1")).toBe("/console?x=1");
    for (const bad of [
      "//evil.example",
      "/\\evil.example",
      "https://evil.example",
      "/a\nb",
      "",
      null,
      undefined,
    ])
      expect(safeReturn(bad)).toBe("/hello");
  });
});
