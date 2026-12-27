#!/usr/bin/env node
// SPDX-License-Identifier: Apache-2.0
// Approvals on a RUNNING Ever Ops (api-spec §5.2, §5A.4, §5A.5, §7) — over HTTP only, with a
// known-bad control for every authorization rule, on the demo scenario (`ever-ops-admin seed --set demo`):
//
//   the acme owner's inbox → the seeded buyer approval of the automated agent Bolt decided (a member, another org and
//   a rejection without a comment refused; a second decision refused) → a merge decided by the owner in person (a key
//   refused) → the operator console: an operated agent's comment decided by its operator (the customer, an owner who is
//   not an operator refused) → an operated agent's production deploy: the customer refused until the operator
//   reviewed it, then approved → the provider's plan approved by the customer. Approvals of actions are inserted as the
//   gate engine will insert them; the runtime's `action.result` frames are read from the outbox.
//
// Usage (the self-host compose stack with `--profile dev` for Mailpit and the demo seed applied):
//   node tools/e2e/approvals.mjs --base http://127.0.0.1:3000 --mailpit http://127.0.0.1:8025 --pg <postgres container>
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

/** Inserts a pending approval as the gate engine will; returns its id. */
function pending(instance, engagement, action, payload, approver) {
  return sql(
    `INSERT INTO approvals (instance_id, engagement_id, subject, action, proposed_payload, approver_kind, expires_at) ` +
      `VALUES ('${instance}', '${engagement}', 'action', '${action}', '${JSON.stringify(payload)}', '${approver}', now() + interval '1 day') RETURNING id`,
  ).split("\n")[0];
}

/** A console queue item for an approval, as the gate engine raises it. */
function queueItem(provider, approval, engagement) {
  return sql(
    `INSERT INTO needs_a_look_items (provider_id, kind, dedupe_key, engagement_id, approval_id, priority, severity, title) ` +
      `VALUES ('${provider}', 'approval', 'approval:${approval}', '${engagement}', '${approval}', 'P1', 'warn', 'Approve an action') RETURNING id`,
  ).split("\n")[0];
}

function frame(instance, approval) {
  const row = sql(
    `SELECT data -> 'frame' FROM ops_outbox WHERE topic = 'instance:${instance}:link' AND event_type = 'action.result' ` +
      `AND data ->> 'approval_id' = '${approval}' ORDER BY seq DESC LIMIT 1`,
  );
  return row ? JSON.parse(row) : null;
}

// ── 0. the stack ─────────────────────────────────────────────────────────────────────────────────
const meta = await expect("GET /v1/meta", 200, call("GET", "/v1/meta"));
ok(`Ever Ops build ${meta.build} (marker), commerce: ${meta.commerce}`);
const owner = await signIn("owner@acme.example.test");
const member = await signIn("member@acme.example.test");
const globex = await signIn("owner@globex.example.test");
const agency = await signIn("owner@demo-agency.example.test");
await providerFactor(agency);
const operator = await signIn("operator@demo-agency.example.test");
await providerFactor(operator);
ok(
  "signed in: acme owner, acme member, globex owner, demo-agency owner and its operator (factors presented)",
);

const meAcme = await expect("acme me", 200, call("GET", "/v1/client/me", { bearer: owner }));
const acme = meAcme.memberships.find((m) => m.name.startsWith("Acme")).org_id;
const meGlobex = await expect("globex me", 200, call("GET", "/v1/client/me", { bearer: globex }));
const globexOrg = meGlobex.memberships.find((m) => m.name.startsWith("Globex")).org_id;
const engagementsOf = async (org, bearer) =>
  Object.fromEntries(
    (
      await expect("engagements", 200, call("GET", `/v1/client/orgs/${org}/engagements`, { bearer }))
    ).items.map((e) => [e.code, e.id]),
  );
const acmeEng = await engagementsOf(acme, owner);
const globexEng = await engagementsOf(globexOrg, globex);
const instanceOf = async (id, bearer) =>
  (await expect("engagement", 200, call("GET", `/v1/client/engagements/${id}`, { bearer }))).instances[0].id;
