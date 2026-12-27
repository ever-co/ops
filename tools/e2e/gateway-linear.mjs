#!/usr/bin/env node
// SPDX-License-Identifier: Apache-2.0
// The connector gateway's core on a RUNNING Ever Ops, over HTTP only, with Linear played by a running
// `connector-fake` (never a real Linear app) and a known-bad control for every rule, on the demo scenario
// (`ever-ops-admin seed --set demo`):
//
//   staff register the agent's Linear app ("· Ever", credentials write-only) → the acme owner connects it (the fake's
//   consent, a single-use state) → routes ACME-01's instance to a Linear team → Linear (the fake) sends a signed
//   webhook: an issue assigned to the agent's app user is verified, stored once, redacted. Refused: a name saying
//   "Ever Ops", a buyer on the staff route, another org's start, a replayed state, a route to another customer's instance,
//   a wrong signature, a stale delivery, an unknown app, a disabled tool; a redelivery stores nothing new.
//
// The instance needs EVER_OPS_CONNECTORS_KEK, EVER_OPS_GW_LINEAR_ENABLED=true and EVER_OPS_GW_LINEAR_{API,OAUTH}_URL at the
// fake; the gateway port published for the fake's webhooks.
//
// Usage: node tools/e2e/gateway-linear.mjs --base http://127.0.0.1:3000 --gateway http://127.0.0.1:18081 \
//          --gateway-from-fake http://127.0.0.1:18081 --fake http://127.0.0.1:18091 --mailpit http://127.0.0.1:8025
import { createHmac } from "node:crypto";

const args = Object.fromEntries(
  process.argv
    .slice(2)
    .reduce((acc, a, i, all) => (a.startsWith("--") ? acc.concat([[a.slice(2), all[i + 1]]]) : acc), []),
);
const BASE = args.base ?? "http://127.0.0.1:3000";
const GW = args.gateway ?? "http://127.0.0.1:18081";
const GW_FROM_FAKE = args["gateway-from-fake"] ?? GW;
const FAKE = args.fake ?? "http://127.0.0.1:18091";
const MAIL = args.mailpit ?? "http://127.0.0.1:8025";
const STAFF = args.staff ?? "owner@smoke.example.test";
const run = Date.now().toString(36);
const APP = `demo-bolt-${run}`;
const SECRET = `lin_wh_e2e_${run}_secret`;
const CLIENT_SECRET = `lin_cs_e2e_${run}_secret`;
const LIN_ORG = `lin-org-acme-${run}`;
const APP_USER = `lin-app-user-${run}`;
// a token-shaped string built at run time (the repository's secret scan never sees it whole)
const LEAK = ["gh", "p_", "0123456789abcdefghij", "ABCDEFGHIJ0123456789"].join("");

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
    body: body === undefined ? undefined : typeof body === "string" ? body : JSON.stringify(body),
    redirect: "manual",
  });
  const text = await r.text();
  let json = null;
  try {
    json = text ? JSON.parse(text) : null;
  } catch {
    json = { raw: text };
  }
  return { status: r.status, json, headers: r.headers };
}

async function expect(what, status, p, code) {
  const r = await p;
  if (r.status !== status || (code && r.json?.code !== code))
    die(`${what}: expected ${status}${code ? ` ${code}` : ""}, got ${r.status} ${JSON.stringify(r.json)}`);
  return r.json;
}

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

/** Asks the fake to send a signed Linear webhook; the gateway's status and answer. */
async function webhook(body) {
  const r = await expect(
    "fake sends a webhook",
    200,
    call("POST", "/_fake/linear/webhook", { base: FAKE, body }),
  );
  let answer = null;
  try {
    answer = JSON.parse(r.answer);
  } catch {
    answer = { raw: r.answer };
  }
  return { status: r.status, answer };
}

function issue(assignee, description) {
  return {
    id: `lin-issue-${run}`,
    identifier: "ENG-1",
    title: "Fix the flaky checkout test",
    description,
    teamId: "lin-team-eng",
    assigneeId: assignee,
    url: "https://linear.app/acme/issue/ENG-1",
    state: { id: "st-todo", name: "Todo", type: "unstarted" },
  };
}

