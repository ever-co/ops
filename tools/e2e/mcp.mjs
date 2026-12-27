#!/usr/bin/env node
// SPDX-License-Identifier: Apache-2.0
// MCP on a RUNNING Ever Ops (api-spec §1.11, §11) — `POST /mcp` through the web app's same-origin
// proxy, JSON-RPC 2.0, with a known-bad control for every rule, on the demo scenario (`ever-ops-admin seed --set demo`):
//
//   an anonymous client initialises, lists the 8 public read tools and reads the providers and an agent (a parse
//   error, a path in a slug and a provider tool refused) → demo-agency's key with provider.catalog.write lists its own
//   agent definitions (another provider's definition refused, a key without the scope offered no catalogue tool) → a
//   customer key is refused.
//
// Usage: node tools/e2e/mcp.mjs --base http://127.0.0.1:3000 --mailpit http://127.0.0.1:8025
import { createHmac } from "node:crypto";

const args = Object.fromEntries(
  process.argv
    .slice(2)
    .reduce((acc, a, i, all) => (a.startsWith("--") ? acc.concat([[a.slice(2), all[i + 1]]]) : acc), []),
);
const BASE = args.base ?? "http://127.0.0.1:3000";
const MAIL = args.mailpit ?? "http://127.0.0.1:8025";
const run = Date.now().toString(36);

const ok = (m) => console.log(`ok   ${m}`);
const die = (m) => {
  console.error(`FAIL ${m}`);
  process.exit(1);
};
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

async function call(method, path, { bearer, body, raw, headers = {} } = {}) {
  const h = { accept: "application/json", ...headers };
  if (bearer) h.authorization = `Bearer ${bearer}`;
  if (body !== undefined || raw !== undefined) h["content-type"] = "application/json";
  const r = await fetch(`${BASE}${path}`, {
    method,
    headers: h,
    body: raw ?? (body === undefined ? undefined : JSON.stringify(body)),
  });
  const text = await r.text();
  let json = null;
  try {
    json = text ? JSON.parse(text) : null;
  } catch {
    json = { raw: text };
  }
  return { status: r.status, json };
}

async function expect(what, status, p, code) {
  const r = await p;
  if (r.status !== status || (code && r.json?.code !== code))
    die(`${what}: expected ${status}${code ? ` ${code}` : ""}, got ${r.status} ${JSON.stringify(r.json)}`);
  return r.json;
}

const idem = () => ({ "idempotency-key": `e2e-${run}-${Math.random().toString(36).slice(2, 12)}` });
let rpcId = 0;
const rpc = (method, params, bearer) =>
  call("POST", "/mcp", { bearer, body: { jsonrpc: "2.0", id: ++rpcId, method, params } });

async function mailMatch(to, re) {
  for (let i = 0; i < 30; i++) {
    const s = await (await fetch(`${MAIL}/api/v1/search?query=${encodeURIComponent(`to:${to}`)}`)).json();
    for (const m of s.messages ?? []) {
      const t = (await (await fetch(`${MAIL}/api/v1/message/${m.ID}`)).json()).Text ?? "";
      const hit = t.match(re);
      if (hit) return hit[1];
    }
    await sleep(1000);
  }
  die(`no mail to ${to} matching ${re}`);
}

function base32Decode(s) {
  const alphabet = "ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
  let bits = "";
  for (const c of s.replace(/=+$/, "").toUpperCase())
    bits += alphabet.indexOf(c).toString(2).padStart(5, "0");
  const out = [];
  for (let i = 0; i + 8 <= bits.length; i += 8) out.push(Number.parseInt(bits.slice(i, i + 8), 2));
  return Buffer.from(out);
}

function totp(secret) {
  const msg = Buffer.alloc(8);
  msg.writeBigUInt64BE(BigInt(Math.floor(Date.now() / 1000 / 30)));
  const h = createHmac("sha1", base32Decode(secret)).update(msg).digest();
  const o = h[h.length - 1] & 0xf;
  const n = ((h[o] & 0x7f) << 24) | (h[o + 1] << 16) | (h[o + 2] << 8) | h[o + 3];
  return String(n % 1_000_000).padStart(6, "0");
}

async function signIn(email, origin = "web") {
  await expect(
    `magic link for ${email}`,
    202,
    call("POST", "/v1/auth/magic-link", { body: { email, origin } }),
  );
  const token = await mailMatch(email, /token=(ops_ml_[A-Za-z0-9_-]+)/);
  const r = await expect(
    `redeem for ${email}`,
    200,
    call("POST", "/v1/auth/magic-link/redeem", { body: { token, origin } }),
  );
  return r.session.token;
}

async function factor(session, prefix) {
  const e = await call("POST", `${prefix}/enrol`, { bearer: session });
  if (e.status !== 200) die(`enrol: ${e.status} ${JSON.stringify(e.json)}`);
  await expect(
    "confirm",
    200,
    call("POST", `${prefix}/confirm`, { bearer: session, body: { code: totp(e.json.secret) } }),
  );
}

// ── 0. the stack ─────────────────────────────────────────────────────────────────────────────────
const meta = await expect("GET /v1/meta", 200, call("GET", "/v1/meta"));
ok(`Ever Ops build ${meta.build} (marker), commerce: ${meta.commerce}`);

