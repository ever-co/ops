// SPDX-License-Identifier: Apache-2.0
// The proxy and the pages against a real server: what happens behind it when a browser goes away.
import { once } from "node:events";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { createServer, request } from "node:http";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterAll, afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import { startServer } from "./serve.mjs";

/** The app's built handler: `/live` streams until someone cancels it, `/waits` answers only when told to stop. */
const ENTRY = `
const seen = (globalThis.__serveTest = { cancelled: 0, aborted: 0 });
export default {
  async fetch(request) {
    const { pathname } = new URL(request.url);
    if (pathname === "/live") {
      const body = new ReadableStream({
        start: (c) => c.enqueue(new TextEncoder().encode("first")),
        cancel: () => { seen.cancelled += 1; },
      });
      return new Response(body, { headers: { "content-type": "text/plain" } });
    }
    if (pathname === "/waits") {
      await new Promise((ok) => request.signal.addEventListener("abort", ok));
      seen.aborted += 1;
      return new Response("late", { headers: { "content-type": "text/plain" } });
    }
    return new Response("page", { headers: { "content-type": "text/plain" } });
  },
};
`;

const ENV = {
  EVER_OPS_BIND: "127.0.0.1",
  EVER_OPS_WEB_PORT: "0",
  EVER_OPS_WEB_METRICS_PORT: "off",
  EVER_OPS_PUBLIC_URL: "http://127.0.0.1",
};

