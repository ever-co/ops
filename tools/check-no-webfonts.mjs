#!/usr/bin/env node
// SPDX-License-Identifier: Apache-2.0
// System font stack everywhere (ui-kit-spec §5): no `@font-face`, no font preload and no font
// file in the apps or the kit — sources and build output alike.
// Usage: node tools/check-no-webfonts.mjs | --self-test (a planted @font-face MUST fail)
import { existsSync, readdirSync, readFileSync, statSync } from "node:fs";
import { dirname, extname, join, relative } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const repo = join(here, "..");
const FONT_FILE = new Set([".woff", ".woff2", ".ttf", ".otf", ".eot"]);
const TEXT = new Set([".css", ".ts", ".tsx", ".js", ".mjs", ".html", ".json"]);
const BAD = [
  /@font-face\b/i,
  /rel=["']?preload["']?[^>]*as=["']?font/i,
  /fonts\.googleapis\.com/i,
  /fonts\.gstatic\.com/i,
];

export function scanText(name, text) {
  return BAD.filter((re) => re.test(text)).map((re) => `${name}: ${re}`);
}

function walk(dir, out = []) {
  if (!existsSync(dir)) return out;
  for (const name of readdirSync(dir)) {
    if (name === "node_modules" || name === ".vite") continue;
    const p = join(dir, name);
    if (statSync(p).isDirectory()) walk(p, out);
    else out.push(p);
  }
  return out;
}

function check() {
  const findings = [];
  for (const root of ["apps", "packages"]) {
    for (const file of walk(join(repo, root))) {
      const rel = relative(repo, file).replaceAll("\\", "/");
      const ext = extname(file);
      if (FONT_FILE.has(ext)) findings.push(`${rel}: font file`);
      else if (TEXT.has(ext) && statSync(file).size < 4_000_000)
        findings.push(...scanText(rel, readFileSync(file, "utf8")));
    }
  }
  return findings;
}

if (process.argv.includes("--self-test")) {
  const planted = scanText("control.css", '@font-face { font-family: "X"; src: url(x.woff2) }');
  const ok = planted.length === 1;
  console.log(`${ok ? "ok  " : "FAIL"} control: planted @font-face → ${planted.length} finding(s)`);
  const findings = check();
  console.log(`${findings.length === 0 ? "ok  " : "FAIL"} apps and packages: no webfont`);
  for (const f of findings) console.error(`  ${f}`);
  process.exit(ok && findings.length === 0 ? 0 : 1);
}

const findings = check();
if (findings.length > 0) {
  for (const f of findings) console.error(`check-no-webfonts: ${f}`);
  process.exit(1);
}
console.log("check-no-webfonts: system font stack only");