const bolt1 = await instanceOf(acmeEng["ACME-01"], owner);
const ava = await instanceOf(globexEng["GLOBEX-02"], globex);
const demoProvider = sql("SELECT id FROM providers WHERE slug = 'demo-agency'");
const key = (
  await expect(
    "customer key",
    201,
    call("POST", `/v1/client/orgs/${acme}/api-keys`, {
      bearer: owner,
      headers: idem(),
      body: { name: `e2e-${run}`, scopes: ["approvals:decide"] },
    }),
  )
).key;
ok(
  "acme ACME-01 (Bolt #1, automated) · globex GLOBEX-02 (Ava, operated, a trial) · a key with approvals:decide",
);

// ── 1. the buyer's inbox and a decision ──────────────────────────────────────────────────────────
const inbox = await expect(
  "inbox",
  200,
  call("GET", `/v1/client/orgs/${acme}/approvals?approver=buyer`, { bearer: owner }),
);
const spend = inbox.items.find((a) => a.action === "spend.external");
if (!spend) die(`the seeded buyer approval: ${JSON.stringify(inbox)}`);
const decide = (id) => `/v1/client/approvals/${id}/decision`;
await expect(
  "a member while members may not approve (control)",
  403,
  call("POST", decide(spend.id), { bearer: member, headers: idem(), body: { decision: "approve" } }),
  "forbidden",
);
await expect(
  "another org (control)",
  404,
  call("POST", decide(spend.id), { bearer: globex, headers: idem(), body: { decision: "approve" } }),
  "not_found",
);
await expect(
  "a rejection without a comment",
  422,
  call("POST", decide(spend.id), { bearer: owner, headers: idem(), body: { decision: "reject" } }),
  "comment_required",
);
const approved = await expect(
  "the owner approves",
  200,
  call("POST", decide(spend.id), {
    bearer: owner,
    headers: idem(),
    body: { decision: "approve", comment: "ok" },
  }),
);
await expect(
  "a second decision",
  409,
  call("POST", decide(spend.id), {
    bearer: owner,
    headers: idem(),
    body: { decision: "reject", comment: "no" },
  }),
  "already_decided",
);
const f1 = frame(bolt1, spend.id);
if (approved.state !== "approved" || f1?.status !== "approved")
  die(`spend: ${JSON.stringify(approved)} ${JSON.stringify(f1)}`);
ok(
  `Bolt's spend.external approved by the owner (member 403, other org 404, no comment 422, twice 409); action.result ${f1.status}`,
);

// ── 2. a merge: an owner in person only ──────────────────────────────────────────────────────────
sql(`UPDATE engagements SET merge_enabled = true WHERE id = '${acmeEng["ACME-01"]}'`);
const merge = pending(bolt1, acmeEng["ACME-01"], "pr.merge", { action_id: `act-${run}-m`, pr: 77 }, "buyer");
await expect(
  "a key never merges (control)",
  403,
  call("POST", decide(merge), { bearer: key, headers: idem(), body: { decision: "approve" } }),
  "forbidden",
);
await expect(
  "the owner merges",
  200,
  call("POST", decide(merge), { bearer: owner, headers: idem(), body: { decision: "approve" } }),
);
ok("pr.merge: a key refused (403), the owner in person approved");