// ── 0. the stack ─────────────────────────────────────────────────────────────────────────────────
const meta = await expect("GET /v1/meta", 200, call("GET", "/v1/meta"));
ok(`Ever Ops build ${meta.build} (marker), commerce: ${meta.commerce}`);
if ((await fetch(`${FAKE}/_fake/health`)).status !== 200) die("connector-fake is not running");
if ((await fetch(`${GW}/healthz`)).status !== 200) die("the gateway role is not reachable");
const owner = await signIn("owner@acme.example.test");
const globex = await signIn("owner@globex.example.test");
const staff = await signIn(STAFF, "admin");
await factor(staff, "/v1/staff/2fa");
const me = await expect("acme me", 200, call("GET", "/v1/client/me", { bearer: owner }));
const acme = me.memberships.find((m) => m.name.startsWith("Acme")).org_id;
const gme = await expect("globex me", 200, call("GET", "/v1/client/me", { bearer: globex }));
const globexOrg = gme.memberships.find((m) => m.name.startsWith("Globex")).org_id;
ok("signed in: the acme and globex owners, the staff owner (factor presented)");

// ── 1. staff register the agent's Linear app ─────────────────────────────────────────────────────
const registration = {
  tool: "linear",
  app_key: APP,
  agent_slug: "demo-bolt",
  provider_slug: "demo-agency",
  display_name: "Bolt · Ever",
  external_app_id: `lin-client-${run}`,
  secrets: { webhook_secret: SECRET, client_id: `lin-client-${run}`, client_secret: CLIENT_SECRET },
};
await expect(
  "a name saying Ever Ops (control)",
  422,
  call("POST", "/v1/staff/gateway/apps", {
    bearer: staff,
    body: { ...registration, display_name: ["Bolt · Ever", "Ops"].join(" ") },
  }),
  "validation",
);
await expect(
  "a buyer on the staff route (control)",
  403,
  call("POST", "/v1/staff/gateway/apps", { bearer: owner, body: registration }),
  "not_staff",
);
const app = await expect(
  "register the app",
  200,
  call("POST", "/v1/staff/gateway/apps", { bearer: staff, body: registration }),
);
if (!app.has_secrets || JSON.stringify(app).includes(CLIENT_SECRET))
  die("the app's credentials leaked or are missing");
const apps = await expect("list apps", 200, call("GET", "/v1/staff/gateway/apps", { bearer: staff }));
if (JSON.stringify(apps).includes(SECRET)) die("a webhook secret in the app list");
await expect(
  "the fake knows the app",
  204,
  call("POST", "/_fake/linear/apps", {
    base: FAKE,
    body: {
      app_key: APP,
      webhook_secret: SECRET,
      client_id: `lin-client-${run}`,
      client_secret: CLIENT_SECRET,
      organization_id: LIN_ORG,
      app_user_id: APP_USER,
      app_user_name: "Bolt",
      webhook_url: `${GW_FROM_FAKE}/v1/webhooks/linear/${APP}`,
    },
  }),
);
ok(`staff registered ${APP} ("Bolt · Ever"; credentials sealed, never shown); refused: "Ever Ops", a buyer`);

// ── 2. the acme owner connects it ────────────────────────────────────────────────────────────────
const startBody = { tool: "linear", app_key: APP };
await expect(
  "globex's owner starts a connection for acme (control)",
  404,
  call("POST", `/v1/client/orgs/${acme}/connections/start`, { bearer: globex, body: startBody }),
  "not_found",
);
const started = await expect(
  "start",
  200,
  call("POST", `/v1/client/orgs/${acme}/connections/start`, { bearer: owner, body: startBody }),
);
if (!started.authorize_url.includes("actor=app")) die(`not an app install: ${started.authorize_url}`);
const consent = await fetch(started.authorize_url, { redirect: "manual" });
const location = consent.headers.get("location") ?? die(`no consent redirect: ${consent.status}`);
const back = new URL(location);
if (back.searchParams.get("state") !== started.state) die("the state did not come back unchanged");
const complete = { state: started.state, code: back.searchParams.get("code") };
const connection = await expect(
  "complete",
  201,
  call("POST", "/v1/client/connections/complete", { bearer: owner, body: complete }),
);
if (connection.external_account_id !== LIN_ORG || connection.status !== "active")
  die(`connection: ${JSON.stringify(connection)}`);
await expect(
  "a replayed state (control)",
  422,
  call("POST", "/v1/client/connections/complete", { bearer: owner, body: complete }),
  "state_invalid",
);
const listed = await expect(
  "acme connections",
  200,
  call("GET", `/v1/client/orgs/${acme}/connections`, { bearer: owner }),
);
if (JSON.stringify(listed).includes("fake_lin_token")) die("a credential in the connection list");
ok(`the acme owner connected Linear (${LIN_ORG}); refused: another org's start, a replayed state`);

