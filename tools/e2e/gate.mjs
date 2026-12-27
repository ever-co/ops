#!/usr/bin/env node
// SPDX-License-Identifier: Apache-2.0
// The customer's gate on a RUNNING Ever Ops (api-spec §5.2B, §5.2C, §5A.4, §7) — over HTTP only,
// with a known-bad control for every authorization rule, on the demo scenario (`ever-ops-admin seed --set demo`):
//
//   the provider proposes trusted kinds (a deploy refused, an operator refused, another tenant refused) → the acme
//   owner, in person and stepped up, accepts `provider_decides` with the current waiver (no If-Match, a member, a key,
//   another org, an old sign-in, an old waiver: all refused) → the runtime's `config.update` is queued → the standing
//   deploy consent under `no_gate` (an environment not enabled refused) → back to `buyer_approves` withdraws it →
//   retention and settings (a member refused).
//
// Usage (the self-host compose stack with `--profile dev` for Mailpit and the demo seed applied):
//   node tools/e2e/gate.mjs --base http://127.0.0.1:3000 --mailpit http://127.0.0.1:8025 --pg <postgres container>
// `--pg` names the compose Postgres container: the script reads the queued `config.update` frames and ages one
// session (the stale sign-in control) with `docker exec … psql`. Prints one line per step; exits 1 on failure.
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
const ifMatch = (rev) => ({ "if-match": `"${rev}"` });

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

