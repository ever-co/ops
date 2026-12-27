#!/usr/bin/env node
// SPDX-License-Identifier: Apache-2.0
// An engagement's lifecycle on a RUNNING Ever Ops (api-spec §6.3, §5A.4, §5.2 instance
// controls) — over HTTP only, with a known-bad control for every rule, on the demo scenario (`ever-ops-admin seed
// --set demo`):
//
//   the acme owner pauses Bolt #1 and resumes it (a key without instances:control and another org refused) and
//   renames it (a name taken refused) → staff hold ACME-03 with the kill switch (Bolt #3 suspended, a `pause`
//   command and an Ever One stop job queued; the customer cannot resume it) and resume it → demo-agency asks to end
//   ACME-02 (its operator refused) → staff end it (Bolt #2 archiving, the offboarding job queued once).
//
// Usage (the self-host compose stack with `--profile dev` for Mailpit and the demo seed applied):
//   node tools/e2e/lifecycle.mjs --base http://127.0.0.1:3000 --mailpit http://127.0.0.1:8025 --pg <postgres container>
// The staff account is the self-host owner (`seed --set selfhost` grants it every staff scope).
import { execFileSync } from "node:child_process";
import { createHmac } from "node:crypto";

const args = Object.fromEntries(
  process.argv
    .slice(2)
    .reduce((acc, a, i, all) => (a.startsWith("--") ? acc.concat([[a.slice(2), all[i + 1]]]) : acc), []),
);
const BASE = args.base ?? "http://127.0.0.1:3000";
const MAIL = args.mailpit ?? "http://127.0.0.1:8025";
const PG = args.pg;
const STAFF = args.staff ?? "owner@smoke.example.test";
const run = Date.now().toString(36);

const ok = (m) => console.log(`ok   ${m}`);
const die = (m) => {
  console.error(`FAIL ${m}`);
  process.exit(1);
};
if (!PG) die("--pg <postgres container> is required");

function sql(stmt) {
  return execFileSync(
    "docker",
    ["exec", "-i", PG, "psql", "-U", "postgres", "-d", "ever_ops", "-tAc", stmt],
    {
      encoding: "utf8",
    },
  ).trim();
}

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

