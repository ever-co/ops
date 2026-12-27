#!/usr/bin/env node
// SPDX-License-Identifier: Apache-2.0
// Onboards a second agency end to end on a RUNNING Ever Ops (acceptance: "a second test agency
// onboarded end to end without staff DB access") — through the HTTP API only, the way the staff desk, the
// provider portal and the agency's CI would, with Mailpit as the inbox:
//
//   apply (public form) → confirm the e-mail (link from Mailpit) → staff desk: read, "invite to onboard" →
//   the owner signs in (magic link) + enrols TOTP → accepts the provider agreement → adds a payout account →
//   staff verify it → a human + an operator invited (who accepts in their own session) → an operated agent →
//   the operator certified → a release registered from agent.lock.json's text → published → staff moderation →
//   staff activation → the public catalogue.
//
// Usage (the self-host compose stack, `--profile dev` for Mailpit; deploy/selfhost/ci.env values):
//   node tools/e2e/onboard-agency.mjs --base http://127.0.0.1:3000 --mailpit http://127.0.0.1:8025 \
//        --staff owner@smoke.example.test [--slug northwind-agents] [--owner owner@northwind.example] [--state target/e2e-state.json]
// The staff account is the self-host owner (`seed --set selfhost` grants it every staff scope). Its TOTP secret
// is kept in --state so a second run can present the factor again. Prints one line per step; exits 1 on failure.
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
const STAFF = args.staff ?? "owner@smoke.example.test";
const STATE = args.state ?? join(root, "target", "e2e-state.json");
const run = Date.now().toString(36);
const SLUG = args.slug ?? `northwind-${run}`;
const OWNER = args.owner ?? `owner-${run}@northwind.example`;
const OPS = `ops-${run}@northwind.example`;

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

async function expect(what, status, p) {
  const r = await p;
  if (r.status !== status) die(`${what}: expected ${status}, got ${r.status} ${JSON.stringify(r.json)}`);
  return r.json;
}

const idem = () => ({ "idempotency-key": `e2e-${run}-${Math.random().toString(36).slice(2, 12)}` });

/** The newest mail to `to` whose text matches `re`, polled from Mailpit. */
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
  return r.session.token;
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
  state[key] = e.secret;
  save();
  await expect(
    `${prefix}/confirm`,
    200,
    call("POST", `${prefix}/confirm`, { bearer: session, body: { code: totp(e.secret) } }),
  );
}

// ── 0. the stack and the staff desk ──────────────────────────────────────────────────────────────
const meta = await expect("GET /v1/meta", 200, call("GET", "/v1/meta"));
ok(`Ever Ops build ${meta.build} (marker), commerce: ${meta.commerce}`);
const staff = await signIn(STAFF, "admin");
await factor(staff, "/v1/staff/2fa", `staff:${STAFF}`);
ok(`staff ${STAFF} signed in on admin with a presented factor`);

// ── 1. the public application ────────────────────────────────────────────────────────────────────
const application = {
  agency_name: `Northwind Agents ${run}`,
  website_url: "https://northwind.example",
  country: "GB",
  contact_name: "Nadia W.",
  work_email: OWNER,
  team_size: "5-10",
  what_you_sell: ["agents", "teams"],
  integrates_via: "ever_now_and_direct",
  consent: { contact: true, privacy: true },
};
await expect("apply", 202, call("POST", "/v1/public/provider-applications", { body: application }));
const confirmToken = await mailMatch(OWNER, /token=([A-Za-z0-9_-]+)/);
await expect(
  "confirm",
  200,
  call("POST", "/v1/public/provider-applications/verify", { body: { token: confirmToken } }),
);
ok(`application filed and confirmed from the mail to ${OWNER}`);
const desk = await expect(
  "desk",
  200,
  call("GET", "/v1/staff/provider-applications?status=new", { bearer: staff }),
);
const app = (desk.items ?? []).find((a) => a.work_email === OWNER) ?? die("application not on the desk");
await expect("staff read", 200, call("GET", `/v1/staff/provider-applications/${app.id}`, { bearer: staff }));
await expect(
  "invite to onboard",
  201,
  call("POST", "/v1/staff/providers", {
    bearer: staff,
    headers: idem(),
    body: {
      slug: SLUG,
      display_name: `Northwind Agents ${run}`,
      legal_name: "Northwind Agents Ltd",
      country: "GB",
      website_url: "https://northwind.example",
      owner_email: OWNER,
      application_id: app.id,
    },
  }),
);
ok(`staff invited ${SLUG} to onboard (application ${app.id} → invited)`);

// ── 2. the owner: sign-in, factor, agreement, payout account ────────────────────────────────────
const owner = await signIn(OWNER, "web");
await factor(owner, "/v1/provider/2fa", `owner:${OWNER}`);
const P = `/v1/provider/${SLUG}`;
const early = await call("POST", `/v1/staff/providers/${SLUG}/activate`, { bearer: staff });
if (early.status !== 409 || early.json.code !== "onboarding_incomplete")
  die(`early activation: ${early.status}`);
ok(`activation refused while incomplete: ${early.json.checks.join("; ")}`);
const reqs = await expect(
  "legal requirements",
  200,
  call("GET", `${P}/legal/requirements`, { bearer: owner }),
);
const doc = reqs.items[0];
await expect(
  "accept agreement",
  201,
  call("POST", `${P}/legal/acceptances`, { bearer: owner, body: { kind: doc.kind, version: doc.version } }),
);
ok(`owner accepted ${doc.kind} ${doc.version} (placeholder: ${doc.placeholder})`);
const acct = await expect(
  "payout account",
  201,
  call("POST", `${P}/payout-accounts`, {
    bearer: owner,
    body: { rail: "bank", holder_name: "Northwind Agents Ltd" },
  }),
);
await expect(
  "staff verify payout",
  200,
  call("POST", `/v1/staff/providers/${SLUG}/payout-accounts/${acct.id}/verify`, { bearer: staff }),
);
ok(`payout account ${acct.id} (stub) added and verified by staff`);

