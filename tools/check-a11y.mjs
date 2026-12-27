#!/usr/bin/env node
// SPDX-License-Identifier: Apache-2.0
// The a11y gate (testing-strategy §2.3 "a11y", §3.2 job `a11y`; ui-kit-spec §5): axe-core in a real
// Chromium on every route of the built gallery and of the apps' public routes, in BOTH themes, with
// zero serious/critical violations allowed. It also proves the theme rules in a browser:
// with no stored choice the page is dark even when the OS prefers light; light only by the cookie;
// the toggle flips the page, mirrors to localStorage and the choice survives a reload.
// The signed-in screens of the customer area and the operator console (/activate/<token>, /engagements,
// /engagements/<id>/overview, /console) are checked too, with content: the web app reads a stand-in API with
// fixed data (tools/a11y-fixture-api.mjs) through a planted session cookie.
//
// Usage (after `pnpm build`):
//   node tools/check-a11y.mjs [--self-test] [--screenshots <dir>]
//   --self-test     first runs axe on tools/fixtures/a11y/bad.html — it MUST report serious/critical
//                   violations (the known-bad control); a checker that cannot see them fails.
//   --screenshots   writes 375 px full-page PNGs of every gallery route in both themes (+ a 1280 px
//                   overview) for design review and the CI artifact.
import { existsSync, mkdirSync, readFileSync } from "node:fs";
import { createRequire } from "node:module";
import { dirname, join } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import {
  ENDED_ENGAGEMENT,
  FIXTURE_ACTIVATION,
  FIXTURE_SESSION,
  LIVE_ENGAGEMENT,
  startFixtureApi,
} from "./a11y-fixture-api.mjs";

const here = dirname(fileURLToPath(import.meta.url));
const repo = join(here, "..");
const require = createRequire(import.meta.url);
const axeSource = readFileSync(require.resolve("axe-core/axe.min.js"), "utf8");
const { chromium } = await import("playwright");

const args = process.argv.slice(2);
const selfTest = args.includes("--self-test");
const shotsAt = args.indexOf("--screenshots");
const shotsDir = shotsAt >= 0 ? args[shotsAt + 1] : null;
const FAILING = new Set(["serious", "critical"]);
const TAGS = ["wcag2a", "wcag2aa", "wcag21a", "wcag21aa", "wcag22aa", "best-practice"];

/** Runs axe on the page; returns the violations (all impacts). */
async function axe(page) {
  await page.addScriptTag({ content: axeSource });
  return page.evaluate(async (tags) => {
    // Hidden disclosure content (usage, do / don't) is checked too.
    for (const d of document.querySelectorAll("details")) d.open = true;
    const result = await /** @type {any} */ (window).axe.run(document, {
      runOnly: { type: "tag", values: tags },
    });
    return result.violations.map((v) => ({
      id: v.id,
      impact: v.impact,
      help: v.help,
      nodes: v.nodes.length,
      targets: v.nodes.slice(0, 3).map((n) => n.target.join(" ")),
    }));
  }, TAGS);
}

/** Relative luminance of the computed body background. */
async function backgroundLuminance(page) {
  return page.evaluate(() => {
    const probe = document.createElement("canvas").getContext("2d");
    if (!probe) return -1;
    probe.fillStyle = getComputedStyle(document.body).backgroundColor;
    probe.fillRect(0, 0, 1, 1);
    const [r, g, b] = probe.getImageData(0, 0, 1, 1).data;
    const c = (v) => {
      const s = v / 255;
      return s <= 0.03928 ? s / 12.92 : ((s + 0.055) / 1.055) ** 2.4;
    };
    return 0.2126 * c(r) + 0.7152 * c(g) + 0.0722 * c(b);
  });
}

