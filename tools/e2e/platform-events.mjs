#!/usr/bin/env node
// SPDX-License-Identifier: Apache-2.0
// Ever One's events in on a RUNNING Ever Ops (api-spec §8A, provisioning-spec §2A.4) —
// over HTTP only, with a known-bad control for every rule, on the demo scenario (`ever-ops-admin seed --set demo`):
//
//   staff requests a new instance for ACME-01 (Bolt) → the worker provisions it on the in-process platform fake and
//   pulls the fake's events → Ever One (played here) pushes `machine.identity_issued` with the serial → the instance
//   is `enrolling` with that serial; `machine.destroyed` → `archiving`, seen by the customer too. Refused: no token,
//   a wrong token, a malformed event, another tenant's instance (state untouched), the route through the public web
//   origin; a redelivery stores nothing.
//
// The instance needs EVER_OPS_EVER_ONE=fake (the in-process Provisioner), EVER_OPS_EVER_ONE_EVENTS_TOKEN, and the api
// role's port published for this script (the route is cluster-only: it is not under /v1, so the web proxy never
// forwards it).
//
// Usage: node tools/e2e/platform-events.mjs --base http://127.0.0.1:3000 --api http://127.0.0.1:18080 \
//          --mailpit http://127.0.0.1:8025 --token <EVER_OPS_EVER_ONE_EVENTS_TOKEN>
import { createHmac, createPrivateKey, generateKeyPairSync, sign } from "node:crypto";
import { readFileSync } from "node:fs";

const args = Object.fromEntries(
  process.argv
    .slice(2)
    .reduce((acc, a, i, all) => (a.startsWith("--") ? acc.concat([[a.slice(2), all[i + 1]]]) : acc), []),
);
const BASE = args.base ?? "http://127.0.0.1:3000";
const API = args.api ?? "http://127.0.0.1:18080";
const MAIL = args.mailpit ?? "http://127.0.0.1:8025";
const TOKEN = args.token ?? die("--token is required");
const KEY = createPrivateKey(readFileSync(args.key ?? die("--key is required")));
const STAFF = args.staff ?? "owner@smoke.example.test";
const run = Date.now().toString(36);

function ok(m) {
  console.log(`ok   ${m}`);
}
function die(m) {
  console.error(`FAIL ${m}`);
  process.exit(1);
}

