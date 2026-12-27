#!/usr/bin/env node
// SPDX-License-Identifier: Apache-2.0
// The provider portal (`ops-app.ever.co/provider`) driven in a real Chromium on a
// RUNNING Ever Ops + ever-now-fake + Mailpit, the way an agency's owner uses it:
//
//   sign in by magic link (Mailpit) → second factor (enrol or present, in the browser) → desk → an agent's
//   profile edited and saved → Automated through the consequences dialog, back to Operated → a team
//   member added and removed → a certification granted and revoked → "List on Ever Now" → a price set in
//   Ever Now's console shows read-only in the portal → "Edit in Ever Now" opens the seller console.
//
// Acceptance proofs:
//   1. Sample Agency edits its definitions with no staff help (every step above, no staff session at all).
//   2. No price is editable anywhere: every portal page is searched for an editable control whose name or
//      label is price vocabulary — none; the same check finds the controls planted in a known-bad page
//      (the control). The API refuses a price in a body from the portal's own origin (422 ×2).
//   3. Provider isolation: the other provider's pages show only a refusal and none of its names; a form
//      forged to write the other provider's agent is refused and the agent is unchanged; the other
//      provider's owner sees and edits its own agent (the positive control).
//   Every page passes axe (WCAG 2.2 AA, no serious/critical), dark and light. Screenshots for design review.
//
// Usage (the stack seeded: Sample Agency imported, a second agency onboarded with tools/e2e/onboard-agency.mjs):
//   node tools/e2e/provider-portal.mjs --base http://127.0.0.1:3000 --mailpit http://127.0.0.1:8025 \
//        --now http://127.0.0.1:18090 --owner rhea@sample-agency.example.test [--provider sample-agency] \
//        --other northwind-agents --other-owner owner@northwind.example [--state target/e2e-state.json] \
//        [--screenshots docs/provider-portal/screenshots]
// Prints one line per step; exits 1 on failure.
import { createHmac } from "node:crypto";
import { existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const root = join(dirname(fileURLToPath(import.meta.url)), "..", "..");
const require = createRequire(import.meta.url);
const axeSource = readFileSync(require.resolve("axe-core/axe.min.js"), "utf8");
const { chromium } = await import("playwright");

const args = Object.fromEntries(
  process.argv
    .slice(2)
    .reduce((acc, a, i, all) => (a.startsWith("--") ? acc.concat([[a.slice(2), all[i + 1]]]) : acc), []),
);
const BASE = (args.base ?? "http://127.0.0.1:3000").replace(/\/+$/, "");
const MAIL = args.mailpit ?? "http://127.0.0.1:8025";
const NOW = args.now ?? "http://127.0.0.1:18090";
const OWNER = args.owner ?? "rhea@sample-agency.example.test";
const PROVIDER = args.provider ?? "sample-agency";
const OTHER = args.other ?? die("--other <slug of a second provider> is required");
const OTHER_OWNER = args["other-owner"] ?? die("--other-owner <e-mail> is required");
const AGENT = args.agent ?? "jolt-crane";
const SWITCH_AGENT = args["switch-agent"] ?? "onyx-vortex";
const TEAM = args.team ?? "jigsaw-squad";
const STATE = args.state ?? join(root, "target", "e2e-state.json");
const SHOTS = args.screenshots ?? null;
const run = Date.now().toString(36);

function die(m) {
  console.error(`FAIL ${m}`);
  process.exit(1);
}
const ok = (m) => console.log(`ok   ${m}`);
const state = existsSync(STATE) ? JSON.parse(readFileSync(STATE, "utf8")) : {};
const save = () => {
  mkdirSync(dirname(STATE), { recursive: true });
  writeFileSync(STATE, `${JSON.stringify(state, null, 2)}\n`);
};

function base32Decode(s) {
  const alphabet = "ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
  let bits = "";
  for (const c of s.replace(/=+$/, "").toUpperCase())
    bits += alphabet.indexOf(c).toString(2).padStart(5, "0");
  const out = [];
  for (let i = 0; i + 8 <= bits.length; i += 8) out.push(Number.parseInt(bits.slice(i, i + 8), 2));
  return Buffer.from(out);
}
/** RFC 6238: HMAC-SHA1, 6 digits, 30 s. */
function totp(secret, shift = 0) {
  const step = Math.floor(Date.now() / 1000 / 30) + shift;
  const msg = Buffer.alloc(8);
  msg.writeBigUInt64BE(BigInt(step));
  const h = createHmac("sha1", base32Decode(secret)).update(msg).digest();
  const o = h[h.length - 1] & 0xf;
  const n = ((h[o] & 0x7f) << 24) | (h[o + 1] << 16) | (h[o + 2] << 8) | h[o + 3];
  return String(n % 1_000_000).padStart(6, "0");
}

/** The newest sign-in link mailed to `to` after `since`. */
async function magicLink(to, since) {
  for (let i = 0; i < 30; i++) {
    const s = await (await fetch(`${MAIL}/api/v1/search?query=${encodeURIComponent(`to:${to}`)}`)).json();
    for (const m of s.messages ?? []) {
      if (Date.parse(m.Created) < since - 1000) continue;
      const text = (await (await fetch(`${MAIL}/api/v1/message/${m.ID}`)).json()).Text ?? "";
      const hit = text.match(/(https?:\/\/\S+\/auth\/magic\?token=ops_ml_[A-Za-z0-9_-]+)/);
      if (hit) return hit[1];
    }
    await new Promise((r) => setTimeout(r, 1000));
  }
  return die(`no sign-in mail to ${to}`);
}

// ── the "no editable price" check (runs inside the page) ───────────────────────────────────────────
/** Editable controls whose name, id, label or placeholder is price vocabulary. */
function editablePriceControls() {
  const vocabulary =
    /\b(price|prices|pricing|rate|rates|fee|fees|discount|discounts|amount|amounts|currency|billing|billing_mode|cents|cost|costs|charge|tariff)\b|_minor\b|\bprice_|\brate_|\bmoney\b/i;
  const editable = [
    ...document.querySelectorAll(
      'input:not([type=hidden]):not([type=submit]):not([type=button]), textarea, select, [contenteditable=""], [contenteditable=true], [role=textbox], [role=spinbutton], [role=combobox], [role=slider]',
    ),
    // a hidden input still carries a value in a form POST: its name is checked too
    ...document.querySelectorAll("form input[type=hidden]"),
  ];
  const found = [];
  for (const el of editable) {
    // a disabled control is never submitted; a read-only one is, so it is checked
    if (el.hasAttribute("disabled")) continue;
    const labels = el.labels ? [...el.labels].map((l) => l.textContent ?? "") : [];
    const labelledBy = (el.getAttribute("aria-labelledby") ?? "")
      .split(/\s+/)
      .filter(Boolean)
      .map((id) => document.getElementById(id)?.textContent ?? "");
    const words = [
      el.getAttribute("name"),
      el.id,
      el.getAttribute("aria-label"),
      el.getAttribute("placeholder"),
      ...labels,
      ...labelledBy,
    ]
      .filter(Boolean)
      .join(" ");
    // hidden form fields: only the field name is a write
    const subject = el.getAttribute("type") === "hidden" ? (el.getAttribute("name") ?? "") : words;
    if (vocabulary.test(subject)) found.push(`${el.tagName.toLowerCase()} "${subject.trim().slice(0, 80)}"`);
  }
  return found;
}

const AXE_TAGS = ["wcag2a", "wcag2aa", "wcag21a", "wcag21aa", "wcag22aa", "best-practice"];
const pagesChecked = [];
const a11yProblems = [];

/** Every portal page: no editable price control, axe clean (serious/critical), optional screenshot. */
async function settle(page) {
  await page.waitForLoadState("load");
  // hydration done: the router marks the document once the client took over
  await page.waitForFunction(() => document.readyState === "complete", null, { timeout: 15_000 });
  await page.waitForTimeout(400);
}

async function inspect(page, label, shot) {
  await settle(page);
  const prices = await page.evaluate(editablePriceControls);
  if (prices.length) die(`${label}: editable price control(s): ${prices.join("; ")}`);
  await page.addScriptTag({ content: axeSource });
  const violations = await page.evaluate(async (tags) => {
    const r = await window.axe.run(document, { runOnly: { type: "tag", values: tags } });
    return r.violations
      .filter((v) => v.impact === "serious" || v.impact === "critical")
      .map((v) => `${v.id} (${v.nodes.length}): ${v.nodes[0]?.target.join(" ")}`);
  }, AXE_TAGS);
  const theme = await page.evaluate(() => document.documentElement.dataset.theme);
  if (violations.length) a11yProblems.push(`${label} [${theme}]: ${violations.join("; ")}`);
  pagesChecked.push(`${label} [${theme}]`);
  if (SHOTS && shot) {
    mkdirSync(join(SHOTS, theme ?? "dark"), { recursive: true });
    await page.screenshot({ path: join(SHOTS, theme ?? "dark", `${shot}.png`), fullPage: true });
  }
}

async function signIn(page, email) {
  const since = Date.now();
  await page.goto(`${BASE}/`);
  await page.getByLabel("Work e-mail").fill(email);
  await page.getByRole("button", { name: "Send me a sign-in link" }).click();
  await page.waitForURL(/sent=1/);
  const link = await magicLink(email, since);
  await page.goto(link.replace(/^https?:\/\/[^/]+/, BASE));
  await page.waitForURL(/\/hello/);
}

/** Enrols or presents the provider factor in the portal's own page. */
async function secondFactor(page, email, shot) {
  const key = `owner:${email}`;
  if (!/\/provider\/2fa/.test(page.url())) return;
  if (await page.getByRole("button", { name: "Set up an authenticator app" }).isVisible()) {
    if (shot) await inspect(page, "2fa (enrol)", "2fa-enrol");
    await page.getByRole("button", { name: "Set up an authenticator app" }).click();
    const secret = (await page.getByTestId("totp-secret").textContent())?.trim() ?? die("no secret shown");
    state[key] = secret;
    save();
    await page.getByLabel("Six-digit code").fill(totp(secret));
    await page.getByRole("button", { name: "Confirm" }).click();
    await page.getByTestId("recovery-codes").waitFor();
    const codes = await page.getByTestId("recovery-codes").locator("li").count();
    if (codes !== 10) die(`expected 10 recovery codes, saw ${codes}`);
    await page.getByRole("link", { name: "Continue to the portal" }).click();
    ok(`${email}: authenticator enrolled in the portal (10 recovery codes shown once)`);
  } else {
    const secret = state[key] ?? die(`${email} is enrolled but ${STATE} holds no secret for it`);
    for (const shift of [0, 1, 2]) {
      await page.getByLabel("Six-digit code").fill(totp(secret, shift));
      await page.getByRole("button", { name: "Continue" }).click();
      await page
        .waitForURL((u) => !u.pathname.startsWith("/provider/2fa"), { timeout: 5_000 })
        .catch(() => undefined);
      if (!/\/provider\/2fa/.test(page.url())) break;
    }
    if (/\/provider\/2fa/.test(page.url())) die(`${email}: the factor was refused`);
    ok(`${email}: second factor presented in the portal`);
  }
  await page.waitForURL((u) => !u.pathname.startsWith("/provider/2fa"));
}

async function openPortal(page, email, shot) {
  await page.goto(`${BASE}/provider`);
  await page.waitForURL(/\/provider\/(2fa|[a-z0-9-]+)/);
  await settle(page);
  await secondFactor(page, email, shot);
}

/** Picks an option of a kit Select (Kobalte listbox) by its label within `scope`. */
async function choose(page, scope, label, option) {
  const trigger = scope.getByRole("button", { name: new RegExp(`^${label}`) });
  if ((await trigger.textContent())?.trim() === option) return;
  await trigger.click();
  await page.getByRole("option", { name: option, exact: true }).click();
}

/** Waits for the form's result line; a problem instead of "Saved." fails the run with its text. */
async function saved(scope, what) {
  const result = scope.locator('[data-testid="form-ok"], [data-testid="form-error"]').first();
  await result.waitFor({ timeout: 30_000 });
  if ((await result.getAttribute("data-testid")) === "form-error") {
    await scope
      .page()
      .screenshot({ path: join(root, "target", "provider-portal-failure.png"), fullPage: true })
      .catch(() => undefined);
    die(`${what} on ${scope.page().url()}: ${(await result.textContent())?.trim()}`);
  }
}

async function api(page, method, path, data, headers = {}) {
  const r = await page.request.fetch(`${BASE}${path}`, {
    method,
    data,
    headers: { accept: "application/json", ...headers },
  });
  let json = null;
  try {
    json = await r.json();
  } catch {
    json = null;
  }
  return { status: r.status(), json };
}

async function until(what, fn, ms = 60_000) {
  const start = Date.now();
  while (Date.now() - start < ms) {
    if (await fn()) return Date.now() - start;
    await new Promise((r) => setTimeout(r, 500));
  }
  return die(`${what}: not within ${ms / 1000} s`);
}

const browser = await chromium.launch();
try {
  // ── 0. the known-bad control for the price check ────────────────────────────────────────────────
  {
    const ctx = await browser.newContext();
    const page = await ctx.newPage();
    await page.setContent(
      `<form><label for="p">Hourly price</label><input id="p" name="x"><input name="price_minor">
       <select name="billing_mode"><option>team_rate</option></select><input type="hidden" name="rate_minor" value="1">
       <label>Customers at once <input name="concurrency"></label></form>`,
    );
    const found = await page.evaluate(editablePriceControls);
    if (found.length !== 4 || found.some((f) => f.includes("concurrency")))
      die(
        `control: the price check found ${JSON.stringify(found)} on the known-bad page (want 4, never concurrency)`,
      );
    ok("control: the price check finds all 4 planted price controls and not 'concurrency'");
    await ctx.close();
  }

  // ── 1. Sample Agency's owner: sign in, second factor, desk ───────────────────────────────────────────
  const ctx = await browser.newContext({ viewport: { width: 1280, height: 900 } });
  const page = await ctx.newPage();
  const consoleErrors = [];
  page.on("console", (m) => {
    if (m.type() === "error") consoleErrors.push(m.text());
  });
  await signIn(page, OWNER);
  await page.getByTestId("open-portal").click();
  await page.waitForURL(/\/provider\/(2fa|[a-z0-9-]+)/);
  await settle(page);
  await secondFactor(page, OWNER, true);
  await page.goto(`${BASE}/provider/${PROVIDER}`);
  await page.getByTestId("desk-counts").waitFor();
  await inspect(page, "desk", "desk");
  ok(`${OWNER} reached ${PROVIDER}'s desk (no staff session involved)`);

  // ── 2. lists ─────────────────────────────────────────────────────────────────────────────────────
  for (const [path, shot] of [
    ["catalog/agents", "agents"],
    ["catalog/humans", "humans"],
    ["catalog/teams", "teams"],
    ["releases", "releases"],
    ["operators", "operators"],
  ]) {
    await page.goto(`${BASE}/provider/${PROVIDER}/${path}`);
    await inspect(page, path, shot);
  }
  const agentRows = await (await api(page, "GET", `/v1/provider/${PROVIDER}/catalog/agents`)).json.items;
  ok(`lists render: ${agentRows.length} agents, humans, teams, releases, operators`);

  // ── 3. edit an agent's profile ───────────────────────────────────────────────────────────────────
  await page.goto(`${BASE}/provider/${PROVIDER}/catalog/agents/${AGENT}`);
  await page.getByTestId("agent-profile-form").waitFor();
  await inspect(page, `agent ${AGENT}`, "agent-editor");
  const before = (await api(page, "GET", `/v1/provider/${PROVIDER}/catalog/agents/${AGENT}`)).json;
  const marker = `Portal edit ${run}.`;
  const form = page.getByTestId("agent-profile-form");
  await form.getByLabel("Card blurb").fill(marker);
  await form.getByRole("button", { name: "Save" }).click();
  await saved(form, "form");
  const after = (await api(page, "GET", `/v1/provider/${PROVIDER}/catalog/agents/${AGENT}`)).json;
  if (after.card_blurb !== marker) die(`card blurb not saved: ${after.card_blurb}`);
  await page.reload();
  if ((await page.getByTestId("agent-profile-form").getByLabel("Card blurb").inputValue()) !== marker)
    die("the saved card blurb is not shown after a reload");
  await form.getByLabel("Card blurb").fill(before.card_blurb);
  await form.getByRole("button", { name: "Save" }).click();
  await saved(form, "form");
  ok(`${AGENT}: card blurb edited, saved, shown after reload, restored (If-Match revisions)`);

  // ── 4. Operated → Automated (consequences dialog) → Operated ────────────────────────────────────
  await page.goto(`${BASE}/provider/${PROVIDER}/catalog/agents/${SWITCH_AGENT}`);
  const mode = page.getByTestId("agent-mode");
  await mode.waitFor();
  const opBefore = (await api(page, "GET", `/v1/provider/${PROVIDER}/catalog/agents/${SWITCH_AGENT}`)).json;
  if (!opBefore.managed) die(`${SWITCH_AGENT} should start Operated`);
  await mode.getByRole("button", { name: "Switch to Automated…" }).click();
  const dialog = page.getByRole("dialog", { name: "Switch this agent to Automated?" });
  await dialog.waitFor();
  await inspect(page, "automated dialog", "automated-dialog");
  await dialog.getByRole("button", { name: "Switch to Automated" }).click();
  // the checkbox is required: the browser keeps the form until it is ticked
  if (!(await dialog.isVisible())) die("the dialog submitted without the responsibility checkbox");
  await dialog.getByText("I understand.").click();
  await dialog.getByRole("button", { name: "Switch to Automated" }).click();
  await until("Automated", async () => {
    const a = (await api(page, "GET", `/v1/provider/${PROVIDER}/catalog/agents/${SWITCH_AGENT}`)).json;
    return a.managed === false;
  });
  await page.reload();
  await mode.getByText("This agent is Automated.").waitFor();
  await mode.getByRole("button", { name: "Switch to Operated" }).click();
  await until("Operated again", async () => {
    const a = (await api(page, "GET", `/v1/provider/${PROVIDER}/catalog/agents/${SWITCH_AGENT}`)).json;
    return a.managed === true && a.default_operator?.slug === opBefore.default_operator?.slug;
  });
  ok(`${SWITCH_AGENT}: Automated through the consequences dialog (checkbox required), back to Operated`);

  // ── 5. team members: add an operated agent with its operator, then remove it ─────────────────────
  await page.goto(`${BASE}/provider/${PROVIDER}/catalog/teams/${TEAM}`);
  const members = page.getByTestId("team-members-form");
  await members.waitFor();
  await inspect(page, `team ${TEAM}`, "team-editor");
  const teamBefore = (await api(page, "GET", `/v1/provider/${PROVIDER}/catalog/teams/${TEAM}`)).json;
  const candidate =
    agentRows.find(
      (a) => a.managed && !teamBefore.members.some((m) => m.slug === a.slug) && a.slug === SWITCH_AGENT,
    ) ?? die(`${SWITCH_AGENT} is already in ${TEAM}`);
  const add = page.getByTestId("member-add");
  await choose(page, add, "Human or agent", `${candidate.name} (Operated agent)`);
  await choose(page, add, "Operator", opBefore.default_operator.display);
  await members.getByRole("button", { name: "Save members" }).click();
  await saved(members, "members");
  const teamAdded = (await api(page, "GET", `/v1/provider/${PROVIDER}/catalog/teams/${TEAM}`)).json;
  if (
    !teamAdded.members.some(
      (m) => m.slug === candidate.slug && m.operator?.slug === opBefore.default_operator.slug,
    )
  )
    die(`${candidate.slug} not added to ${TEAM} with its operator`);
  await page.reload();
  await page.getByTestId(`member-${candidate.slug}`).getByText("Remove from the team").click();
  await members.getByRole("button", { name: "Save members" }).click();
  await saved(members, "members");
  const teamAfter = (await api(page, "GET", `/v1/provider/${PROVIDER}/catalog/teams/${TEAM}`)).json;
  // the members nobody touched come back exactly as they were (two saves through the editor)
  const seat = (m) =>
    JSON.stringify([m.id, m.kind, m.slug, m.role, m.instances, m.managed, m.operator?.slug, m.team_only]);
  if (JSON.stringify(teamAfter.members.map(seat)) !== JSON.stringify(teamBefore.members.map(seat)))
    die(
      `untouched members changed: ${JSON.stringify(teamBefore.members)} → ${JSON.stringify(teamAfter.members)}`,
    );
  ok(
    `${TEAM}: ${candidate.slug} added with operator ${opBefore.default_operator.slug}, then removed (row kept)`,
  );

  // ── 6. operators: certify and revoke ────────────────────────────────────────────────────────────
  await page.goto(`${BASE}/provider/${PROVIDER}/operators`);
  const ops = (await api(page, "GET", `/v1/provider/${PROVIDER}/operators`)).json.items;
  const op = ops.find((o) => o.member) ?? die("no operator member");
  const certifiable = agentRows.find((a) => a.managed && !op.certified_for.some((c) => c.agent === a.slug));
  if (certifiable) {
    const card = page.getByTestId(`operator-${op.slug}`);
    await choose(page, card, "Agent", certifiable.name);
    await card.getByRole("button", { name: "Certify" }).click();
    await saved(card, "card");
    await card.getByRole("button", { name: `Revoke ${certifiable.name}` }).click();
    await until("revoked", async () => {
      const o = (await api(page, "GET", `/v1/provider/${PROVIDER}/operators`)).json.items.find(
        (x) => x.slug === op.slug,
      );
      return !o.certified_for.some((c) => c.agent === certifiable.slug);
    });
    ok(`${op.slug}: certified for ${certifiable.slug}, then revoked`);
  } else {
    ok(`${op.slug} is certified for every operated agent already (certify step skipped)`);
  }

  // ── 7. List on Ever Now, a console price, read-only in the portal, Edit in Ever Now ──────────────
  const ws = await api(page, "GET", `/v1/provider/${PROVIDER}/ever-now/workspace`);
  if (ws.status !== 200) die(`workspace: ${ws.status} (is EVER_OPS_FLAGS=ever_now.seller_workspace set?)`);
  if (!ws.json.linked) {
    const opened = await (
      await fetch(`${NOW}/_console/workspaces`, {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: JSON.stringify({ name: PROVIDER, payee_kind: "seller_of_record" }),
      })
    ).json();
    const linked = await api(page, "PUT", `/v1/provider/${PROVIDER}/ever-now/workspace`, {
      workspace_ref: opened.workspace_id,
      credential: opened.credential,
    });
    if (linked.status !== 200) die(`link workspace: ${linked.status} ${JSON.stringify(linked.json)}`);
    ok(`seller workspace ${opened.workspace_id} linked (credential never answered back)`);
  }
  await page.goto(`${BASE}/provider/${PROVIDER}/catalog/agents/${AGENT}`);
  await page.getByRole("button", { name: "List on Ever Now" }).click();
  await until("listed on Ever Now", async () => {
    const l = await api(page, "GET", `/v1/provider/${PROVIDER}/ever-now/listings/agents/${AGENT}`);
    return l.json?.link?.sync_state === "active";
  });
  const handle = (await api(page, "GET", `/v1/provider/${PROVIDER}/ever-now/listings/agents/${AGENT}`)).json
    .link.handle;
  const priced = await fetch(`${NOW}/_console/accounts/${handle}/listing`, {
    method: "PUT",
    headers: { "content-type": "application/json" },
    body: JSON.stringify({
      price_minor: 2900,
      currency: "USD",
      block_discounts: [{ hours: 40, discount_bps: 1000 }],
    }),
  });
  if (!priced.ok) die(`console price: ${priced.status}`);
  const mirrorMs = await until("price mirrored", async () => {
    const m = await api(page, "GET", `/v1/provider/${PROVIDER}/catalog/agents/${AGENT}/price-mirror`);
    return m.json?.listing?.hourly?.amount_minor === 2900;
  });
  await page.reload();
  const pricing = page.getByTestId("pricing");
  await pricing.getByText("$29").first().waitFor();
  await pricing.getByText("10 % off from 40 h").waitFor();
  await inspect(page, `agent ${AGENT} (listed, mirrored price)`, "agent-editor-priced");
  const edit = pricing.getByTestId("edit-in-ever-now");
  const href = await edit.getAttribute("href");
  if (href !== `${NOW}/console/accounts/${handle}`) die(`Edit in Ever Now points at ${href}`);
  const [consolePage] = await Promise.all([ctx.waitForEvent("page"), edit.click()]);
  await consolePage.waitForLoadState();
  const consoleText = await consolePage.getByTestId("console-listing").textContent();
  if (!consoleText?.includes("2900")) die("the seller console page does not show the listing");
  if (SHOTS) {
    mkdirSync(join(SHOTS, "dark"), { recursive: true });
    await consolePage.screenshot({ path: join(SHOTS, "dark", "ever-now-console-fake.png") });
  }
  await consolePage.close();
  ok(
    `${AGENT} listed on Ever Now from the portal; console price → portal mirror in ${mirrorMs} ms; Edit in Ever Now opens ${href}`,
  );

  // ── 8. prices page: read-only ────────────────────────────────────────────────────────────────────
  await page.goto(`${BASE}/provider/${PROVIDER}/catalog/prices`);
  await page.getByTestId("price-mirror").getByText("$29").first().waitFor();
  await inspect(page, "prices", "prices");
  const inputs = await page
    .getByTestId("price-mirror")
    .locator("input, textarea, select, [contenteditable]")
    .count();
  if (inputs !== 0) die(`the prices page holds ${inputs} input(s)`);
  ok("prices page: the mirrored $29 with its read time, no input at all, Edit in Ever Now per listing");

  // ── 9. the API refuses a price from the portal's origin (control on the write side) ──────────────
  const agentNow = (await api(page, "GET", `/v1/provider/${PROVIDER}/catalog/agents/${AGENT}`)).json;
  const rate = await api(
    page,
    "PATCH",
    `/v1/provider/${PROVIDER}/catalog/agents/${AGENT}`,
    { rate_minor: 100 },
    {
      "if-match": agentNow.rev,
    },
  );
  const teamNow = (await api(page, "GET", `/v1/provider/${PROVIDER}/catalog/teams/${TEAM}`)).json;
  const mode2 = await api(
    page,
    "PATCH",
    `/v1/provider/${PROVIDER}/catalog/teams/${TEAM}`,
    { billing_mode: "team_rate" },
    {
      "if-match": teamNow.rev,
    },
  );
  const refusedFor = (r, field) =>
    r.status === 422 && r.json?.code === "validation" && JSON.stringify(r.json).includes(field);
  if (!refusedFor(rate, "rate_minor") || !refusedFor(mode2, "billing_mode"))
    die(
      `a price was not refused: agent rate ${JSON.stringify(rate)}, team billing_mode ${JSON.stringify(mode2)}`,
    );
  ok("the API refuses an agent rate and a team billing mode from the portal's origin (422, 422)");

  // ── 10. light theme pass (axe both themes) ──────────────────────────────────────────────────────
  await ctx.addCookies([{ name: "ops_theme", value: "light", url: BASE }]);
  for (const [path, shot] of [
    ["", "desk"],
    [`catalog/agents/${AGENT}`, "agent-editor-priced"],
    [`catalog/teams/${TEAM}`, "team-editor"],
    ["catalog/prices", "prices"],
  ]) {
    await page.goto(`${BASE}/provider/${PROVIDER}/${path}`);
    await inspect(page, `${path || "desk"} (light)`, shot);
  }
  await ctx.addCookies([{ name: "ops_theme", value: "dark", url: BASE }]);
  // phone width
  await page.setViewportSize({ width: 375, height: 800 });
  await page.goto(`${BASE}/provider/${PROVIDER}/catalog/agents/${AGENT}`);
  await inspect(page, `agent ${AGENT} (375 px)`, "agent-editor-375");
  await page.setViewportSize({ width: 1280, height: 900 });

  // ── 11. provider isolation ──────────────────────────────────────────────────────────────────────
  const octx = await browser.newContext({ viewport: { width: 1280, height: 900 } });
  const other = await octx.newPage();
  await signIn(other, OTHER_OWNER);
  await openPortal(other, OTHER_OWNER, false);
  const otherAgents = (await api(other, "GET", `/v1/provider/${OTHER}/catalog/agents`)).json.items ?? [];
  const victim = otherAgents[0] ?? die(`${OTHER} has no agent`);
  // positive control: its own owner sees and edits it in the portal
  await other.goto(`${BASE}/provider/${OTHER}/catalog/agents/${victim.slug}`);
  const oform = other.getByTestId("agent-profile-form");
  await oform.waitFor();
  const victimBlurb = victim.card_blurb;
  await oform.getByLabel("Card blurb").fill(`Own edit ${run}.`);
  await oform.getByRole("button", { name: "Save" }).click();
  await saved(oform, "oform");
  await oform.getByLabel("Card blurb").fill(victimBlurb || "Restored.");
  await oform.getByRole("button", { name: "Save" }).click();
  await saved(oform, "oform");
  ok(`control: ${OTHER}'s owner sees and edits ${victim.slug} in the portal`);
  // Sample Agency's owner on the other provider's pages: a refusal, none of its names
  for (const path of ["", "catalog/agents", `catalog/agents/${victim.slug}`, "catalog/prices", "operators"]) {
    await page.goto(`${BASE}/provider/${OTHER}/${path}`);
    await page.getByTestId("refused").waitFor();
    const html = await page.content();
    for (const a of otherAgents) if (html.includes(a.name)) die(`${OTHER}/${path} leaked ${a.name}`);
  }
  await inspect(page, `refusal on ${OTHER}`, "refused");
  // and the other way round
  await other.goto(`${BASE}/provider/${PROVIDER}/catalog/agents/${AGENT}`);
  await other.getByTestId("refused").waitFor();
  if ((await other.content()).includes(after.name)) die(`${PROVIDER}'s agent leaked to ${OTHER}'s owner`);
  // the API itself refuses the read (the portal's own membership check is not the only guard)
  for (const path of ["catalog/agents", `catalog/agents/${victim.slug}`, "operators", "releases"]) {
    const r = await api(page, "GET", `/v1/provider/${OTHER}/${path}`);
    if (r.status !== 403 || r.json?.code !== "not_provider_member")
      die(`API read of ${OTHER}/${path} as ${OWNER}: ${r.status} ${r.json?.code}`);
  }
  ok(
    `isolation (reads): ${PROVIDER} ↔ ${OTHER} pages show only a refusal and none of the other's names; the API answers 403 not_provider_member`,
  );
  // a forged form: Sample Agency's own editor, retargeted at the other provider's agent
  const victimRev = (await api(other, "GET", `/v1/provider/${OTHER}/catalog/agents/${victim.slug}`)).json.rev;
  await page.goto(`${BASE}/provider/${PROVIDER}/catalog/agents/${AGENT}`);
  const forged = page.getByTestId("agent-profile-form");
  await forged.waitFor();
  await page.evaluate(
    ([p, s, r]) => {
      const f = document.querySelector('[data-testid="agent-profile-form"]');
      f.querySelector('input[name="provider"]').value = p;
      f.querySelector('input[name="slug"]').value = s;
      f.querySelector('input[name="rev"]').value = r;
    },
    [OTHER, victim.slug, victimRev],
  );
  await forged.getByLabel("Card blurb").fill(`FORGED ${run}`);
  await forged.getByRole("button", { name: "Save" }).click();
  const refusal = forged.getByTestId("form-error");
  await refusal.waitFor();
  const code = await refusal.getAttribute("data-code");
  if (code !== "not_provider_member") die(`forged write answered ${code}`);
  const victimAfter = (await api(other, "GET", `/v1/provider/${OTHER}/catalog/agents/${victim.slug}`)).json;
  if (victimAfter.card_blurb?.includes("FORGED") || victimAfter.rev !== victimRev)
    die(`${OTHER}'s agent changed under a forged form`);
  ok(
    `isolation (writes): a form forged at ${OTHER}/${victim.slug} is refused (not_provider_member), the agent unchanged`,
  );
  await octx.close();

  if (consoleErrors.length) die(`browser console errors: ${consoleErrors.slice(0, 5).join(" | ")}`);
  if (a11yProblems.length) die(`axe (serious/critical):\n  ${a11yProblems.join("\n  ")}`);
  ok(
    `axe: ${pagesChecked.length} page views clean (serious/critical), dark and light; 0 browser console errors`,
  );
  ok(`no editable price control on any of ${pagesChecked.length} page views`);
  console.log(
    `provider-portal: green — ${PROVIDER} edited its definitions in the portal; no price editable; isolation holds`,
  );
} finally {
  await browser.close();
}
