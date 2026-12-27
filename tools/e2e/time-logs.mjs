#!/usr/bin/env node
// SPDX-License-Identifier: Apache-2.0
// Human time logs on a RUNNING Ever Ops (api-spec §5.2A, §5A.4) — over HTTP only, with a
// known-bad control for every rule, on the demo scenario (`ever-ops-admin seed --set demo`):
//
//   demo-agency's operator Dana logs her time on GLOBEX-02 (overlapping time, another provider's person and a
//   customer refused) → the globex owner reads it (a key without billing:read refused), approves one log (another
//   org, a second decision and a correction after approval refused) and disputes another (a short reason refused)
//   → Dana corrects it (a correction that adds minutes refused), it is pending again. Dana is refused on an
//   engagement she is not on (ACME-03). The demo week lies ahead of the clock, so GLOBEX-02's start is moved a
//   month back with `docker exec … psql` first.
//
// Usage (the self-host compose stack with `--profile dev` for Mailpit and the demo seed applied):
//   node tools/e2e/time-logs.mjs --base http://127.0.0.1:3000 --mailpit http://127.0.0.1:8025 --pg <postgres container>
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

async function providerFactor(session) {
  const e = await call("POST", "/v1/provider/2fa/enrol", { bearer: session });
  if (e.status !== 200) die(`enrol: ${e.status} ${JSON.stringify(e.json)}`);
  await expect(
    "confirm",
    200,
    call("POST", "/v1/provider/2fa/confirm", { bearer: session, body: { code: totp(e.json.secret) } }),
  );
}

// ── 0. the stack ─────────────────────────────────────────────────────────────────────────────────
const meta = await expect("GET /v1/meta", 200, call("GET", "/v1/meta"));
ok(`Ever Ops build ${meta.build} (marker), commerce: ${meta.commerce}`);
const globex = await signIn("owner@globex.example.test");
const acme = await signIn("owner@acme.example.test");
const operator = await signIn("operator@demo-agency.example.test");
await providerFactor(operator);
const me = await expect("globex me", 200, call("GET", "/v1/client/me", { bearer: globex }));
const org = me.memberships.find((m) => m.name.startsWith("Globex")).org_id;
const list = await expect(
  "globex engagements",
  200,
  call("GET", `/v1/client/orgs/${org}/engagements`, { bearer: globex }),
);
const eng = list.items.find((e) => e.code === "GLOBEX-02").id;
sql(`UPDATE engagements SET started_at = now() - interval '30 days' WHERE id = '${eng}'`);
const narrow = (
  await expect(
    "a key without billing:read",
    201,
    call("POST", `/v1/client/orgs/${org}/api-keys`, {
      bearer: globex,
      headers: idem(),
      body: { name: `e2e-${run}`, scopes: ["engagements:read"] },
    }),
  )
).key;
ok(
  "signed in: globex owner, acme owner, demo-agency operator Dana (factor presented); a key without billing:read",
);

// ── 1. Dana logs her time ────────────────────────────────────────────────────────────────────────
const day = new Date(Date.now() - 2 * 86_400_000).toISOString().slice(0, 10);
const span = (from, to) => ({ started_at: `${day}T${from}:00Z`, ended_at: `${day}T${to}:00Z` });
const logs = `/v1/provider/demo-agency/engagements/${eng}/time-logs`;
const a = await expect(
  "a log",
  201,
  call("POST", logs, {
    bearer: operator,
    body: { ...span("08:00", "09:30"), description: `Trial review ${run}` },
  }),
);
const b = await expect(
  "another log",
  201,
  call("POST", logs, {
    bearer: operator,
    body: { ...span("10:00", "11:00"), description: `Kick-off ${run}` },
  }),
);
await expect(
  "overlapping time",
  422,
  call("POST", logs, { bearer: operator, body: { ...span("09:00", "10:30"), description: "overlap" } }),
  "validation",
);
await expect(
  "another provider's person (control)",
  422,
  call("POST", logs, {
    bearer: operator,
    body: { ...span("12:00", "13:00"), description: "x", person: "rhea-s" },
  }),
  "validation",
);
await expect(
  "a customer on the provider route (control)",
  403,
  call("POST", logs, { bearer: globex, body: { ...span("12:00", "13:00"), description: "x" } }),
  "not_provider_member",
);
const theirs = await expect(
  "demo-agency's engagements",
  200,
  call("GET", "/v1/provider/demo-agency/engagements", { bearer: operator }),
);
const acme3 = theirs.items.find((e) => e.code === "ACME-03").id;
await expect(
  "an engagement Dana is not on (control)",
  403,
  call("POST", `/v1/provider/demo-agency/engagements/${acme3}/time-logs`, {
    bearer: operator,
    body: { ...span("12:00", "13:00"), description: "not mine" },
  }),
  "not_assigned",
);
const kind = sql(`SELECT kind FROM human_time_entries WHERE id = '${a.id}'`);
if (kind !== "extra_operator") die(`kind of Dana's log on an agent engagement: ${kind}`);
ok(
  `Dana logged ${a.minutes} + ${b.minutes} minutes on GLOBEX-02 as extra operator hours (overlap 422, another provider's person 422, customer 403, ACME-03 403)`,
);

