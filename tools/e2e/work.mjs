#!/usr/bin/env node
// SPDX-License-Identifier: Apache-2.0
// The work an engagement's agents did, on a RUNNING Ever Ops (api-spec §5.2 tasks / diary / daily
// reports, §5A.4, §5A.5) — over HTTP only, with a known-bad control for every rule, on the demo scenario
// (`ever-ops-admin seed --set demo`):
//
//   the acme owner reads Bolt's tasks with the client-safe events only (an operator note never reaches the
//   customer), the diary hours without operator notes, the sent daily reports (a draft never does); a key without
//   the scope and another org are refused → the demo-agency operator reads every event and the notes, edits GLOBEX-02's
//   draft (a stale If-Match refused), sends it as previewed (a provider key, a non-operator owner refused) → globex reads it.
//
// Usage (the self-host compose stack with `--profile dev` for Mailpit and the demo seed applied):
//   node tools/e2e/work.mjs --base http://127.0.0.1:3000 --mailpit http://127.0.0.1:8025 --pg <postgres container>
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
const owner = await signIn("owner@acme.example.test");
const globex = await signIn("owner@globex.example.test");
const agency = await signIn("owner@demo-agency.example.test");
await providerFactor(agency);
const operator = await signIn("operator@demo-agency.example.test");
await providerFactor(operator);
const me = await expect("acme me", 200, call("GET", "/v1/client/me", { bearer: owner }));
const acme = me.memberships.find((m) => m.name.startsWith("Acme")).org_id;
const list = await expect(
  "acme engagements",
  200,
  call("GET", `/v1/client/orgs/${acme}/engagements`, { bearer: owner }),
);
const acme1 = list.items.find((e) => e.code === "ACME-01").id;
const bolt1 = (
  await expect("ACME-01", 200, call("GET", `/v1/client/engagements/${acme1}`, { bearer: owner }))
).instances[0].id;
const narrowKey = (
  await expect(
    "a key without tasks:read",
    201,
    call("POST", `/v1/client/orgs/${acme}/api-keys`, {
      bearer: owner,
      headers: idem(),
      body: { name: `e2e-${run}`, scopes: ["engagements:read"] },
    }),
  )
).key;
ok("signed in: acme owner, globex owner, demo-agency owner and operator; a key without tasks:read");

// ── 1. the customer's reads ──────────────────────────────────────────────────────────────────────
const task = sql("SELECT id FROM tasks WHERE external_ref = 'github:acme/web#77'");
sql(
  `INSERT INTO task_events (task_id, instance_id, kind, actor, payload, occurred_at) VALUES ` +
    `('${task}', '${bolt1}', 'operator.note', 'operator', '{"text": "internal ${run}"}', now())`,
);
const tasks = await expect("tasks", 200, call("GET", `/v1/client/orgs/${acme}/tasks`, { bearer: owner }));
if (!tasks.items.some((t) => t.id === task)) die(`tasks: ${JSON.stringify(tasks)}`);
await expect(
  "a key without tasks:read (control)",
  403,
  call("GET", `/v1/client/orgs/${acme}/tasks`, { bearer: narrowKey }),
  "scope_missing",
);
await expect(
  "another org (control)",
  404,
  call("GET", `/v1/client/tasks/${task}`, { bearer: globex }),
  "not_found",
);
const detail = await expect("task", 200, call("GET", `/v1/client/tasks/${task}`, { bearer: owner }));
const kinds = detail.events.map((e) => e.kind);
if (!kinds.includes("pr.opened") || kinds.includes("operator.note")) die(`client-safe events: ${kinds}`);
sql(
  `INSERT INTO work_diary_entries (instance_id, hour_bucket, task_ids, messages_sent, operator_notes, summary) ` +
    `VALUES ('${bolt1}', date_trunc('hour', now()) - interval '1 hour', ARRAY['${task}']::uuid[], 2, ` +
    `'[{"text": "internal note ${run}"}]', 'Opened PR #77') ON CONFLICT (instance_id, hour_bucket) DO NOTHING`,
);
const diary = await expect(
  "diary",
  200,
  call("GET", `/v1/client/instances/${bolt1}/diary`, { bearer: owner }),
);
if (!diary.items.length || diary.items.some((h) => "operator_notes" in h))
  die(`diary: ${JSON.stringify(diary)}`);
