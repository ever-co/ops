#!/usr/bin/env node
// SPDX-License-Identifier: Apache-2.0
// T15 — inside buyers' tools the platform is named "via Ever" only: the disclosure
// "Hi, I'm {agent}, an AI agent operated by {provider} via Ever. {operator} supervises my work."
// and shared app identities "<Agent> · Ever". This gate fails when
//   1. the canonical template in crates/core/src/disclosure.rs is missing or changed, or
//   2. any source string says "via Ever Ops", "· Ever Ops" or "Ever Ops Agents" (the retired app name).
// The product's own surfaces (sign-in mail, the portal, the legal footer) may say "Ever Ops".
// Usage: node tools/check-disclosure.mjs [root] | --self-test
import { execFileSync } from "node:child_process";
import { existsSync, readFileSync } from "node:fs";
import { dirname, extname, join } from "node:path";
import { fileURLToPath } from "node:url";

const TEMPLATE =
  "Hi, I'm {agent}, an AI agent operated by {provider} via Ever. {operator} supervises my work.";
const BAD = /via Ever Ops\b|· Ever Ops\b|Ever Ops Agents/;
const EXT = new Set([".rs", ".ts", ".tsx", ".js", ".mjs", ".json", ".toml", ".html", ".css", ".sql"]);
const EXEMPT = [
  /^docs\//,
  /^tools\/fixtures\//,
  /^tools\/check-disclosure\.mjs$/,
  /(^|\/)node_modules\//,
  // tests assert the absence of the forbidden names and so must spell them
  /\.test\.[cm]?[jt]sx?$/,
];

export function scan(files, readFile) {
  const errors = [];
  for (const file of files) {
    if (!EXT.has(extname(file)) || EXEMPT.some((re) => re.test(file))) continue;
    const text = readFile(file);
    if (text === null) continue;
    text.split(/\r?\n/).forEach((line, i) => {
      if (BAD.test(line))
        errors.push(`${file}:${i + 1}: buyer-facing name must be "via Ever": ${line.trim()}`);
    });
  }
  return errors;
}

export function check(root) {
  const errors = [];
  const core = join(root, "crates", "core", "src", "disclosure.rs");
  if (!existsSync(core) || !readFileSync(core, "utf8").includes(TEMPLATE)) {
    errors.push("crates/core/src/disclosure.rs does not carry the canonical disclosure template");
  }
  const files = execFileSync("git", ["ls-files", "-co", "--exclude-standard"], {
    cwd: root,
    encoding: "utf8",
    maxBuffer: 64 * 1024 * 1024,
  })
    .split("\n")
    .filter(Boolean);
  errors.push(
    ...scan(files, (f) => (existsSync(join(root, f)) ? readFileSync(join(root, f), "utf8") : null)),
  );
  return errors;
}

const here = dirname(fileURLToPath(import.meta.url));
const repo = join(here, "..");

if (process.argv.includes("--self-test")) {
  const fixture = readFileSync(join(here, "fixtures", "disclosure", "bad.ts"), "utf8");
  const bad = scan(["src/bad.ts"], () => fixture);
  const good = scan(["src/good.ts"], () => `const s = "${TEMPLATE}";`);
  const ok = bad.length >= 1 && good.length === 0;
  console.log(
    `${ok ? "ok  " : "FAIL"} controls: "via Ever Ops" fixture → ${bad.length} finding(s), canonical template → ${good.length}`,
  );
  const real = check(repo);
  console.log(`${real.length === 0 ? "ok  " : "FAIL"} repository`);
  for (const e of real) console.error(`  ${e}`);
  process.exit(ok && real.length === 0 ? 0 : 1);
}

const errors = check(process.argv[2] ?? repo);
if (errors.length > 0) {
  for (const e of errors) console.error(`check-disclosure: ${e}`);
  process.exit(1);
}
console.log('check-disclosure: canonical template present; nothing buyer-facing says "via Ever Ops" (T15)');
