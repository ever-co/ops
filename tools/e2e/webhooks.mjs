#!/usr/bin/env node
// SPDX-License-Identifier: Apache-2.0
// Outbound webhooks on a RUNNING Ever Ops (api-spec §5.5, §5A.1, §10) — over HTTP only, with a
// known-bad control for every rule, on the demo scenario (`ever-ops-admin seed --set demo`):
//
//   the acme owner registers an endpoint on the sink (plain http, cloud metadata, an internal name, a member and a
//   key without webhooks:manage refused) and one whose host does not resolve; demo-agency registers its own (a
//   customer event refused) → a test event, Bolt #1 paused by the customer, ACME-03 held and released by staff →
//   the sink receives every event with Standard Webhooks headers that verify against the right secret (and not
//   against the other one), the provider's slug in the payload; the unresolvable endpoint is retrying; a disabled
//   endpoint takes no test.
//
// The instance needs EVER_OPS_CONNECTORS_KEK, EVER_OPS_WEBHOOKS_ALLOW_HOSTS=<the sink's host> and a CA it trusts for the
// sink (SSL_CERT_FILE); the sink is tools/e2e/webhook-sink.mjs on the stack's network.
//
// Usage: node tools/e2e/webhooks.mjs --base http://127.0.0.1:3000 --mailpit http://127.0.0.1:8025 \
//          --hook https://hook-sink:8443 --sink http://127.0.0.1:8080
import { createHmac } from "node:crypto";

const args = Object.fromEntries(
  process.argv
    .slice(2)
    .reduce((acc, a, i, all) => (a.startsWith("--") ? acc.concat([[a.slice(2), all[i + 1]]]) : acc), []),
);
const BASE = args.base ?? "http://127.0.0.1:3000";
const MAIL = args.mailpit ?? "http://127.0.0.1:8025";
const HOOK = args.hook ?? "https://hook-sink:8443";
const SINK = args.sink ?? "http://127.0.0.1:8080";
const STAFF = args.staff ?? "owner@smoke.example.test";
const run = Date.now().toString(36);

const ok = (m) => console.log(`ok   ${m}`);
const die = (m) => {
  console.error(`FAIL ${m}`);
  process.exit(1);
};