describe("a browser that goes away (the API and the app stop working for it)", () => {
  let appDir;
  let api;
  let web;
  let errors;
  /** What the API saw: one entry per request; `closed` once its connection ended before the answer did, `done` after it. */
  let calls;

  beforeAll(async () => {
    appDir = mkdtempSync(join(tmpdir(), "ever-ops-serve-"));
    mkdirSync(join(appDir, "dist", "server"), { recursive: true });
    writeFileSync(join(appDir, "package.json"), '{ "type": "module" }');
    writeFileSync(join(appDir, "dist", "server", "entry-server.js"), ENTRY);

    api = createServer((req, res) => {
      const call = { path: req.url, closed: false, done: false };
      calls.push(call);
      res.on("close", () => {
        call.closed = !res.writableFinished;
        call.done = res.writableFinished;
      });
      if (req.url.startsWith("/v1/write")) return setTimeout(() => res.end("written"), 300);
      if (req.url.startsWith("/v1/silent")) return;
      if (req.url.startsWith("/v1/done")) return res.end("done");
      res.writeHead(200, { "content-type": "text/event-stream" });
      res.write("event: hello\n\n");
      if (req.url.startsWith("/v1/breaks")) setTimeout(() => res.destroy(), 50);
    });
    api.listen(0, "127.0.0.1");
    await once(api, "listening");

    for (const [name, value] of Object.entries(ENV)) vi.stubEnv(name, value);
    vi.stubEnv("EVER_OPS_API_URL", `http://127.0.0.1:${api.address().port}`);
    vi.spyOn(console, "log").mockImplementation(() => {});
    vi.spyOn(console, "warn").mockImplementation(() => {});
    web = await startServer({ appDir, kind: "web", service: "ever-ops-web" });
  });

  beforeEach(() => {
    calls = [];
    errors = vi.spyOn(console, "error").mockImplementation(() => {});
  });

  afterEach(() => errors.mockRestore());

  afterAll(async () => {
    for (const server of [web, api]) {
      server?.closeAllConnections();
      if (server) await new Promise((ok) => server.close(ok));
    }
    vi.unstubAllEnvs();
    vi.restoreAllMocks();
    rmSync(appDir, { recursive: true, force: true });
  });

  /** A browser's request; `answer` settles with the response head, `ended` with how the body finished. */
  function browse(path, method = "GET") {
    const req = request({ host: "127.0.0.1", port: web.address().port, path, method });
    req.on("error", () => {});
    const answer = once(req, "response").then(([res]) => res);
    answer.catch(() => {});
    req.end(method === "POST" ? "{}" : undefined);
    return { req, answer };
  }

  const soon = (check) => vi.waitFor(check, { timeout: 3000, interval: 20 });

  it("closing a live stream closes the API's connection too", async () => {
    const { req, answer } = browse("/rt/sse?topics=org:o:hours");
    const res = await answer;
    await once(res, "data");
    expect(calls).toEqual([{ path: "/rt/sse?topics=org:o:hours", closed: false, done: false }]);

    res.on("error", () => {});
    req.destroy();

    await soon(() => expect(calls[0].closed).toBe(true));
    expect(errors, "a closed tab is not a failure").not.toHaveBeenCalled();
  });

  it("closing before the API has answered closes the API's connection too", async () => {
    const { req } = browse("/v1/silent");
    await soon(() => expect(calls).toHaveLength(1));

    req.destroy();

    await soon(() => expect(calls[0].closed).toBe(true));
    expect(errors, "a closed tab is not a failure").not.toHaveBeenCalled();
  });

  it("a stream somebody still reads stays open, next to one that was closed", async () => {
    const staying = browse("/rt/sse?topics=a");
    const stayingRes = await staying.answer;
    await once(stayingRes, "data");
    const leaving = browse("/rt/sse?topics=b");
    const leavingRes = await leaving.answer;
    await once(leavingRes, "data");

    leavingRes.on("error", () => {});
    leaving.req.destroy();

    await soon(() => expect(calls[1].closed).toBe(true));
    expect(calls[0].closed).toBe(false);
    stayingRes.on("error", () => {});
    staying.req.destroy();
    await soon(() => expect(calls[0].closed).toBe(true));
  });

  it("a complete answer arrives whole and is not cancelled", async () => {
    const { answer } = browse("/v1/done");
    const res = await answer;
    let body = "";
    for await (const chunk of res) body += chunk;
    expect([res.statusCode, body]).toEqual([200, "done"]);
    await soon(() => expect(calls).toEqual([{ path: "/v1/done", closed: false, done: true }]));
    expect(errors).not.toHaveBeenCalled();
  });

  it("a write already sent is finished, even when the browser does not wait for the answer", async () => {
    const { req } = browse("/v1/write", "POST");
    await soon(() => expect(calls).toHaveLength(1));
    req.destroy();
    await soon(() => expect(calls[0].done || calls[0].closed).toBe(true));
    expect(calls).toEqual([{ path: "/v1/write", closed: false, done: true }]);
    expect(errors).not.toHaveBeenCalled();
  });

  it("the live answer to a write ends with the browser like any other stream", async () => {
    const { req, answer } = browse("/mcp", "POST");
    const res = await answer;
    await once(res, "data");
    res.on("error", () => {});
    req.destroy();
    await soon(() => expect(calls[0].closed).toBe(true));
    expect(errors).not.toHaveBeenCalled();
  });

  it("an answer the API breaks off ends the browser's too, and the server goes on", async () => {
    const { answer } = browse("/v1/breaks");
    const res = await answer;
    await expect(
      (async () => {
        for await (const _ of res);
      })(),
    ).rejects.toThrow("aborted");
    await soon(() => expect(errors).toHaveBeenCalledTimes(1));

    const next = await browse("/healthz").answer;
    expect(next.statusCode).toBe(200);
    next.resume();
  });

  it("closing a page that is still streaming cancels it in the app", async () => {
    const { req, answer } = browse("/live");
    const res = await answer;
    await once(res, "data");
    res.on("error", () => {});
    req.destroy();
    await soon(() => expect(globalThis.__serveTest.cancelled).toBe(1));
    expect(errors).not.toHaveBeenCalled();
  });

  it("closing a page that is still being made tells the app", async () => {
    const { req } = browse("/waits");
    await new Promise((ok) => setTimeout(ok, 100));
    expect(globalThis.__serveTest.aborted).toBe(0);
    req.destroy();
    await soon(() => expect(globalThis.__serveTest.aborted).toBe(1));
    expect(errors).not.toHaveBeenCalled();
  });
});