async function call(method, path, { bearer, body, headers = {}, base = BASE } = {}) {
  const h = { accept: "application/json", ...headers };
  if (bearer) h.authorization = `Bearer ${bearer}`;
  if (body !== undefined) h["content-type"] = "application/json";
  const r = await fetch(`${base}${path}`, {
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

const idem = () => ({ "idempotency-key": `e2e-${run}-${Math.random().toString(36).slice(2, 12)}` });

async function mailMatch(to, re) {
  for (let i = 0; i < 30; i++) {
    const s = await (await fetch(`${MAIL}/api/v1/search?query=${encodeURIComponent(`to:${to}`)}`)).json();
    for (const m of s.messages ?? []) {
      const t = (await (await fetch(`${MAIL}/api/v1/message/${m.ID}`)).json()).Text ?? "";
      const hit = t.match(re);
      if (hit) return hit[1];
    }
    await new Promise((r) => setTimeout(r, 1000));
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

async function until(what, f, tries = 60) {
  for (let i = 0; i < tries; i++) {
    const v = await f();
    if (v) return v;
    await new Promise((r) => setTimeout(r, 1000));
  }
  die(`${what}: never happened`);
}

/** A push as Ever One sends it: the bearer token and an Ed25519 signature over "<timestamp>.<body>". */
async function push(
  event,
  { token = TOKEN, key = KEY, base = API, ts = Math.floor(Date.now() / 1000) } = {},
) {
  const body = JSON.stringify(event);
  const headers = { accept: "application/json", "content-type": "application/json" };
  if (token) headers.authorization = `Bearer ${token}`;
  if (key) {
    headers["ever-one-timestamp"] = String(ts);
    headers["ever-one-signature"] =
      `ed25519=${sign(null, Buffer.from(`${ts}.${body}`), key).toString("base64")}`;
  }
  const r = await fetch(`${base}/internal/platform-events`, { method: "POST", headers, body });
  const text = await r.text();
  let json = null;
  try {
    json = text ? JSON.parse(text) : null;
  } catch {
    json = { raw: text };
  }
  return { status: r.status, json };
}

function event(id, type, { machine, instance, tenant, client, data = {}, at = new Date() }) {
  return {
    id: `${id}-${run}`,
    type,
    at: at.toISOString(),
    machine_id: machine ?? null,
    instance_id: instance ?? null,
    tenant_id: tenant,
    client_id: client ?? null,
    labels: {},
    data,
  };
}

// ── 0. the stack ─────────────────────────────────────────────────────────────────────────────────
const meta = await expect("GET /v1/meta", 200, call("GET", "/v1/meta"));
ok(`Ever Ops build ${meta.build} (marker), commerce: ${meta.commerce}`);
const owner = await signIn("owner@acme.example.test");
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
const providers = await expect("staff providers", 200, call("GET", "/v1/staff/providers", { bearer: staff }));
const providerId = Object.fromEntries(providers.items.map((p) => [p.slug, p.id]));
const demo = providerId["demo-agency"] ?? die(`no demo-agency in ${JSON.stringify(Object.keys(providerId))}`);
const sampleAgency = providerId["sample-agency"] ?? die("no sample-agency provider");
ok("signed in: the acme owner and the staff owner (factor presented)");

// ── 1. a new instance: provisioned on the platform fake, then Ever One's identity event ─────────────
const requested = await expect(
  "staff requests an instance for ACME-01",
  202,
  call("POST", "/v1/staff/instances", {
    bearer: staff,
    headers: idem(),
    body: { engagement_id: eng["ACME-01"], agent_slug: "demo-bolt" },
  }),
);
const inst = requested.instance_id;
const provisioned = await until("provisioning on the platform fake", async () => {
  const r = await call("GET", `/v1/staff/instances/${inst}`, { bearer: staff });
  return r.status === 200 && r.json.state === "provisioning" && r.json.machine ? r.json : null;
});
const machine = provisioned.machine.platform_machine_id;
ok(`the worker provisioned ${inst} on the platform fake: machine ${machine}, state provisioning`);

const identity = event("evt-identity", "machine.identity_issued", {
  machine,
  instance: inst,
  tenant: demo,
  client: acme,
  data: { serial: "0A:1B:2C:3D", expires_at: "2030-01-01T00:00:00Z" },
});

// ── 2. the known-bad controls ────────────────────────────────────────────────────────────────────
await expect("no token (control)", 401, push(identity, { token: null }), "service_token_invalid");
await expect("a wrong token (control)", 401, push(identity, { token: `${TOKEN}x` }), "service_token_invalid");
await expect(
  "the token without a signature (control)",
  401,
  push(identity, { key: null }),
  "signature_invalid",
);
const stranger = generateKeyPairSync("ed25519").privateKey;
await expect(
  "a signature by another key: a leaked token forges nothing (control)",
  401,
  push(identity, { key: stranger }),
  "signature_invalid",
);
await expect(
  "a stale signature (control)",
  401,
  push(identity, { ts: Math.floor(Date.now() / 1000) - 600 }),
  "signature_invalid",
);
await expect(
  "a malformed event type (control)",
  422,
  push({ ...identity, id: `bad-${run}`, type: "identity issued" }),
  "validation",
);
await expect(
  "another tenant's instance — Sample Agency naming acme's Bolt (control)",
  422,
  push({ ...identity, id: `forged-${run}`, tenant_id: sampleAgency }),
  "tenant_mismatch",
);
await expect(
  "the client is not the instance's customer (control)",
  422,
  push({ ...identity, id: `forged2-${run}`, client_id: sampleAgency }),
  "tenant_mismatch",
);
const viaWeb = await fetch(`${BASE}/internal/platform-events`, {
  method: "POST",
  headers: { authorization: `Bearer ${TOKEN}`, "content-type": "application/json" },
  body: JSON.stringify(identity),
});
if (viaWeb.status === 202) die("the public web origin forwarded the internal route");
ok(`the public web origin does not reach the internal route (answered ${viaWeb.status}) (control)`);
const still = await expect(
  "instance after the refusals",
  200,
  call("GET", `/v1/staff/instances/${inst}`, { bearer: staff }),
);
if (still.state !== "provisioning" || still.cert_serial)
  die(`a refused event changed the instance: ${JSON.stringify(still)}`);
ok(
  "refused: no token, a wrong token, no signature, another key, a stale signature, a malformed type, another tenant, another client; nothing changed",
);

// ── 3. the event, stored once and applied ────────────────────────────────────────────────────────
const stored = await expect("machine.identity_issued", 202, push(identity));
if (stored.stored !== true) die(`not stored: ${JSON.stringify(stored)}`);
const again = await expect("the redelivery", 202, push(identity));
if (again.stored !== false) die(`a redelivery stored again: ${JSON.stringify(again)}`);
const enrolled = await until("enrolling with the serial", async () => {
  const r = await call("GET", `/v1/staff/instances/${inst}`, { bearer: staff });
  return r.json?.state === "enrolling" && r.json?.cert_serial === "a1b2c3d" ? r.json : null;
});
ok(
  `identity issued: ${inst} is ${enrolled.state} with serial ${enrolled.cert_serial} (redelivery stored nothing)`,
);

// ── 4. destroyed → archiving, seen by the customer ───────────────────────────────────────────────
await expect(
  "machine.destroyed",
  202,
  push(event("evt-destroyed", "machine.destroyed", { machine, instance: inst, tenant: demo, client: acme })),
);
await until("archiving", async () => {
  const r = await call("GET", `/v1/staff/instances/${inst}`, { bearer: staff });
  return r.json?.state === "archiving" && r.json?.machine?.state === "deleted";
});
const seen = await expect(
  "the customer's view",
  200,
  call("GET", `/v1/client/instances/${inst}`, { bearer: owner }),
);
if (seen.state !== "archiving") die(`customer sees ${seen.state}`);
ok("machine.destroyed: the machine mirror is deleted and the instance archiving (the customer sees it)");

console.log("platform-events e2e: all checks passed");
