#!/usr/bin/env node
// SPDX-License-Identifier: Apache-2.0
// Realtime on a RUNNING Ever Ops (api-spec §10) — `GET /rt/sse` through the web app's same-origin
// proxy, with a known-bad control for every rule, on the demo scenario (`ever-ops-admin seed --set demo`):
//
//   the acme owner follows its instances (globex's topic denied; a key, no credential and a malformed list refused)
//   → Bolt #1 paused: the frame arrives → reconnecting with Last-Event-ID replays the resume it missed (an unknown id
//   resets) → staff follow `staff:engagements` (a stream outside their scopes denied) and see demo-agency's end
//   request for ACME-02.
//
// Usage: node tools/e2e/realtime.mjs --base http://127.0.0.1:3000 --mailpit http://127.0.0.1:8025
import { createHmac } from "node:crypto";

const args = Object.fromEntries(
  process.argv
    .slice(2)
    .reduce((acc, a, i, all) => (a.startsWith("--") ? acc.concat([[a.slice(2), all[i + 1]]]) : acc), []),
);
const BASE = args.base ?? "http://127.0.0.1:3000";
const MAIL = args.mailpit ?? "http://127.0.0.1:8025";
const STAFF = args.staff ?? "owner@smoke.example.test";
const run = Date.now().toString(36);

const ok = (m) => console.log(`ok   ${m}`);
const die = (m) => {
  console.error(`FAIL ${m}`);
  process.exit(1);
};
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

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
  const msg = Buffer.alloc(8);
  msg.writeBigUInt64BE(BigInt(Math.floor(Date.now() / 1000 / 30)));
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

/** An open event stream: `next(ms)` gives the next frame with an `event` (comments and `retry` skipped). */
async function stream(topics, bearer, lastEventId) {
  const ctl = new AbortController();
  const headers = { authorization: `Bearer ${bearer}`, accept: "text/event-stream" };
  if (lastEventId) headers["last-event-id"] = lastEventId;
  const r = await fetch(`${BASE}/rt/sse?topics=${encodeURIComponent(topics)}`, {
    headers,
    signal: ctl.signal,
  });
  if (r.status !== 200 || !(r.headers.get("content-type") ?? "").startsWith("text/event-stream"))
    die(`stream ${topics}: ${r.status} ${await r.text()}`);
  const reader = r.body.getReader();
  const dec = new TextDecoder();
  let buf = "";
  return {
    close: () => ctl.abort(),
    async next(ms = 10_000) {
      const until = Date.now() + ms;
      for (;;) {
        const i = buf.indexOf("\n\n");
        if (i >= 0) {
          const raw = buf.slice(0, i);
          buf = buf.slice(i + 2);
          const f = { id: null, event: null, data: null };
          for (const line of raw.split("\n")) {
            if (line.startsWith("id: ")) f.id = line.slice(4);
            else if (line.startsWith("event: ")) f.event = line.slice(7);
            else if (line.startsWith("data: ")) f.data = JSON.parse(line.slice(6));
          }
          if (f.event) return f;
          continue;
        }
        const left = until - Date.now();
        if (left <= 0) die(`no frame on ${topics} within ${ms} ms`);
        const chunk = await Promise.race([reader.read(), sleep(left).then(() => ({ timeout: true }))]);
        if (chunk.timeout) die(`no frame on ${topics} within ${ms} ms`);
        if (chunk.done) return null;
        buf += dec.decode(chunk.value, { stream: true });
      }
    },
    async until(pick, ms = 10_000) {
      const seen = [];
      for (;;) {
        const f = await this.next(ms);
        if (!f) die(`stream ended; saw ${JSON.stringify(seen)}`);
        seen.push(f);
        if (pick(f)) return seen;
      }
    },
  };
}