// ── 3. people, operator, agent, certification, release ───────────────────────────────────────────
const C = `${P}/catalog`;
const person = `nadia-${run}`;
await expect(
  "human",
  201,
  call("POST", `${C}/humans`, {
    bearer: owner,
    headers: idem(),
    body: {
      slug: person,
      first_name: "Nadia",
      last_name: "W.",
      display_name: "Nadia W.",
      kind: "employee",
      title: "Lead Engineer",
      human_role: "lead_engineer",
      ever_now_url: `https://now.ever.co/@${person}`,
    },
  }),
);
const invited = await expect(
  "invite operator",
  201,
  call("POST", `${P}/invitations`, { bearer: owner, body: { email: OPS, roles: ["operator"], person } }),
);
const invitation = await mailMatch(OPS, /token=(cmi_[A-Za-z0-9_-]+)/);
// nothing changes for that account until the invitee accepts in their own session
const ops = await signIn(OPS, "web");
const joined = await expect(
  "accept invitation",
  200,
  call("POST", "/v1/provider/invitations/accept", { bearer: ops, body: { token: invitation } }),
);
if (joined.provider !== SLUG || joined.person !== person) die(`accepted: ${JSON.stringify(joined)}`);
await expect(
  "the invitation works once",
  410,
  call("POST", "/v1/provider/invitations/accept", { bearer: ops, body: { token: invitation } }),
);
ok(
  `operator ${OPS} invited as ${invited.roles.join(",")}, accepted in their own session, linked to ${person}`,
);
const lock = JSON.parse(
  readFileSync(
    join(root, "crates/integration-tests/fixtures/agent-locks/nova-quill.agent.lock.json"),
    "utf8",
  ),
);
const agent = `nova-${run}`;
lock.provider = SLUG;
lock.manifest.agent.provider = SLUG;
lock.manifest.agent.slug = agent;
lock.release.id = `${agent}@${lock.manifest.release.version}`;
await expect(
  "agent",
  201,
  call("POST", `${C}/agents`, {
    bearer: owner,
    headers: idem(),
    body: {
      slug: agent,
      name: "Nova Quill",
      title: "Virtual Senior Full Stack Engineer",
      tier: "senior",
      repo_full_name: `${SLUG}/agent-${agent}`,
      avatar_path: "/avatars/nova.png",
      runtimes_supported: ["claude-code", "codex"],
      runtime_default: "claude-code",
      tech_list: "React, PHP, Laravel",
      default_operator: person,
      bio: "Ships Laravel + React features.",
      good_at: ["Laravel", "React", "Tests"],
    },
  }),
);
await expect(
  "certify (an operator member)",
  201,
  call("POST", `${P}/operators/${person}/certifications`, { bearer: owner, body: { agent_slug: agent } }),
);
const rel = await expect(
  "release",
  201,
  call("POST", `${P}/releases`, {
    bearer: owner,
    headers: idem(),
    // the lock goes as the file's text (its SHA-256 is the registry's); the tag is v<version> (V15)
    body: {
      git_tag: `v${lock.manifest.release.version}`,
      git_sha: "d4e49a587aca6a4817073ec4d994dea31ce507ce",
      lock: `${JSON.stringify(lock, null, 2)}\n`,
      set_current: true,
    },
  }),
);
ok(`agent ${agent} (operated by ${person}), certified, release ${rel.version} from agent.lock.json`);

// ── 4. publish, moderation, activation ───────────────────────────────────────────────────────────
for (const [kind, slug] of [
  ["agents", agent],
  ["humans", person],
]) {
  const p = await expect(
    `publish ${slug}`,
    200,
    call("POST", `${C}/${kind}/${slug}/publish`, { bearer: owner }),
  );
  if (p.moderation !== "pending") die(`${slug}: expected moderation pending, got ${p.moderation}`);
  await expect(
    `moderate ${slug}`,
    200,
    call("POST", `/v1/staff/catalog/${kind}/${slug}/moderation`, {
      bearer: staff,
      body: { decision: "approve" },
    }),
  );
}
ok("published; Ever Ops staff approved both entries");
const list = await expect("checklist", 200, call("GET", `${P}/onboarding`, { bearer: owner }));
if (!list.ready) die(`checklist not ready: ${JSON.stringify(list.steps)}`);
const active = await expect(
  "activate",
  200,
  call("POST", `/v1/staff/providers/${SLUG}/activate`, { bearer: staff }),
);
ok(`staff activated ${SLUG}: status ${active.status}`);

// ── 5. the public catalogue (agencies integrating directly) ─────────────────────────────────────
const feed = await expect("feed", 200, call("GET", `/v1/public/providers/${SLUG}/catalog`));
const nova = await expect("public agent", 200, call("GET", `/v1/public/agents/${agent}`));
if (!feed.agents.some((a) => a.slug === agent)) die("the agent is not in the provider's public feed");
if (/price|rate_cents/.test(JSON.stringify(nova))) die("a price reached a public route");
ok(
  `public: ${feed.agents.length} agent(s), ${feed.humans.length} human(s) in ${SLUG}'s feed; ${agent} ${nova.current_release}, no price`,
);
console.log(`onboard-agency: green — ${SLUG} onboarded end to end through the API (no database access)`);