// ── 2. the customer decides ──────────────────────────────────────────────────────────────────────
const read = `/v1/client/engagements/${eng}/time-logs`;
const seen = await expect("logs", 200, call("GET", read, { bearer: globex }));
if (!seen.items.some((l) => l.id === a.id && l.status === "pending" && l.person.name === "Dana O."))
  die(`logs: ${JSON.stringify(seen)}`);
await expect(
  "a key without billing:read (control)",
  403,
  call("GET", read, { bearer: narrow }),
  "scope_missing",
);
await expect(
  "another org (control)",
  404,
  call("POST", `/v1/client/time-logs/${a.id}/approve`, { bearer: acme, headers: idem() }),
  "not_found",
);
const approved = await expect(
  "approve",
  200,
  call("POST", `/v1/client/time-logs/${a.id}/approve`, { bearer: globex, headers: idem() }),
);
await expect(
  "a second decision",
  409,
  call("POST", `/v1/client/time-logs/${a.id}/approve`, { bearer: globex, headers: idem() }),
  "already_decided",
);
await expect(
  "an approved log corrected (control)",
  409,
  call("PATCH", `/v1/provider/demo-agency/time-logs/${a.id}`, {
    bearer: operator,
    body: { description: "rewritten after approval" },
  }),
  "already_decided",
);
await expect(
  "a short reason",
  422,
  call("POST", `/v1/client/time-logs/${b.id}/dispute`, {
    bearer: globex,
    headers: idem(),
    body: { reason: "nope", minutes_disputed: 30 },
  }),
  "validation",
);
const disputed = await expect(
  "dispute",
  200,
  call("POST", `/v1/client/time-logs/${b.id}/dispute`, {
    bearer: globex,
    headers: idem(),
    body: { reason: "The kick-off took thirty minutes, not an hour.", minutes_disputed: 30 },
  }),
);
await expect(
  "a correction that adds minutes (control)",
  422,
  call("PATCH", `/v1/provider/demo-agency/time-logs/${b.id}`, {
    bearer: operator,
    body: { ended_at: `${day}T11:30:00Z` },
  }),
  "validation",
);
const corrected = await expect(
  "the correction",
  200,
  call("PATCH", `/v1/provider/demo-agency/time-logs/${b.id}`, {
    bearer: operator,
    body: { ended_at: `${day}T10:30:00Z` },
  }),
);
if (
  approved.status !== "approved" ||
  disputed.status !== "disputed" ||
  corrected.status !== "pending" ||
  corrected.minutes !== 30
)
  die(`decisions: ${JSON.stringify({ approved, disputed, corrected })}`);
const summary = await expect(
  "summary",
  200,
  call("GET", `/v1/client/engagements/${eng}/human-summary`, { bearer: globex }),
);
ok(
  `globex approved one log (other org 404, twice 409, corrected after 409), disputed the other (short reason 422); Dana corrected it to 30 min (adding minutes 422), pending again; summary pending ${summary.pending}`,
);
console.log("time-logs e2e: all green");