// ── 0. the stack ─────────────────────────────────────────────────────────────────────────────────
const meta = await expect("GET /v1/meta", 200, call("GET", "/v1/meta"));
ok(`Ever Ops build ${meta.build} (marker), commerce: ${meta.commerce}`);
const owner = await signIn("owner@acme.example.test");
const globexOwner = await signIn("owner@globex.example.test");
const agency = await signIn("owner@demo-agency.example.test");
await factor(agency, "/v1/provider/2fa");
const staff = await signIn(STAFF, "admin");
await factor(staff, "/v1/staff/2fa");
const acme = (await expect("acme me", 200, call("GET", "/v1/client/me", { bearer: owner }))).memberships.find(
  (m) => m.name.startsWith("Acme"),
).org_id;
const globex = (
  await expect("globex me", 200, call("GET", "/v1/client/me", { bearer: globexOwner }))
).memberships.find((m) => m.name.startsWith("Globex")).org_id;
const list = await expect(
  "acme engagements",
  200,
  call("GET", `/v1/client/orgs/${acme}/engagements`, { bearer: owner }),
);
const eng = Object.fromEntries(list.items.map((e) => [e.code, e.id]));
const bolt1 = (
  await expect("ACME-01", 200, call("GET", `/v1/client/engagements/${eng["ACME-01"]}`, { bearer: owner }))
).instances[0].id;
const key = (
  await expect(
    "a key",
    201,
    call("POST", `/v1/client/orgs/${acme}/api-keys`, {
      bearer: owner,
      headers: idem(),
      body: { name: `e2e-${run}`, scopes: ["instances:read"] },
    }),
  )
).key;
ok("signed in: acme and globex owners, demo-agency owner, the staff owner (factors presented)");

// ── 1. refusals ──────────────────────────────────────────────────────────────────────────────────
const topic = `org:${acme}:instances`;
await expect(
  "a key (control)",
  403,
  call("GET", `/rt/sse?topics=${topic}`, { bearer: key }),
  "key_not_allowed",
);
await expect("no credential (control)", 401, call("GET", `/rt/sse?topics=${topic}`), "unauthenticated");
await expect(
  "a malformed list (control)",
  422,
  call("GET", "/rt/sse?topics=webhooks:org:x", { bearer: owner }),
  "validation",
);

// ── 2. live frames, the replay, the reset ────────────────────────────────────────────────────────
let s = await stream(`${topic},org:${globex}:instances`, owner);
await expect(
  "Bolt #1 paused",
  202,
  call("POST", `/v1/client/instances/${bolt1}/pause`, { bearer: owner, headers: idem(), body: {} }),
);
const frames = await s.until((f) => f.event === "instance.state");
const denied = frames.filter((f) => f.event === "denied").map((f) => f.data.topic);
if (!denied.includes(`org:${globex}:instances`)) die(`globex's topic denied: ${JSON.stringify(frames)}`);
const paused = frames.at(-1);
if (paused.data.instance_id !== bolt1 || paused.data.topic !== topic || !paused.id)
  die(JSON.stringify(paused));
s.close();
await expect(
  "Bolt #1 resumed",
  202,
  call("POST", `/v1/client/instances/${bolt1}/resume`, { bearer: owner, headers: idem(), body: {} }),
);
s = await stream(topic, owner, paused.id);
const replayed = await s.next();
if (replayed?.event !== "instance.state" || replayed.data.instance_id !== bolt1 || replayed.id === paused.id)
  die(`the missed resume replayed: ${JSON.stringify(replayed)}`);
s.close();
s = await stream(topic, owner, "01ZZZZZZZZZZZZZZZZZZZZZZZZ");
const reset = await s.next();
if (reset?.event !== "reset") die(`an unknown id resets: ${JSON.stringify(reset)}`);
s.close();
ok(
  `acme follows its instances through the proxy (globex's topic denied; key 403, anonymous 401, malformed 422): the pause frame arrived, the missed resume replayed after Last-Event-ID, an unknown id reset`,
);

// ── 3. staff ─────────────────────────────────────────────────────────────────────────────────────
s = await stream(`staff:engagements,${topic}`, staff);
const first = await s.next();
if (first?.event !== "denied" || first.data.topic !== topic)
  die(`a customer topic on a staff session: ${JSON.stringify(first)}`);
const theirs = await expect(
  "demo-agency's engagements",
  200,
  call("GET", "/v1/provider/demo-agency/engagements", { bearer: agency }),
);
const acme2 = theirs.items.find((e) => e.code === "ACME-02").id;
await expect(
  "end request",
  202,
  call("POST", `/v1/provider/demo-agency/engagements/${acme2}/end-request`, {
    bearer: agency,
    body: { message: `realtime e2e ${run}` },
  }),
);
const got = await s.until((f) => f.event === "engagement.end_requested");
if (got.at(-1).data.topic !== "staff:engagements") die(JSON.stringify(got));
s.close();
ok("staff follow staff:engagements (a customer topic denied) and see demo-agency's end request for ACME-02");
console.log("realtime e2e: all green");