async function serve(appDir, port, kind, service) {
  const entry = join(repo, appDir, "dist", "server", "entry-server.js");
  if (!existsSync(entry)) throw new Error(`${appDir} is not built (${entry} missing) — run pnpm build first`);
  process.env.EVER_OPS_API_URL = FIXTURE_API;
  process.env[kind === "admin" ? "EVER_OPS_ADMIN_PORT" : "EVER_OPS_WEB_PORT"] = String(port);
  process.env.EVER_OPS_BIND = "127.0.0.1";
  delete process.env.EVER_OPS_PUBLIC_URL;
  delete process.env.EVER_OPS_ADMIN_URL;
  const { startServer } = await import(
    pathToFileURL(join(repo, "packages/runtime/serve/src/serve.mjs")).href
  );
  return startServer({ appDir: join(repo, appDir), kind, service });
}

/** The stand-in API every app of this run reads (a signed-out page never calls it). */
const FIXTURE_API = "http://127.0.0.1:3189";

const problems = [];
const report = [];

/** axe on an opened overlay (dialog, menu, waiver): the same zero serious/critical rule. */
async function checkOpen(page, theme, name) {
  const failing = (await axe(page)).filter((v) => FAILING.has(v.impact));
  report.push(
    `${failing.length === 0 ? "ok  " : "FAIL"} ${theme.padEnd(5)} ${name}: ${failing.length} serious/critical`,
  );
  for (const v of failing)
    problems.push(
      `${theme} ${name}: [${v.impact}] ${v.id} — ${v.help} (${v.nodes}× ${v.targets.join(" | ")})`,
    );
}