function totp(secret, shift = 0) {
  const step = Math.floor(Date.now() / 1000 / 30) + shift;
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

// ── 0. the stack ─────────────────────────────────────────────────────────────────────────────────
const meta = await expect("GET /v1/meta", 200, call("GET", "/v1/meta"));
ok(`Ever Ops build ${meta.build} (marker), commerce: ${meta.commerce}`);
const owner = await signIn("owner@acme.example.test");
const globex = await signIn("owner@globex.example.test");
const agency = await signIn("owner@demo-agency.example.test");
await factor(agency, "/v1/provider/2fa");
const operator = await signIn("operator@demo-agency.example.test");
await factor(operator, "/v1/provider/2fa");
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
const bolt2 = await instanceOf("ACME-02");
const bolt3 = await instanceOf("ACME-03");
const readKey = (
  await expect(
    "a key without instances:control",
    201,
    call("POST", `/v1/client/orgs/${acme}/api-keys`, {
      bearer: owner,
      headers: idem(),
      body: { name: `e2e-${run}`, scopes: ["instances:read"] },
    }),
  )
).key;
ok(
  "signed in: acme owner, globex owner, demo-agency owner and operator, the staff owner (factors presented)",
);

// ── 1. the customer's controls ───────────────────────────────────────────────────────────────────
await expect(
  "a key without instances:control (control)",
  403,
  call("POST", `/v1/client/instances/${bolt1}/pause`, { bearer: readKey, headers: idem(), body: {} }),
  "scope_missing",
);
await expect(
  "another org (control)",
  404,
  call("POST", `/v1/client/instances/${bolt1}/pause`, { bearer: globex, headers: idem(), body: {} }),
  "not_found",
);
const paused = await expect(
  "pause",
  202,
  call("POST", `/v1/client/instances/${bolt1}/pause`, {
    bearer: owner,
    headers: idem(),
    body: { reason: "e2e" },
  }),
);
const resumed = await expect(
  "resume",
  202,
  call("POST", `/v1/client/instances/${bolt1}/resume`, { bearer: owner, headers: idem(), body: {} }),
);
await expect(
  "rename",
  200,
  call("PATCH", `/v1/client/instances/${bolt1}`, { bearer: owner, body: { display_name: `Bolt ${run}` } }),
);
await expect(
  "a name taken",
  409,
  call("PATCH", `/v1/client/instances/${bolt2}`, { bearer: owner, body: { display_name: `BOLT ${run}` } }),
  "name_taken",
);
ok(`Bolt #1 ${paused.state} → ${resumed.state}, renamed (key 403, other org 404, a taken name 409)`);

// ── 2. the kill switch ───────────────────────────────────────────────────────────────────────────
const held = await expect(
  "suspend",
  200,
  call("POST", `/v1/staff/engagements/${eng["ACME-03"]}/suspend`, {
    bearer: staff,
    headers: idem(),
    body: { reason: `incident ${run}` },
  }),
);
if (!held.instances.some((i) => i.instance_id === bolt3 && i.state === "suspended"))
  die(`suspend: ${JSON.stringify(held)}`);
const stopJobs = sql(
  `SELECT count(*) FROM ops_job WHERE kind = 'instance.stop' AND payload ->> 'instance_id' = '${bolt3}'`,
);
const pauseFrame = sql(
  `SELECT data -> 'frame' ->> 'command' FROM ops_outbox WHERE topic = 'instance:${bolt3}:link' AND event_type = 'instance.command' ORDER BY seq DESC LIMIT 1`,
);
if (stopJobs !== "1" || pauseFrame !== "pause")
  die(`kill switch: stop jobs ${stopJobs}, frame ${pauseFrame}`);
await expect(
  "the customer cannot resume a held instance (control)",
  409,
  call("POST", `/v1/client/instances/${bolt3}/resume`, { bearer: owner, headers: idem(), body: {} }),
  "paused_by_staff",
);
await expect(
  "a customer session on the staff surface (control)",
  403,
  call("POST", `/v1/staff/engagements/${eng["ACME-03"]}/resume`, {
    bearer: owner,
    headers: idem(),
    body: { reason: "x" },
  }),
  "not_staff",
);
const back = await expect(
  "staff resume",
  200,
  call("POST", `/v1/staff/engagements/${eng["ACME-03"]}/resume`, {
    bearer: staff,
    headers: idem(),
    body: { reason: "resolved" },
  }),
);
if (back.state !== "active" || !back.instances.some((i) => i.instance_id === bolt3 && i.state === "ready"))
  die(`resume: ${JSON.stringify(back)}`);
ok(
  "ACME-03 held by staff (Bolt #3 suspended, pause frame + stop job; customer 409, customer on staff 403) and resumed",
);

// ── 3. end request and end ───────────────────────────────────────────────────────────────────────
await expect(
  "an operator never asks to end (control)",
  403,
  call("POST", `/v1/provider/demo-agency/engagements/${eng["ACME-02"]}/end-request`, {
    bearer: operator,
    body: { message: "x" },
  }),
  "scope_missing",
);
await expect(
  "end request",
  202,
  call("POST", `/v1/provider/demo-agency/engagements/${eng["ACME-02"]}/end-request`, {
    bearer: agency,
    body: { message: `The client moved on (${run}).` },
  }),
);
const ended = await expect(
  "end",
  200,
  call("POST", `/v1/staff/engagements/${eng["ACME-02"]}/end`, {
    bearer: staff,
    headers: idem(),
    body: { reason: `client request ${run}` },
  }),
);
const jobs = sql(
  `SELECT count(*) FROM ops_job WHERE kind = 'engagement.offboard' AND payload ->> 'engagement_id' = '${eng["ACME-02"]}'`,
);
const until = sql(`SELECT retention_until IS NOT NULL FROM engagements WHERE id = '${eng["ACME-02"]}'`);
if (
  ended.state !== "ended" ||
  !ended.instances.some((i) => i.instance_id === bolt2 && i.state === "archiving")
)
  die(`end: ${JSON.stringify(ended)}`);
if (jobs !== "1" || until !== "t") die(`offboard jobs ${jobs}, retention clock ${until}`);
await expect(
  "ending twice",
  409,
  call("POST", `/v1/staff/engagements/${eng["ACME-02"]}/end`, {
    bearer: staff,
    headers: idem(),
    body: { reason: "again" },
  }),
  "invalid_state",
);
ok(
  "demo-agency asked to end ACME-02 (operator 403); staff ended it: Bolt #2 archiving, offboarding job queued once, retention clock set",
);
console.log("lifecycle e2e: all green");