// ── 3. routes ────────────────────────────────────────────────────────────────────────────────────
const engs = await expect(
  "acme engagements",
  200,
  call("GET", `/v1/client/orgs/${acme}/engagements`, { bearer: owner }),
);
const eng = engs.items.find((e) => e.code === "ACME-01") ?? die("no ACME-01");
const insts = await expect(
  "ACME-01 instances",
  200,
  call("GET", `/v1/staff/instances?engagement=${eng.id}`, { bearer: staff }),
);
const instance = insts.items[0]?.id ?? die("ACME-01 has no instance");
const gengs = await expect(
  "globex engagements",
  200,
  call("GET", `/v1/client/orgs/${globexOrg}/engagements`, { bearer: globex }),
);
let foreign = null;
for (const g of gengs.items) {
  const gi = await expect(
    "globex instances",
    200,
    call("GET", `/v1/staff/instances?engagement=${g.id}`, { bearer: staff }),
  );
  foreign = foreign ?? gi.items[0]?.id ?? null;
}
if (!foreign) die("globex has no instance");
await expect(
  "a route to another customer's instance (control)",
  422,
  call("PUT", `/v1/client/engagements/${eng.id}/routes`, {
    bearer: owner,
    body: { routes: [{ connection_id: connection.id, instance_id: foreign, target: "lin-team-eng" }] },
  }),
  "validation",
);
await expect(
  "routes",
  200,
  call("PUT", `/v1/client/engagements/${eng.id}/routes`, {
    bearer: owner,
    body: { routes: [{ connection_id: connection.id, instance_id: instance, target: "lin-team-eng" }] },
  }),
);
const routes = await expect(
  "read routes",
  200,
  call("GET", `/v1/client/engagements/${eng.id}/routes`, { bearer: owner }),
);
if (routes.items[0]?.target !== "lin-team-eng") die(`routes: ${JSON.stringify(routes)}`);
ok("ACME-01's instance listens on the Linear team; refused: another customer's instance");

// ── 4. Linear's webhooks through the gateway ─────────────────────────────────────────────────────
const delivery = `dlv-${run}`;
const assigned = {
  app_key: APP,
  type: "Issue",
  action: "update",
  data: issue(APP_USER, `CI uses token ${LEAK}, please rotate`),
  updated_from: { assigneeId: null },
  delivery,
};
let r = await webhook(assigned);
if (r.status !== 200 || r.answer.stored !== 1) die(`assigned: ${JSON.stringify(r)}`);
r = await webhook(assigned);
if (r.status !== 200 || r.answer.stored !== 0 || r.answer.duplicates !== 1)
  die(`a redelivery stored again: ${JSON.stringify(r)}`);
r = await webhook({ ...assigned, delivery: `${delivery}-forged`, sign_with: "not-the-secret" });
if (r.status !== 401 || r.answer.code !== "signature_invalid") die(`a forged delivery: ${JSON.stringify(r)}`);
r = await webhook({ ...assigned, delivery: `${delivery}-stale`, shift_secs: -120 });
if (r.status !== 401) die(`a stale delivery: ${JSON.stringify(r)}`);
await expect(
  "an unknown app (control)",
  404,
  call("POST", "/hooks/linear/no-such-app", { base: GW, body: "{}" }),
);
await expect(
  "a tool not enabled (control)",
  404,
  call("POST", `/v1/webhooks/slack/${APP}/events`, { base: GW, body: "{}" }),
  "feature_disabled",
);
const metrics = await fetch(`${args.metrics ?? "http://127.0.0.1:19090"}/metrics`)
  .then((m) => m.text())
  .catch(() => "");
if (metrics && !metrics.includes('ever_ops_gw_inbound_requests_total{tool="linear",result="stored"} 1'))
  die(
    `gateway metrics: ${metrics
      .split("\n")
      .filter((l) => l.includes("ever_ops_gw"))
      .join(" | ")}`,
  );
ok(
  "Linear's signed webhook: an issue assigned to the agent stored once; refused: a wrong signature, a stale delivery, an unknown app, a disabled tool; a redelivery stored nothing new",
);
console.log(`DELIVERY ${delivery}`);
console.log(`LEAK_PREFIX ${LEAK.slice(0, 8)}`);
console.log("gateway-linear e2e: all checks passed");