/** The newest queued `config.update` of an instance: `{seq, frame}`. */
function lastFrame(instance) {
  const row = sql(
    `SELECT seq || '|' || data::text FROM ops_outbox WHERE topic = 'instance:${instance}:config' ORDER BY seq DESC LIMIT 1`,
  );
  if (!row) return null;
  const at = row.indexOf("|");
  return { seq: Number(row.slice(0, at)), frame: JSON.parse(row.slice(at + 1)) };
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
ok("signed in: acme owner, acme member, globex owner, demo-agency owner (factor presented), its operator");

const me = await expect("client me", 200, call("GET", "/v1/client/me", { bearer: owner }));
const acme = me.memberships.find((m) => m.name.startsWith("Acme")).org_id;
const list = await expect(
  "acme engagements",
  200,
  call("GET", `/v1/client/orgs/${acme}/engagements`, { bearer: owner }),
);
const eng = Object.fromEntries(list.items.map((e) => [e.code, e.id]));
for (const c of ["ACME-01", "ACME-03"])
  if (!eng[c]) die(`demo engagement ${c} missing — apply the demo seed`);
const detail = async (code) =>
  (
    await expect(
      `engagement ${code}`,
      200,
      call("GET", `/v1/client/engagements/${eng[code]}`, { bearer: owner }),
    )
  ).instances[0].id;
const bolt1 = await detail("ACME-01");
const bolt3 = await detail("ACME-03");
const key = (
  await expect(
    "customer key",
    201,
    call("POST", `/v1/client/orgs/${acme}/api-keys`, {
      bearer: owner,
      headers: idem(),
      body: { name: `e2e-${run}`, scopes: ["engagements:read"] },
    }),
  )
).key;
ok(`acme ${acme}: ACME-01 (Bolt #1, automated) and ACME-03 (Bolt #3, no_gate); a customer key`);

// ── 1. the provider proposes trusted kinds ───────────────────────────────────────────────────────
const e1 = eng["ACME-01"];
const trusted = `/v1/provider/demo-agency/engagements/${e1}/trusted-actions`;
await expect(
  "a deploy is never trusted",
  422,
  call("PUT", trusted, { bearer: agency, body: { action_kinds: ["deploy.production"] } }),
  "validation",
);
await expect(
  "an operator cannot propose (control)",
  403,
  call("PUT", trusted, { bearer: operator, body: { action_kinds: ["pr.ready"] } }),
  "scope_missing",
);
await expect(
  "another tenant cannot propose (control)",
  403,
  call("PUT", trusted, { bearer: globex, body: { action_kinds: ["pr.ready"] } }),
  "not_provider_member",
);
const proposal = await expect(
  "proposal",
  202,
  call("PUT", trusted, { bearer: agency, body: { action_kinds: ["pr.ready", "branch.delete"] } }),
);
ok(
  `provider proposed ${proposal.action_kinds.join(", ")} (deploy refused 422; operator 403; other tenant 403)`,
);

// ── 2. the owner accepts provider_decides ────────────────────────────────────────────────────────
const gatePath = `/v1/client/engagements/${e1}/gate`;
const g = await expect("gate read", 200, call("GET", gatePath, { bearer: owner }));
if (g.provider_trusted_action_kinds.join() !== "branch.delete,pr.ready" || !g.waiver_texts.provider_decides)
  die(`gate read: ${JSON.stringify(g)}`);
const version = g.waiver_texts.provider_decides.version;
const pd = {
  gate_mode: "provider_decides",
  waiver_version: version,
  trusted_action_kinds: g.provider_trusted_action_kinds,
};
await expect(
  "no If-Match",
  428,
  call("PUT", gatePath, { bearer: owner, headers: idem(), body: pd }),
  "precondition_required",
);
await expect(
  "a member (control)",
  403,
  call("PUT", gatePath, { bearer: member, headers: { ...idem(), ...ifMatch(g.rev) }, body: pd }),
  "forbidden",
);
await expect(
  "a customer key (control)",
  403,
  call("PUT", gatePath, { bearer: key, headers: { ...idem(), ...ifMatch(g.rev) }, body: pd }),
  "key_not_allowed",
);
await expect(
  "another org (control)",
  404,
  call("PUT", gatePath, { bearer: globex, headers: { ...idem(), ...ifMatch(g.rev) }, body: pd }),
  "not_found",
);
await expect(
  "an old waiver",
  409,
  call("PUT", gatePath, {
    bearer: owner,
    headers: { ...idem(), ...ifMatch(g.rev) },
    body: { gate_mode: "provider_decides", waiver_version: "2020.01" },
  }),
  "waiver_required",
);
await expect(
  "a list the provider no longer proposes",
  409,
  call("PUT", gatePath, {
    bearer: owner,
    headers: { ...idem(), ...ifMatch(g.rev) },
    body: { ...pd, trusted_action_kinds: ["issue.close"] },
  }),
  "trusted_list_changed",
);
sql(
  "UPDATE auth_sessions SET auth_time = now() - interval '1 hour' WHERE user_id = (SELECT id FROM users WHERE email = 'owner@acme.example.test') AND revoked_at IS NULL",
);
await expect(
  "an old sign-in (control)",
  403,
  call("PUT", gatePath, { bearer: owner, headers: { ...idem(), ...ifMatch(g.rev) }, body: pd }),
  "reauth_required",
);
sql(
  "UPDATE auth_sessions SET auth_time = now() WHERE user_id = (SELECT id FROM users WHERE email = 'owner@acme.example.test') AND revoked_at IS NULL",
);
const set = await expect(
  "provider_decides",
  200,
  call("PUT", gatePath, { bearer: owner, headers: { ...idem(), ...ifMatch(g.rev) }, body: pd }),
);
if (set.waiver?.version !== version || set.trusted_action_kinds.join() !== "branch.delete,pr.ready")
  die(`provider_decides: ${JSON.stringify(set)}`);
let f = lastFrame(bolt1);
if (
  f?.frame.gate_mode !== "provider_decides" ||
  f.frame.gate.trusted_action_kinds.join() !== "branch.delete,pr.ready"
)
  die(`config.update for Bolt #1: ${JSON.stringify(f)}`);
ok(
  `ACME-01 → provider_decides with waiver ${version} (no If-Match 428; member, key, other org, changed list, old sign-in, old waiver refused); config.update v${f.seq} queued for Bolt #1`,
);

// ── 3. the standing deploy consent under no_gate ─────────────────────────────────────────────────
const e3 = eng["ACME-03"];
const g3 = await expect(
  "ACME-03 gate",
  200,
  call("GET", `/v1/client/engagements/${e3}/gate`, { bearer: owner }),
);
const consents = `/v1/client/engagements/${e3}/deploy-consents`;
await expect("withdraw the seeded consent", 204, call("DELETE", `${consents}/production`, { bearer: owner }));
await expect(
  "an environment not enabled",
  403,
  call("POST", consents, {
    bearer: owner,
    headers: idem(),
    body: { env: "staging", consent_version: g3.deploy_consent_text.version },
  }),
  "deploy_not_enabled",
);
await expect(
  "a member cannot consent (control)",
  403,
  call("POST", consents, {
    bearer: member,
    headers: idem(),
    body: { env: "production", consent_version: g3.deploy_consent_text.version },
  }),
  "forbidden",
);
const given = await expect(
  "consent",
  201,
  call("POST", consents, {
    bearer: owner,
    headers: idem(),
    body: { env: "production", consent_version: g3.deploy_consent_text.version },
  }),
);
f = lastFrame(bolt3);
if (!given.production_deploy_approved || f?.frame.gate.production_deploy_approved !== true)
  die(`consent: ${JSON.stringify(given)} frame ${JSON.stringify(f)}`);
const back = await expect(
  "back to buyer_approves",
  200,
  call("PUT", `/v1/client/engagements/${e3}/gate`, {
    bearer: owner,
    headers: { ...idem(), ...ifMatch(given.rev) },
    body: { gate_mode: "buyer_approves" },
  }),
);
f = lastFrame(bolt3);
const live = sql(
  `SELECT count(*) FROM deploy_consents WHERE engagement_id = '${e3}' AND withdrawn_at IS NULL`,
);
if (back.production_deploy_approved || f?.frame.gate.production_deploy_approved !== false || live !== "0")
  die(`buyer_approves: ${JSON.stringify(back)} frame ${JSON.stringify(f)} live consents ${live}`);
ok(
  "ACME-03: consent withdrawn (204), staging refused (403 deploy_not_enabled), member refused, production consent given (Bolt #3 frame: approved), back to buyer_approves withdrew it (frame: not approved)",
);

// ── 4. retention and settings ────────────────────────────────────────────────────────────────────
const ret = `/v1/client/engagements/${e1}/retention`;
await expect("6 days", 422, call("PUT", ret, { bearer: owner, body: { retention_days: 6 } }), "validation");
await expect(
  "a member (control)",
  403,
  call("PUT", ret, { bearer: member, body: { retention_days: 90 } }),
  "forbidden",
);
const r = await expect(
  "retention 90",
  200,
  call("PUT", ret, { bearer: owner, body: { retention_days: 90 } }),
);
f = lastFrame(bolt1);
if (r.retention_days !== 90 || f?.frame.retention_days !== 90) die(`retention: ${JSON.stringify(r)}`);
const st = `/v1/client/engagements/${e1}/settings`;
await expect(
  "a member (control)",
  403,
  call("PATCH", st, { bearer: member, body: { members_can_approve: true } }),
  "forbidden",
);
const s = await expect(
  "settings",
  200,
  call("PATCH", st, { bearer: owner, body: { members_can_approve: true } }),
);
if (!s.members_can_approve) die(`settings: ${JSON.stringify(s)}`);
ok("retention 90 days (6 refused, member refused; frame carries 90); members may approve (member refused)");
console.log("gate e2e: all green");