// ── 1. anonymous: the public read tools ──────────────────────────────────────────────────────────
const init = await rpc("initialize", {
  protocolVersion: "2025-06-18",
  capabilities: {},
  clientInfo: { name: "e2e", version: "1" },
});
if (init.json?.result?.protocolVersion !== "2025-06-18" || init.json.result.serverInfo?.name !== "ever-ops")
  die(`initialize: ${JSON.stringify(init.json)}`);
const note = await call("POST", "/mcp", { body: { jsonrpc: "2.0", method: "notifications/initialized" } });
if (note.status !== 202) die(`a notification: ${note.status}`);
const tools = (await rpc("tools/list", {})).json?.result?.tools?.map((t) => t.name) ?? [];
if (tools.length !== 8 || tools.some((t) => t.startsWith("catalog_"))) die(`public tools: ${tools}`);
const providers = (await rpc("tools/call", { name: "list_providers", arguments: {} })).json?.result;
const slugs = providers?.structuredContent?.items?.map((p) => p.slug) ?? [];
if (!slugs.includes("demo-agency")) die(`providers: ${JSON.stringify(providers)}`);
const agents = (await rpc("tools/call", { name: "list_agents", arguments: { provider: "demo-agency" } })).json
  ?.result;
const first = agents?.structuredContent?.items?.[0]?.slug;
if (!first) die(`agents: ${JSON.stringify(agents)}`);
const agent = (await rpc("tools/call", { name: "get_agent", arguments: { slug: first } })).json?.result;
if (agent?.isError || agent?.structuredContent?.slug !== first) die(`get_agent: ${JSON.stringify(agent)}`);
const parse = await call("POST", "/mcp", { raw: "{not json" });
if (parse.status !== 400 || parse.json?.error?.code !== -32700)
  die(`a parse error (control): ${JSON.stringify(parse)}`);
for (const [params, what] of [
  [{ name: "get_agent", arguments: { slug: "../../v1/staff/me" } }, "a path in a slug"],
  [{ name: "catalog_list", arguments: { kind: "agents" } }, "a provider tool without a key"],
]) {
  const r = await rpc("tools/call", params);
  if (r.json?.error?.code !== -32602) die(`${what} (control): ${JSON.stringify(r.json)}`);
}
ok(
  `anonymous: initialised (2025-06-18), 8 public tools, ${slugs.length} providers, demo-agency's agent ${first} read (parse error 400, a path in a slug and a provider tool refused)`,
);

// ── 2. keys ──────────────────────────────────────────────────────────────────────────────────────
const agency = await signIn("owner@demo-agency.example.test");
await factor(agency, "/v1/provider/2fa");
const pkey = async (scopes) =>
  (
    await expect(
      "a provider key",
      201,
      call("POST", "/v1/provider/demo-agency/api-keys", {
        bearer: agency,
        headers: idem(),
        body: { name: `mcp-${run}`, scopes },
      }),
    )
  ).key;
const writer = await pkey(["provider.catalog.write"]);
const reader = await pkey(["provider.engagements.read"]);
const withCatalog = (await rpc("tools/list", {}, writer)).json?.result?.tools?.map((t) => t.name) ?? [];
const without = (await rpc("tools/list", {}, reader)).json?.result?.tools?.map((t) => t.name) ?? [];
if (!withCatalog.includes("catalog_list") || without.some((t) => t.startsWith("catalog_")))
  die(`tools by scope: ${withCatalog} / ${without}`);
const own = (await rpc("tools/call", { name: "catalog_list", arguments: { kind: "agents" } }, writer)).json
  ?.result;
const ownSlugs = own?.structuredContent?.items?.map((a) => a.slug) ?? [];
if (own?.isError || !ownSlugs.includes(first)) die(`own definitions: ${JSON.stringify(own)}`);
const sampleAgency = (
  await rpc("tools/call", { name: "list_agents", arguments: { provider: "sample-agency" } })
).json?.result?.structuredContent?.items?.[0]?.slug;
if (sampleAgency) {
  const foreign = (
    await rpc(
      "tools/call",
      { name: "catalog_get", arguments: { kind: "agents", slug: sampleAgency } },
      writer,
    )
  ).json?.result;
  if (!foreign?.isError) die(`another provider's definition (control): ${JSON.stringify(foreign)}`);
}
const owner = await signIn("owner@acme.example.test");
const me = await expect("acme me", 200, call("GET", "/v1/client/me", { bearer: owner }));
const acme = me.memberships.find((m) => m.name.startsWith("Acme")).org_id;
const ckey = (
  await expect(
    "a customer key",
    201,
    call("POST", `/v1/client/orgs/${acme}/api-keys`, {
      bearer: owner,
      headers: idem(),
      body: { name: `e2e-${run}`, scopes: ["engagements:read"] },
    }),
  )
).key;
await expect("a customer key (control)", 403, rpc("tools/list", {}, ckey), "mcp_credential");
ok(
  `demo-agency's key lists its own ${ownSlugs.length} agent definitions (another provider's refused; a key without the scope offered none); a customer key refused`,
);
console.log("mcp e2e: all green");