// ── 3. the operator console ──────────────────────────────────────────────────────────────────────
const comment = pending(
  ava,
  globexEng["GLOBEX-02"],
  "comment.pr",
  { action_id: `act-${run}-c`, body: "LGTM" },
  "operator",
);
const item = queueItem(demoProvider, comment, globexEng["GLOBEX-02"]);
const queue = await expect(
  "queue",
  200,
  call("GET", "/v1/provider/demo-agency/console/queue", { bearer: operator }),
);
if (!queue.items.some((q) => q.id === item)) die(`queue: ${JSON.stringify(queue)}`);
await expect(
  "the customer never decides the operator's approval (control)",
  403,
  call("POST", decide(comment), { bearer: globex, headers: idem(), body: { decision: "approve" } }),
  "forbidden",
);
await expect(
  "an owner who is not an operator (control)",
  403,
  call("POST", `/v1/provider/demo-agency/console/queue/${item}/approve`, {
    bearer: agency,
    headers: idem(),
    body: {},
  }),
  "not_an_operator",
);
await expect(
  "another tenant (control)",
  403,
  call("POST", `/v1/provider/demo-agency/console/queue/${item}/approve`, {
    bearer: globex,
    headers: idem(),
    body: {},
  }),
  "not_provider_member",
);
const done = await expect(
  "the operator approves",
  200,
  call("POST", `/v1/provider/demo-agency/console/queue/${item}/approve`, {
    bearer: operator,
    headers: idem(),
    body: { comment: "fine" },
  }),
);
if (done.state !== "resolved" || frame(ava, comment)?.status !== "approved")
  die(`operator: ${JSON.stringify(done)}`);
ok(
  "operator Dana approved Ava's comment from the queue (customer 403, non-operator owner 403, other tenant 403)",
);

// ── 4. an operated agent's production deploy: operator review, then the customer ─────────────────
sql(`UPDATE engagements SET deploy_envs = '{production}' WHERE id = '${globexEng["GLOBEX-02"]}'`);
const deploy = pending(
  ava,
  globexEng["GLOBEX-02"],
  "deploy.production",
  { action_id: `act-${run}-d`, env: "production" },
  "buyer",
);
await expect(
  "the customer before the operator's review",
  409,
  call("POST", decide(deploy), { bearer: globex, headers: idem(), body: { decision: "approve" } }),
  "operator_review_pending",
);
const deployItem = queueItem(demoProvider, deploy, globexEng["GLOBEX-02"]);
const fwd = await expect(
  "operator review",
  200,
  call("POST", `/v1/provider/demo-agency/console/queue/${deployItem}/approve`, {
    bearer: operator,
    headers: idem(),
    body: {},
  }),
);
if (fwd.state !== "waiting_client" || !fwd.approval.operator_reviewed) die(`review: ${JSON.stringify(fwd)}`);
const shipped = await expect(
  "the customer approves the reviewed deploy",
  200,
  call("POST", decide(deploy), { bearer: globex, headers: idem(), body: { decision: "approve" } }),
);
if (shipped.state !== "approved" || frame(ava, deploy)?.status !== "approved")
  die(`deploy: ${JSON.stringify(shipped)}`);
ok(
  "deploy.production of operated Ava: customer 409 before the review, operator forwarded it, customer approved",
);

// ── 5. the provider's plan ───────────────────────────────────────────────────────────────────────
const sent = await expect(
  "send-plan",
  202,
  call("POST", `/v1/provider/demo-agency/engagements/${acmeEng["ACME-01"]}/send-plan`, {
    bearer: agency,
    headers: idem(),
    body: { title: `Week ${run}`, plan_md: "1. Fix the flaky test\n2. Ship the report" },
  }),
);
await expect(
  "the operator cannot send a plan (control)",
  403,
  call("POST", `/v1/provider/demo-agency/engagements/${acmeEng["ACME-01"]}/send-plan`, {
    bearer: operator,
    headers: idem(),
    body: { title: "x", plan_md: "x" },
  }),
  "scope_missing",
);
await expect(
  "the plan approved",
  200,
  call("POST", decide(sent.approval_id), { bearer: owner, headers: idem(), body: { decision: "approve" } }),
);
const accepted = sql(
  `SELECT plan -> 'accepted_plan' ->> 'title' FROM engagements WHERE id = '${acmeEng["ACME-01"]}'`,
);
if (accepted !== `Week ${run}`) die(`accepted plan: ${accepted}`);
ok(`plan "Week ${run}" sent by demo-agency (operator 403), approved by acme, stored on ACME-01`);
console.log("approvals e2e: all green");