ok(
  `Bolt's task: client-safe events ${kinds.join(", ")} (no operator note); diary without notes; key 403, other org 404`,
);

// ── 2. the operator's draft, edited and sent ─────────────────────────────────────────────────────
// GLOBEX-02 runs Ava, operated by Dana (assigned): her report. The globex owner reads it once sent.
const meGlobex = await expect("globex me", 200, call("GET", "/v1/client/me", { bearer: globex }));
const globexOrg = meGlobex.memberships.find((m) => m.name.startsWith("Globex")).org_id;
const globexList = await expect(
  "globex engagements",
  200,
  call("GET", `/v1/client/orgs/${globexOrg}/engagements`, { bearer: globex }),
);
const globex2 = globexList.items.find((e) => e.code === "GLOBEX-02").id;
const report = sql(
  `INSERT INTO daily_reports (engagement_id, report_date, draft_md) VALUES ('${globex2}', current_date, 'Draft ${run}') ` +
    `ON CONFLICT (engagement_id, report_date) DO UPDATE SET draft_md = EXCLUDED.draft_md RETURNING id`,
).split("\n")[0];
const before = await expect(
  "reports",
  200,
  call("GET", `/v1/client/orgs/${globexOrg}/daily-reports?engagement=${globex2}`, { bearer: globex }),
);
if (before.items.some((r) => r.id === report)) die("a draft reached the customer");
const ptask = await expect(
  "provider task",
  200,
  call("GET", `/v1/provider/demo-agency/tasks/${task}`, { bearer: operator }),
);
if (!ptask.events.some((e) => e.kind === "operator.note")) die("the console reads every event");
const path = `/v1/provider/demo-agency/console/daily-reports/${report}`;
const draft = await expect("draft", 200, call("GET", path, { bearer: operator }));
await expect(
  "a stale draft",
  409,
  call("PATCH", path, { bearer: operator, headers: { "if-match": '"stale"' }, body: { body_md: "x" } }),
  "stale",
);
const edited = await expect(
  "edit",
  200,
  call("PATCH", path, {
    bearer: operator,
    headers: { "if-match": `"${draft.rev}"` },
    body: { body_md: `Ava finished the trial task (${run}).` },
  }),
);
const pkey = (
  await expect(
    "provider key",
    201,
    call("POST", "/v1/provider/demo-agency/api-keys", {
      bearer: agency,
      headers: idem(),
      body: { name: `e2e-${run}`, scopes: ["provider.engagements.read"] },
    }),
  )
).key;
const keyTask = await expect(
  "the key's task view",
  200,
  call("GET", `/v1/provider/demo-agency/tasks/${task}`, { bearer: pkey }),
);
if (keyTask.events.some((e) => e.kind === "operator.note")) die("a key reads the client-safe view only");
await expect(
  "a provider key never sends (control)",
  403,
  call("POST", `${path}/send`, { bearer: pkey, headers: { "if-match": `"${edited.rev}"` } }),
  "scope_missing",
);
await expect(
  "an owner who is not an operator (control)",
  403,
  call("POST", `${path}/send`, { bearer: agency, headers: { "if-match": `"${edited.rev}"` } }),
  "not_an_operator",
);
await expect(
  "sending what was not previewed",
  409,
  call("POST", `${path}/send`, { bearer: operator, headers: { "if-match": `"${draft.rev}"` } }),
  "stale",
);
const sent = await expect(
  "send",
  200,
  call("POST", `${path}/send`, { bearer: operator, headers: { "if-match": `"${edited.rev}"` } }),
);
if (sent.state !== "sent") die(`send: ${JSON.stringify(sent)}`);
const after = await expect(
  "reports",
  200,
  call("GET", `/v1/client/orgs/${globexOrg}/daily-reports?engagement=${globex2}`, { bearer: globex }),
);
if (!after.items.some((r) => r.id === report && r.body_md === `Ava finished the trial task (${run}).`))
  die(`the customer reads the sent report: ${JSON.stringify(after)}`);
ok(
  "operator Dana edited GLOBEX-02's draft (stale 409), sent it as previewed (key 403, non-operator owner 403, unpreviewed 409); globex reads it; a key reads tasks client-safe",
);
console.log("work e2e: all green");