const browser = await chromium.launch();
try {
  if (selfTest) {
    const page = await browser.newPage();
    await page.setContent(readFileSync(join(here, "fixtures/a11y/bad.html"), "utf8"));
    const found = (await axe(page)).filter((v) => FAILING.has(v.impact));
    const ids = found.map((v) => v.id).sort();
    const expected = ["button-name", "color-contrast", "image-alt", "link-name"];
    const ok = expected.every((id) => ids.includes(id));
    console.log(
      `${ok ? "ok  " : "FAIL"} control: bad.html → ${ids.join(", ") || "no serious/critical violations"}`,
    );
    if (!ok)
      problems.push(`control: expected ${expected.join(", ")}; axe reported ${ids.join(", ") || "nothing"}`);
    await page.close();
  }

  const servers = [
    await startFixtureApi(Number(new URL(FIXTURE_API).port)),
    await serve("packages/kit/gallery", 3190, "web", "ever-ui-gallery"),
    await serve("apps/web", 3191, "web", "ever-ops-web"),
    await serve("apps/admin", 3192, "admin", "ever-ops-admin"),
  ];
  try {
    const gallery = "http://127.0.0.1:3190";
    const web = "http://127.0.0.1:3191";
    const index = await (await fetch(`${gallery}/`)).text();
    const slugs = [...new Set([...index.matchAll(/href="\/c\/([a-z0-9-]+)"/g)].map((m) => m[1]))];
    if (slugs.length < 10)
      problems.push(`gallery: only ${slugs.length} component routes found (green by absence is red)`);
    const targets = [
      ...[["gallery /", `${gallery}/`], ...slugs.map((s) => [`gallery /c/${s}`, `${gallery}/c/${s}`])],
      ["web /", `${web}/`],
      ["web /?sent=1", `${web}/?sent=1`],
      ["web /?error=invalid_link", `${web}/?error=invalid_link`],
      ["admin /", "http://127.0.0.1:3192/"],
      // The activation door, signed out: an unknown link, and a known one with its sign-in choices.
      ["web /activate/<unknown>", `${web}/activate/not-a-link`, false, '[data-testid="activation-invalid"]'],
      [
        "web /activate/<token>",
        `${web}/activate/${FIXTURE_ACTIVATION}`,
        false,
        '[data-testid="activation-signin"]',
      ],
      // Signed in (the planted session). Each names an element that only the screen itself renders, so a
      // redirect to the sign-in page can never pass for it (green by absence is red). These stay last: the
      // session cookie is planted at the first of them.
      ...[
        ["/activate/<token>", `/activate/${FIXTURE_ACTIVATION}`, '[data-testid="activation-redeem"]'],
        ["/engagements", "/engagements", '[data-testid="engagements"] li'],
        [
          "/engagements/<live>/overview",
          `/engagements/${LIVE_ENGAGEMENT}/overview`,
          '[data-testid="instances"] li',
        ],
        [
          "/engagements/<ended>/overview",
          `/engagements/${ENDED_ENGAGEMENT}/overview`,
          '[data-testid="offboarding"] ol li',
        ],
        ["/console", "/console", '[data-testid="queue"] li'],
      ].map(([label, path, must]) => [`web ${label} (signed in)`, `${web}${path}`, true, must]),
    ];

    for (const theme of ["dark", "light"]) {
      // The OS is set to the OPPOSITE of the theme under test: it must never matter.
      const context = await browser.newContext({
        colorScheme: theme === "dark" ? "light" : "dark",
        viewport: { width: 375, height: 812 },
      });
      // Cookies are per host, not per port: one explicit choice covers the gallery and both apps.
      if (theme === "light")
        await context.addCookies([{ name: "ops_theme", value: "light", domain: "127.0.0.1", path: "/" }]);
      const page = await context.newPage();
      // A console error (a failed hydration, a thrown component) fails the route like a violation.
      const consoleErrors = [];
      page.on("pageerror", (e) => consoleErrors.push(e.message));
      page.on("console", (m) => {
        if (m.type() === "error") consoleErrors.push(m.text());
      });
      for (const [name, url, signedIn, must] of targets) {
        consoleErrors.length = 0;
        if (signedIn)
          await context.addCookies([
            { name: "ops_web", value: FIXTURE_SESSION, domain: "127.0.0.1", path: "/" },
          ]);
        const res = await page.goto(url, { waitUntil: "networkidle" });
        if (!res || res.status() >= 400) {
          problems.push(`${theme} ${name}: HTTP ${res?.status()}`);
          continue;
        }
        if (must && (await page.locator(must).count()) === 0) {
          problems.push(`${theme} ${name}: the screen did not render (${must} is missing at ${page.url()})`);
          continue;
        }
        const attr = await page.evaluate(() => document.documentElement.getAttribute("data-theme"));
        const lum = await backgroundLuminance(page);
        const themeOk = attr === theme && (theme === "dark" ? lum < 0.05 : lum > 0.8);
        if (!themeOk)
          problems.push(`${theme} ${name}: data-theme=${attr}, background luminance ${lum.toFixed(3)}`);
        for (const e of consoleErrors)
          problems.push(`${theme} ${name}: console error — ${e.split(/\r?\n/)[0]}`);
        const violations = await axe(page);
        const failing = violations.filter((v) => FAILING.has(v.impact));
        const minor = violations.length - failing.length;
        report.push(
          `${failing.length === 0 && themeOk ? "ok  " : "FAIL"} ${theme.padEnd(5)} ${name}: ${failing.length} serious/critical, ${minor} moderate/minor`,
        );
        for (const v of failing)
          problems.push(
            `${theme} ${name}: [${v.impact}] ${v.id} — ${v.help} (${v.nodes}× ${v.targets.join(" | ")})`,
          );
        for (const v of violations.filter((x) => !FAILING.has(x.impact)))
          report.push(`       ${v.impact} ${v.id} (${v.nodes}×) ${v.targets.join(" | ")}`);
        if (shotsDir && name.startsWith("gallery")) {
          const file = name === "gallery /" ? "index" : name.replace("gallery /c/", "");
          mkdirSync(join(shotsDir, theme), { recursive: true });
          await page.screenshot({ path: join(shotsDir, theme, `${file}-375.png`), fullPage: true });
        }
        // Open states: every overlay trigger the gallery marks, and the gate picker's No-gate waiver.
        if (name.startsWith("gallery /c/")) {
          const opened = [];
          // Everything that opens a popup (dialog, menu, listbox) plus what the gallery marks explicitly.
          const openers = await page.locator("[data-gallery-open], button[aria-haspopup]").all();
          for (const opener of openers) {
            const label = (await opener.textContent())?.trim() ?? "overlay";
            await opener.click();
            opened.push(label);
            await page.waitForSelector('[role="dialog"], [role="menu"]', { timeout: 3000 }).catch(() => null);
            await checkOpen(page, theme, `${name} [${label}]`);
            await page.keyboard.press("Escape");
            await page.waitForTimeout(200);
          }
          if ((await page.locator("[data-gate-picker]").count()) > 0) {
            // The radio input is visually hidden (Kobalte); activate it the way a keyboard user's Space would.
            await page.locator('[data-gate-picker] input[value="no_gate"]').evaluate((el) => el.click());
            const shown = await page.waitForSelector('[role="dialog"]', { timeout: 3000 }).catch(() => null);
            if (!shown) problems.push(`${theme} ${name}: the No-gate waiver dialog did not open`);
            opened.push("No gate waiver");
            await checkOpen(page, theme, `${name} [No gate waiver]`);
            if (shotsDir)
              await page.screenshot({
                path: join(shotsDir, theme, "gate-mode-waiver-375.png"),
                fullPage: false,
              });
            await page.keyboard.press("Escape");
            await page.waitForTimeout(200);
          }
          if (opened.length > 0) report.push(`       opened: ${opened.join(", ")}`);
        }
      }
      if (shotsDir) {
        await page.setViewportSize({ width: 1280, height: 900 });
        await page.goto(`${gallery}/`, { waitUntil: "networkidle" });
        await page.screenshot({ path: join(shotsDir, theme, "index-1280.png"), fullPage: true });
      }
      await context.close();
    }

    // The toggle end to end (JS on): dark by default although the OS prefers light; one press flips
    // the page and mirrors to localStorage; the cookie set by POST /theme survives a reload.
    {
      const context = await browser.newContext({ colorScheme: "light" });
      const page = await context.newPage();
      await page.goto(`${gallery}/c/theme`, { waitUntil: "networkidle" });
      const before = await page.evaluate(() => document.documentElement.getAttribute("data-theme"));
      await page.getByRole("banner").getByRole("button", { name: "Light theme" }).click();
      await page.waitForFunction(() => document.documentElement.getAttribute("data-theme") === "light");
      const mirror = await page.evaluate(() => localStorage.getItem("ops_theme"));
      await page.waitForTimeout(300);
      const cookies = await context.cookies();
      await page.evaluate(() => localStorage.clear());
      await page.reload({ waitUntil: "networkidle" });
      const afterReload = await page.evaluate(() => document.documentElement.getAttribute("data-theme"));
      const ok =
        before === "dark" &&
        mirror === "light" &&
        cookies.some((c) => c.name === "ops_theme" && c.value === "light") &&
        afterReload === "light";
      report.push(
        `${ok ? "ok  " : "FAIL"} toggle: default ${before} (OS prefers light) → pressed → mirror ${mirror}, cookie ${cookies.find((c) => c.name === "ops_theme")?.value ?? "none"} → reload ${afterReload}`,
      );
      if (!ok) problems.push("theme toggle end to end failed");
      await context.close();
    }
  } finally {
    for (const s of servers) s.close();
  }
} finally {
  await browser.close();
}

for (const line of report) console.log(line);
if (problems.length > 0) {
  for (const p of problems) console.error(`check-a11y: ${p}`);
  process.exit(1);
}
console.log(
  "check-a11y: 0 serious/critical violations on every route in both themes; dark by default, OS ignored",
);
process.exit(0);