async function call(method, path, { bearer, body, headers = {} } = {}) {
  const h = { accept: "application/json", ...headers };
  if (bearer) h.authorization = `Bearer ${bearer}`;
  if (body !== undefined) h["content-type"] = "application/json";
  const r = await fetch(`${BASE}${path}`, {
    method,
    headers: h,
    body: body === undefined ? undefined : JSON.stringify(body),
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

const fieldCode = (j) => j?.errors?.[0]?.code;
const idem = () => ({ "idempotency-key": `e2e-${run}-${Math.random().toString(36).slice(2, 12)}` });
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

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
  const step = Math.floor(Date.now() / 1000 / 30);
  const msg = Buffer.alloc(8);
  msg.writeBigUInt64BE(BigInt(step));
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

/** Standard Webhooks: `v1,<base64 HMAC-SHA256(key, "{id}.{ts}.{body}")>`, the key = base64 after `whsec_`. */
function verifies(secret, d) {
  const h = d.headers;
  const key = Buffer.from(secret.replace(/^whsec_/, ""), "base64");
  const mac = createHmac("sha256", key)
    .update(`${h["webhook-id"]}.${h["webhook-timestamp"]}.${d.body}`)
    .digest("base64");
  const fresh = Math.abs(Date.now() / 1000 - Number(h["webhook-timestamp"])) < 300;
  return fresh && (h["webhook-signature"] ?? "").split(" ").includes(`v1,${mac}`);
}

// ── 0. the stack ─────────────────────────────────────────────────────────────────────────────────
const meta = await expect("GET /v1/meta", 200, call("GET", "/v1/meta"));
ok(`Ever Ops build ${meta.build} (marker), commerce: ${meta.commerce}`);
const owner = await signIn("owner@acme.example.test");
const member = await signIn("member@acme.example.test");
const agency = await signIn("owner@demo-agency.example.test");
await factor(agency, "/v1/provider/2fa");
const staff = await signIn(STAFF, "admin");
await factor(staff, "/v1/staff/2fa");
const me = await expect("acme me", 200, call("GET", "/v1/client/me", { bearer: owner }));
const acme = me.memberships.find((m) => m.name.startsWith("Acme")).org_id;
const list = await expect(
  "acme engagements",
  200,
  call("GET", `/v1/client/orgs/${acme}/engagements`, { bearer: owner }),
);
const eng = Object.fromEntries(list.items.map((e) => [e.code, e.id]));
const instanceOf = async (code) =>
  (await expect(code, 200, call("GET", `/v1/client/engagements/${eng[code]}`, { bearer: owner })))
    .instances[0].id;
const bolt1 = await instanceOf("ACME-01");
const readKey = (
  await expect(
    "a key without webhooks:manage",
    201,
    call("POST", `/v1/client/orgs/${acme}/api-keys`, {
      bearer: owner,
      headers: idem(),
      body: { name: `e2e-${run}`, scopes: ["instances:read"] },
    }),
  )
).key;
ok("signed in: acme owner and member, demo-agency owner, the staff owner (factors presented)");

// ── 1. registration ──────────────────────────────────────────────────────────────────────────────
const endpoints = `/v1/client/orgs/${acme}/webhook-endpoints`;
const created = await expect(
  "the acme owner registers an endpoint",
  201,
  call("POST", endpoints, {
    bearer: owner,
    headers: idem(),
    body: { url: `${HOOK}/acme`, events: ["instance.state_changed", "approval.decided"] },
  }),
);
const secret = created.secret;
if (!secret?.startsWith("whsec_")) die(`no secret: ${JSON.stringify(created)}`);
for (const [url, code, what] of [
  ["http://hook-sink:8080/acme", "https_required", "plain http"],
  ["https://169.254.169.254/latest/meta-data", "not_public", "cloud metadata"],
  ["https://postgres/x", "not_public", "an internal name"],
]) {
  const r = await call("POST", endpoints, {
    bearer: owner,
    headers: idem(),
    body: { url, events: ["approval.decided"] },
  });
  if (r.status !== 422 || fieldCode(r.json) !== code)
    die(`${what} (control): ${r.status} ${JSON.stringify(r.json)}`);
}
await expect("a member (control)", 403, call("GET", endpoints, { bearer: member }), "forbidden");
await expect(
  "a key without webhooks:manage (control)",
  403,
  call("GET", endpoints, { bearer: readKey }),
  "scope_missing",
);
const nowhere = await expect(
  "a host that does not resolve yet",
  201,
  call("POST", endpoints, {
    bearer: owner,
    headers: idem(),
    body: { url: `https://nowhere-${run}.example.test/hook`, events: ["instance.state_changed"] },
  }),
);
const pendpoints = "/v1/provider/demo-agency/webhook-endpoints";
const pcreated = await expect(
  "demo-agency registers an endpoint",
  201,
  call("POST", pendpoints, {
    bearer: agency,
    headers: idem(),
    body: { url: `${HOOK}/agency`, events: ["engagement.state_changed"] },
  }),
);
await expect(
  "a customer event on a provider endpoint (control)",
  422,
  call("POST", pendpoints, {
    bearer: agency,
    headers: idem(),
    body: { url: `${HOOK}/agency2`, events: ["approval.decided"] },
  }),
  "validation",
);
ok(
  "endpoints registered, secrets shown once (http, metadata, internal name, member, key, foreign event refused)",
);

// ── 2. events ────────────────────────────────────────────────────────────────────────────────────
await expect("a test event", 202, call("POST", `${endpoints}/${created.id}/test`, { bearer: owner }));
await expect(
  "Bolt #1 paused",
  202,
  call("POST", `/v1/client/instances/${bolt1}/pause`, { bearer: owner, headers: idem(), body: {} }),
);
for (const verb of ["suspend", "resume"]) {
  await expect(
    `staff ${verb} ACME-03`,
    200,
    call("POST", `/v1/staff/engagements/${eng["ACME-03"]}/${verb}`, {
      bearer: staff,
      headers: idem(),
      body: { reason: `webhooks e2e ${run}` },
    }),
  );
}
let got = [];
for (let i = 0; i < 60; i++) {
  got = await (await fetch(`${SINK}/`)).json();
  const acmeN = got.filter((d) => d.path === "/acme").length;
  const agencyN = got.filter((d) => d.path === "/agency").length;
  if (acmeN >= 4 && agencyN >= 2) break;
  await sleep(1000);
}
const toAcme = got.filter((d) => d.path === "/acme");
const toAgency = got.filter((d) => d.path === "/agency");
if (toAcme.length < 4 || toAgency.length < 2)
  die(
    `the sink received ${toAcme.length} customer and ${toAgency.length} provider deliveries: ${JSON.stringify(got)}`,
  );
for (const d of toAcme)
  if (!verifies(secret, d)) die(`a customer delivery does not verify: ${JSON.stringify(d)}`);
for (const d of toAgency)
  if (!verifies(pcreated.secret, d)) die(`a provider delivery does not verify: ${JSON.stringify(d)}`);
if (verifies(pcreated.secret, toAcme[0])) die("another endpoint's secret verifies a delivery (control)");
const bodies = toAcme.map((d) => JSON.parse(d.body));
const types = bodies.map((b) => b.type).sort();
if (!types.includes("webhook.test") || types.filter((t) => t === "instance.state_changed").length < 3)
  die(`customer events: ${types}`);
const pause =
  bodies.find((b) => b.type === "instance.state_changed" && b.data.instance_id === bolt1)?.data ?? {};
if (pause.provider !== "demo-agency" || "provider_id" in pause || pause.by !== "client")
  die(`the pause event: ${JSON.stringify(pause)}`);
const pbodies = toAgency.map((d) => JSON.parse(d.body));
const states = pbodies.filter((b) => b.type === "engagement.state_changed").map((b) => b.data.state);
if (!states.includes("paused") || !states.includes("active"))
  die(`provider events: ${JSON.stringify(pbodies)}`);
if (new Set(got.map((d) => d.headers["webhook-id"])).size !== got.length)
  die("a webhook-id repeats across events");
ok(
  `the sink received ${toAcme.length} customer (test, Bolt #1 paused, ACME-03 held and released) and ${toAgency.length} provider deliveries; every signature verifies with its own secret only; data.provider = demo-agency`,
);

// ── 3. the delivery log, the unresolvable host, disabling ────────────────────────────────────────
const logged = await expect(
  "the delivery log",
  200,
  call("GET", `${endpoints}/${created.id}/deliveries`, { bearer: owner }),
);
if (!logged.items.length || !logged.items.every((d) => d.state === "delivered" && d.last_status === 204))
  die(`log: ${JSON.stringify(logged)}`);
let retrying = null;
for (let i = 0; i < 30 && !retrying; i++) {
  const l = await expect("log", 200, call("GET", `${endpoints}/${nowhere.id}/deliveries`, { bearer: owner }));
  retrying = l.items.find((d) => d.state === "retrying");
  if (!retrying) await sleep(1000);
}
if (!retrying?.last_error?.includes("does not resolve") || !retrying.next_attempt_at)
  die(`the unresolvable host: ${JSON.stringify(retrying)}`);
await expect("disable", 204, call("DELETE", `${endpoints}/${created.id}`, { bearer: owner }));
await expect(
  "a test on a disabled endpoint (control)",
  409,
  call("POST", `${endpoints}/${created.id}/test`, { bearer: owner }),
  "invalid_state",
);
ok(
  `delivery log: ${logged.items.length} delivered (204); the unresolvable host retrying (next ${retrying.next_attempt_at}); disabled endpoint refuses a test`,
);
console.log("webhooks e2e: all green");
