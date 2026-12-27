#!/usr/bin/env node
// SPDX-License-Identifier: Apache-2.0
// "List on Ever Now" on a RUNNING Ever Ops against a running `ever-now-fake` (acceptance: publication per
// channel; "an operational edit shows on all targets within 60 s"; "no price is editable in Ever Ops") — through the
// HTTP API only, with Mailpit as the inbox:
//
//   the provider owner signs in (magic link) + presents TOTP → links the Ever Now seller workspace (a credential
//   minted in the fake's console; a bad one refused) → lists agents, a human and a team (a team whose agents have no
//   release refused) → the accounts appear on Ever Now → an operational edit (an agent's bio) is timed on the public
//   API, the provider's feed and the Ever Now profile (< 60 s each) and restored → a price set in Ever Now's console
//   reaches Ever Ops's read-only mirror → the fake's write log shows no commercial field ever written by Ever Ops (the
//   same check sees the console's writes: the control).
//
// Usage (the provider's catalogue imported first, e.g. `ever-ops-admin import-provider-roster --builtin sample-agency
// --registry <agents-registry> --owner-email <owner>`; Ever Ops started with EVER_OPS_FLAGS=ever_now.seller_workspace,
// EVER_OPS_EVER_NOW_URL pointing at the fake and EVER_OPS_HOOKS_URL reachable from the fake):
//   node tools/e2e/list-on-ever-now.mjs --base http://127.0.0.1:3000 --mailpit http://127.0.0.1:8025 \
//        --now http://127.0.0.1:18090 --owner rhea@sample-agency.example.test [--provider sample-agency] \
//        [--agents jolt-crane,eider-dune] [--human rhea-s] [--team jigsaw-squad] [--refused-team lattice-pod] \
//        [--state target/e2e-state.json]
// Prints one line per step; exits 1 on failure.
import { createHmac } from "node:crypto";
import { existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const root = join(dirname(fileURLToPath(import.meta.url)), "..", "..");
const args = Object.fromEntries(
  process.argv
    .slice(2)
    .reduce((acc, a, i, all) => (a.startsWith("--") ? acc.concat([[a.slice(2), all[i + 1]]]) : acc), []),
);
const BASE = args.base ?? "http://127.0.0.1:3000";
const MAIL = args.mailpit ?? "http://127.0.0.1:8025";
const NOW = args.now ?? "http://127.0.0.1:18090";
const OWNER = args.owner ?? "rhea@sample-agency.example.test";
const PROVIDER = args.provider ?? "sample-agency";
const AGENTS = (args.agents ?? "jolt-crane").split(",").filter(Boolean);
const HUMAN = args.human ?? "rhea-s";
const TEAM = args.team ?? "jigsaw-squad";
const REFUSED_TEAM = args["refused-team"] ?? "";
const STATE = args.state ?? join(root, "target", "e2e-state.json");
const DEADLINE_MS = 60_000;
const run = Date.now().toString(36);
const P = `/v1/provider/${PROVIDER}`;
// every commercial field of Ever Now's listing (and of a manifest's pricing proposal)
const COMMERCE = new Set([
  "currency",
  "price_minor",
  "block_discounts",
  "billing_mode",
  "team_rate_minor",
  "member_rates",
  "trial",
  "rate_cents",
  "ladder",
  "min_block_hours",
  "pricing",
]);

const ok = (m) => console.log(`ok   ${m}`);
const die = (m) => {
  console.error(`FAIL ${m}`);
  process.exit(1);
};
const state = existsSync(STATE) ? JSON.parse(readFileSync(STATE, "utf8")) : {};
const save = () => {
  mkdirSync(dirname(STATE), { recursive: true });
  writeFileSync(STATE, `${JSON.stringify(state, null, 2)}\n`);
};

async function call(method, url, { bearer, body, headers = {} } = {}) {
  const h = { accept: "application/json", ...headers };
  if (bearer) h.authorization = `Bearer ${bearer}`;
  if (body !== undefined) h["content-type"] = "application/json";
  const r = await fetch(url.startsWith("http") ? url : `${BASE}${url}`, {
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
  return { status: r.status, json, etag: r.headers.get("etag") ?? "" };
}

async function expect(what, status, p) {
  const r = await p;
  if (r.status !== status) die(`${what}: expected ${status}, got ${r.status} ${JSON.stringify(r.json)}`);
  return r;
}

const idem = () => ({ "idempotency-key": `e2e-${run}-${Math.random().toString(36).slice(2, 12)}` });
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

/** Polls `check` until it holds; the time since `since`, or a failure after 60 s. */
async function within(what, since, check) {
  for (;;) {
    if (await check()) return Date.now() - since;
    if (Date.now() - since > DEADLINE_MS) die(`${what}: not within 60 s`);
    await sleep(200);
  }
}

/** The newest mail to `to` whose text matches `re`, polled from Mailpit. */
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

/** RFC 6238: HMAC-SHA1, 6 digits, 30 s; `shift` steps avoid reusing an accepted step. */
function totp(secret, shift = 0) {
  const step = Math.floor(Date.now() / 1000 / 30) + shift;
  const msg = Buffer.alloc(8);
  msg.writeBigUInt64BE(BigInt(step));
  const h = createHmac("sha1", base32Decode(secret)).update(msg).digest();
  const o = h[h.length - 1] & 0xf;
  const n = ((h[o] & 0x7f) << 24) | (h[o + 1] << 16) | (h[o + 2] << 8) | h[o + 3];
  return String(n % 1_000_000).padStart(6, "0");
}

async function signIn(email, origin) {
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
  return r.json.session.token;
}

async function factor(session, prefix, key) {
  if (state[key]) {
    for (const shift of [0, 1, 2]) {
      const r = await call("POST", `${prefix}/present`, {
        bearer: session,
        body: { code: totp(state[key], shift) },
      });
      if (r.status === 200) return;
    }
    die(`${prefix}/present refused the stored secret`);
  }
  const e = await expect(`${prefix}/enrol`, 200, call("POST", `${prefix}/enrol`, { bearer: session }));
  state[key] = e.json.secret;
  save();
  await expect(
    `${prefix}/confirm`,
    200,
    call("POST", `${prefix}/confirm`, { bearer: session, body: { code: totp(e.json.secret) } }),
  );
}

// ── 0. the stack, the owner ─────────────────────────────────────────────────────────────────────
const meta = await expect("GET /v1/meta", 200, call("GET", "/v1/meta"));
ok(`Ever Ops build ${meta.json.build} (marker), commerce: ${meta.json.commerce}`);
await expect("ever-now-fake /healthz", 200, call("GET", `${NOW}/healthz`));
const owner = await signIn(OWNER, "web");
await factor(owner, "/v1/provider/2fa", `provider_totp_${OWNER}`);
ok(`${OWNER} signed in on m with a presented factor`);

// ── 1. the seller workspace ─────────────────────────────────────────────────────────────────────
const ws = await expect("workspace", 200, call("GET", `${P}/ever-now/workspace`, { bearer: owner }));
if (!ws.json.linked) {
  const opened = await expect(
    "console: open a workspace",
    201,
    call("POST", `${NOW}/_console/workspaces`, { body: { name: PROVIDER, payee_kind: "seller_of_record" } }),
  );
  await expect(
    "a credential Ever Now refuses",
    422,
    call("PUT", `${P}/ever-now/workspace`, {
      bearer: owner,
      body: { workspace_ref: opened.json.workspace_id, credential: "ever_now_ws_nope" },
    }),
  );
  const linked = await expect(
    "link the workspace",
    200,
    call("PUT", `${P}/ever-now/workspace`, {
      bearer: owner,
      body: { workspace_ref: opened.json.workspace_id, credential: opened.json.credential },
    }),
  );
  if (JSON.stringify(linked.json).includes(opened.json.credential)) die("the credential was answered back");
  ok(
    `workspace ${opened.json.workspace_id} linked (payee ${linked.json.payee}); a bad credential refused (422)`,
  );
} else {
  ok(`workspace ${ws.json.workspace_ref} already linked`);
}

// ── 2. list agents, a human, a team ─────────────────────────────────────────────────────────────
const subjects = [...AGENTS.map((s) => ["agents", s]), ["humans", HUMAN], ["teams", TEAM]];
const listAt = Date.now();
for (const [kind, slug] of subjects) {
  await expect(
    `list ${kind}/${slug}`,
    202,
    call("POST", `${P}/ever-now/listings/${kind}/${slug}`, { bearer: owner, headers: idem() }),
  );
}
if (REFUSED_TEAM) {
  const r = await expect(
    `list teams/${REFUSED_TEAM}`,
    409,
    call("POST", `${P}/ever-now/listings/teams/${REFUSED_TEAM}`, { bearer: owner, headers: idem() }),
  );
  ok(`teams/${REFUSED_TEAM} refused: ${r.json.code} — ${r.json.detail ?? r.json.title}`);
}
const handles = {};
for (const [kind, slug] of subjects) {
  await within(`${kind}/${slug} on Ever Now`, listAt, async () => {
    const v = await call("GET", `${P}/ever-now/listings/${kind}/${slug}`, { bearer: owner });
    if (v.json?.link?.sync_state !== "active") return false;
    const pub = await call("GET", `${NOW}/v1/public/profiles/${v.json.link.handle}`);
    if (pub.status !== 200) return false;
    handles[slug] = { handle: v.json.link.handle, badges: pub.json.badges };
    return true;
  });
}
ok(
  `${subjects.length} accounts on Ever Now ${Date.now() - listAt} ms after the first listing request: ${Object.entries(
    handles,
  )
    .map(([s, h]) => `${s}→${h.handle} [${h.badges.join(",")}]`)
    .join("; ")}`,
);
const agent = AGENTS[0];
const agentHandle = handles[agent].handle;
const onNow = await call("GET", `${NOW}/v1/public/profiles/${agentHandle}`);
if (!/via Ever/.test(onNow.json.bio ?? "")) die(`no disclosure on ${agentHandle}: ${onNow.json.bio}`);
if (!onNow.json.operated_by?.name) die(`no "operated by" on ${agentHandle}: ${JSON.stringify(onNow.json)}`);
ok(
  `${agentHandle}: disclosure in the bio, operated by ${onNow.json.operated_by.name}, badges ${onNow.json.badges}`,
);

// ── 3. an operational edit on every target within 60 s ──────────────────────────────────────────
const before = await expect("agent", 200, call("GET", `${P}/catalog/agents/${agent}`, { bearer: owner }));
const feedBefore = await expect("feed", 200, call("GET", `/v1/public/providers/${PROVIDER}/catalog`));
const marker = `e2e-${run}`;
const editAt = Date.now();
const edited = await expect(
  "edit the bio",
  200,
  call("PATCH", `${P}/catalog/agents/${agent}`, {
    bearer: owner,
    headers: { "if-match": before.json.rev },
    body: { bio: `${before.json.bio} (${marker})` },
  }),
);
const publicMs = await within("public API", editAt, async () => {
  const a = await call("GET", `/v1/public/agents/${agent}`);
  return (a.json?.bio ?? "").includes(marker);
});
const feedMs = await within("provider feed", editAt, async () => {
  const f = await call("GET", `/v1/public/providers/${PROVIDER}/catalog`);
  return f.etag !== feedBefore.etag;
});
const nowMs = await within("Ever Now profile", editAt, async () => {
  const n = await call("GET", `${NOW}/v1/public/profiles/${agentHandle}`);
  return (n.json?.bio ?? "").includes(marker);
});
ok(
  `60-second check (from the edit): public API ${publicMs} ms, provider feed ${feedMs} ms, Ever Now ${nowMs} ms`,
);
await expect(
  "restore the bio",
  200,
  call("PATCH", `${P}/catalog/agents/${agent}`, {
    bearer: owner,
    headers: { "if-match": edited.json.rev },
    body: { bio: before.json.bio },
  }),
);
await within("restored on Ever Now", Date.now(), async () => {
  const n = await call("GET", `${NOW}/v1/public/profiles/${agentHandle}`);
  return !(n.json?.bio ?? "").includes(marker);
});
ok("bio restored everywhere");

// ── 4. prices: entered in Ever Now's console, read back only ────────────────────────────────────
const pricedAt = Date.now();
await expect(
  "console price",
  200,
  call("PUT", `${NOW}/_console/accounts/${agentHandle}/listing`, {
    body: { price_minor: 2900, currency: "USD" },
  }),
);
const mirrorMs = await within("price mirrored", pricedAt, async () => {
  const m = await call("GET", `${P}/catalog/agents/${agent}/price-mirror`, { bearer: owner });
  return m.json?.listing?.hourly?.amount_minor === 2900 && m.json.listing.source === "ever_now";
});
ok(`console price → Ever Ops's read-only mirror in ${mirrorMs} ms (source ever_now, read_at)`);
const log = (await expect("console log", 200, call("GET", `${NOW}/_console/log`))).json.items;
const byM = log.filter((w) => w.source === "workspace_api");
if (byM.some((w) => w.route.includes("/listing") || w.fields.some((f) => COMMERCE.has(f))))
  die(`Ever Ops wrote a commercial field: ${JSON.stringify(byM)}`);
if (!log.some((w) => w.source === "console" && w.fields.some((f) => COMMERCE.has(f))))
  die("control: the check does not see the console's price write");
ok(
  `no commercial field in Ever Ops's ${byM.length} write(s) to Ever Now; the same check sees the console's (control)`,
);
const card = await expect("public agent", 200, call("GET", `/v1/public/agents/${agent}`));
if (/price|rate_cents/.test(JSON.stringify(card.json))) die("a price reached a public route");
console.log(
  `list-on-ever-now: green — ${PROVIDER} listed on Ever Now (fake) through the API; no price left Ever Ops`,
);
