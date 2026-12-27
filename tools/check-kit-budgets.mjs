#!/usr/bin/env node
// SPDX-License-Identifier: Apache-2.0
// Per-component byte budgets of @ever-ops/ui (testing-strategy §2.3 "UI kit"; ui-kit-spec §5): every
// component module is bundled on its own (minified, Kobalte and the kit's helpers included,
// solid-js external — the app ships it once) and its gzip size is compared with
// packages/kit/ui/budgets.json. A module without a recorded budget fails (green by absence is red);
// growth over the budget (baseline + 10 %) fails and is justified in the PR's `## Self-review`
// together with `--update`, which re-records the baselines.
// Usage: node tools/check-kit-budgets.mjs [--update] | --self-test (an over-budget control MUST fail)
import { existsSync, readdirSync, readFileSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { dirname, join } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { gzipSync } from "node:zlib";

const here = dirname(fileURLToPath(import.meta.url));
const repo = join(here, "..");
const kit = join(repo, "packages/kit/ui");
const BUDGETS = join(kit, "budgets.json");
const GROWTH = 0.1;

/** The verdict for one component: ok, over budget, or no budget recorded. */
export function verdict(name, gzipBytes, entry) {
  if (!entry) return { ok: false, reason: `${name}: ${gzipBytes} B gzip, no budget recorded (run --update)` };
  if (gzipBytes > entry.budget)
    return {
      ok: false,
      reason: `${name}: ${gzipBytes} B gzip > budget ${entry.budget} B (baseline ${entry.baseline} B + 10 %)`,
    };
  return { ok: true, reason: `${name}: ${gzipBytes} B gzip ≤ ${entry.budget} B` };
}

async function measure() {
  const kitRequire = createRequire(join(kit, "package.json"));
  const { build } = await import(pathToFileURL(kitRequire.resolve("vite")).href);
  const solid = (await import(pathToFileURL(kitRequire.resolve("vite-plugin-solid")).href)).default;
  const dir = join(kit, "src/components");
  const files = readdirSync(dir).filter((f) => f.endsWith(".tsx") && !f.includes(".test."));
  const sizes = {};
  for (const file of files) {
    const out = await build({
      configFile: false,
      logLevel: "silent",
      root: kit,
      plugins: [solid({ hot: false })],
      resolve: { conditions: ["browser"] },
      build: {
        write: false,
        minify: true,
        lib: { entry: join(dir, file), formats: ["es"], fileName: "c" },
        rolldownOptions: { external: [/^solid-js/] },
      },
    });
    const chunks = (Array.isArray(out) ? out : [out]).flatMap((o) => o.output);
    const code = chunks
      .filter((c) => c.type === "chunk")
      .map((c) => c.code)
      .join("\n");
    sizes[file] = gzipSync(code).length;
  }
  return sizes;
}

const args = process.argv.slice(2);

if (args.includes("--self-test")) {
  const over = verdict("control.tsx", 1100, { baseline: 900, budget: 990 });
  const missing = verdict("new.tsx", 10, undefined);
  const within = verdict("ok.tsx", 990, { baseline: 900, budget: 990 });
  const ok = !over.ok && !missing.ok && within.ok;
  console.log(
    `${ok ? "ok  " : "FAIL"} controls: over budget → ${over.ok ? "ACCEPTED" : "rejected"}, no budget → ${missing.ok ? "ACCEPTED" : "rejected"}, at budget → ${within.ok ? "accepted" : "REJECTED"}`,
  );
  if (!ok) process.exit(1);
}

const sizes = await measure();
if (args.includes("--update")) {
  const components = {};
  for (const [name, gzipBytes] of Object.entries(sizes).sort()) {
    components[name] = { baseline: gzipBytes, budget: Math.ceil(gzipBytes * (1 + GROWTH)) };
  }
  writeFileSync(
    BUDGETS,
    `${JSON.stringify(
      {
        _about:
          "Per-component JS budgets of @ever-ops/ui (gzip bytes; each module bundled alone with Kobalte, solid-js external). budget = baseline + 10 %. Re-record with `node tools/check-kit-budgets.mjs --update` and justify growth in the PR's Self-review.",
        components,
      },
      null,
      2,
    )}\n`,
  );
  console.log(
    `check-kit-budgets: recorded ${Object.keys(components).length} baselines in packages/kit/ui/budgets.json`,
  );
  process.exit(0);
}

const recorded = existsSync(BUDGETS) ? JSON.parse(readFileSync(BUDGETS, "utf8")).components : {};
const results = Object.entries(sizes).map(([name, gz]) => verdict(name, gz, recorded[name]));
for (const r of results) console.log(`${r.ok ? "ok  " : "FAIL"} ${r.reason}`);
const failed = results.filter((r) => !r.ok);
if (results.length === 0) {
  console.error("check-kit-budgets: no component measured (green by absence is red)");
  process.exit(1);
}
if (failed.length > 0) process.exit(1);
console.log(`check-kit-budgets: ${results.length} components within their budgets`);
