#!/usr/bin/env node
// SPDX-License-Identifier: Apache-2.0
// The 64 KB inline critical-CSS gate (architecture §12 P15, testing-strategy §2.3): every
// marketing route of the built apps carries the full kit and its stylesheets must fit the inline
// budget the production server uses (packages/runtime/serve/src/css-inline.mjs — one decision,
// shared). Renders each route through the built SSR handler; zero stylesheets is a failure
// (green by absence is red). Run after `pnpm build`.
// Usage: node tools/check-css-budget.mjs | --self-test (a 65 KB stylesheet MUST fail)
import { existsSync, readFileSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import {
  CSS_INLINE_MAX_BYTES,
  inlineDecision,
  stylesheetHrefs,
} from "../packages/runtime/serve/src/css-inline.mjs";

const here = dirname(fileURLToPath(import.meta.url));
const repo = join(here, "..");
// Public (marketing) routes: landing / sign-in. /activate/<token>, /start and public team pages
// join this list when they exist.
const MARKETING = { "apps/web": ["/", "/?sent=1"], "apps/admin": ["/"] };

async function check() {
  const errors = [];
  const report = [];
  for (const [app, routes] of Object.entries(MARKETING)) {
    const entry = join(repo, app, "dist", "server", "entry-server.js");
    if (!existsSync(entry)) {
      errors.push(`${app}: not built (${entry} missing) — run pnpm build first`);
      continue;
    }
    const { default: handler } = await import(pathToFileURL(entry).href);
    for (const route of routes) {
      const res = await handler.fetch(new Request(`http://localhost${route}`));
      const html = await res.text();
      const hrefs = stylesheetHrefs(html);
      if (hrefs.length === 0) {
        errors.push(`${app} ${route}: no stylesheet found (the kit must be on every route)`);
        continue;
      }
      let total = 0;
      for (const href of hrefs) {
        const file = resolve(repo, app, "dist", "client", `.${href.split("?")[0]}`);
        if (!existsSync(file)) {
          errors.push(`${app} ${route}: ${href} not found in dist/client`);
          continue;
        }
        total += Buffer.byteLength(readFileSync(file, "utf8"));
      }
      const decision = inlineDecision("x".repeat(total), `${app} ${route}`);
      report.push(`${app} ${route}: ${total} bytes of CSS (${hrefs.length} stylesheet(s))`);
      if (!decision.inline) errors.push(decision.reason);
    }
  }
  return { errors, report };
}

if (process.argv.includes("--self-test")) {
  const over = inlineDecision("a".repeat(65 * 1024), "control-65KB");
  const at = inlineDecision("a".repeat(CSS_INLINE_MAX_BYTES), "control-64KB");
  const ok = !over.inline && at.inline;
  console.log(
    `${ok ? "ok  " : "FAIL"} controls: 65 KB ${over.inline ? "ACCEPTED" : "rejected"}, 64 KB ${at.inline ? "accepted" : "REJECTED"}`,
  );
  const { errors, report } = await check();
  for (const line of report) console.log(`     ${line}`);
  console.log(
    `${errors.length === 0 ? "ok  " : "FAIL"} marketing routes within ${CSS_INLINE_MAX_BYTES} bytes`,
  );
  for (const e of errors) console.error(`  ${e}`);
  process.exit(ok && errors.length === 0 ? 0 : 1);
}

const { errors, report } = await check();
for (const line of report) console.log(line);
if (errors.length > 0) {
  for (const e of errors) console.error(`check-css-budget: ${e}`);
  process.exit(1);
}
console.log(`check-css-budget: every marketing route within the ${CSS_INLINE_MAX_BYTES}-byte inline budget`);
