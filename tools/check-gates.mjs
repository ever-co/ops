#!/usr/bin/env node
// SPDX-License-Identifier: Apache-2.0
// The gate of the gates (testing-strategy §3.1, §3.2: every gate has a --self-test): every
// checker `tools/check-*.mjs` has a `--self-test` mode (its known-bad control), and CI runs it with that
// flag — from `tools/preflight.sh`, the `gates` script of package.json (preflight runs it), or a job of
// .github/workflows/ci.yml. A checker that exists but never runs, or runs without its control, is green by
// absence.
//
// What counts:
// - a control is code that reads the flag (`….includes("--self-test")`), not a comment that mentions it;
// - a run is a command line (comments dropped) that names the checker and passes `--self-test` to that same
//   command — not to the next one after `&&`, `;` or `|`.
//
// Usage: node tools/check-gates.mjs [--self-test]
//   --self-test   first checks tools/fixtures/gates — a checker without a control, one whose flag is only in
//                 a comment, one never run, one run only from a comment and one whose flag belongs to the
//                 next command MUST all be reported, and the good one must not be.
import { existsSync, readdirSync, readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const repo = join(here, "..");

/** JavaScript without its comments (good enough for checkers: no regex literal holds a comment opener). */
const jsCode = (text) => text.replace(/\/\*[\s\S]*?\*\//g, "").replace(/(^|[^:"'`\\])\/\/.*$/gm, "$1");
/** Shell or YAML without its comment lines and trailing comments. */
const shellCode = (text) =>
  text
    .split("\n")
    .filter((l) => !/^\s*#/.test(l))
    .map((l) => l.replace(/\s#\s.*$/, ""))
    .join("\n");

const CONTROL = /\.includes\(\s*["'`]--self-test["'`]\s*\)/;

/** Problems for the checkers in `toolsDir`, given the command texts that run them. */
export function check(toolsDir, runners) {
  const problems = [];
  const gates = readdirSync(toolsDir).filter((f) => /^check-[a-z0-9-]+\.mjs$/.test(f));
  for (const gate of gates) {
    const code = jsCode(readFileSync(join(toolsDir, gate), "utf8"));
    if (!CONTROL.test(code)) problems.push(`${gate}: no --self-test mode (no known-bad control)`);
    const name = gate.replace(/\./g, "\\.");
    const run = new RegExp(`(?:^|[\\s/"'])${name}(?:[^\\n;&|]*\\s)?--self-test\\b`, "m");
    if (!runners.some((r) => run.test(r))) problems.push(`${gate}: never run with --self-test by CI`);
  }
  return { problems, count: gates.length };
}

/** The command texts CI runs, comments dropped. */
const runnerTexts = (base) => {
  const texts = [];
  for (const p of [
    join(base, "tools", "preflight.sh"),
    join(base, ".github", "workflows", "ci.yml"),
    join(base, "runners.txt"),
  ])
    if (existsSync(p)) texts.push(shellCode(readFileSync(p, "utf8")));
  const pkg = join(base, "package.json");
  if (existsSync(pkg)) {
    const gates = JSON.parse(readFileSync(pkg, "utf8")).scripts?.gates;
    if (typeof gates === "string") texts.push(gates);
  }
  return texts;
};

if (process.argv.includes("--self-test")) {
  const fixture = join(here, "fixtures", "gates");
  const { problems } = check(join(fixture, "tools"), runnerTexts(fixture));
  const has = (prefix) => problems.some((p) => p.startsWith(prefix));
  const expected = [
    "check-lazy.mjs: no --self-test",
    "check-commented.mjs: no --self-test",
    "check-orphan.mjs: never run",
    "check-remarked.mjs: never run",
    "check-chained.mjs: never run",
  ];
  const missed = expected.filter((e) => !has(e));
  if (missed.length || has("check-good.mjs")) {
    console.error(`FAIL control: missed ${JSON.stringify(missed)}; reported ${JSON.stringify(problems)}`);
    process.exit(1);
  }
  console.log(
    "ok   control: no control, a control only in a comment, never run, run only in a comment and a flag of the next command are all reported",
  );
}
const { problems, count } = check(here, runnerTexts(repo));
if (count < 10) {
  console.error(`check-gates: only ${count} checkers found (green by absence is red)`);
  process.exit(1);
}
for (const p of problems) console.error(`check-gates: ${p}`);
if (problems.length) process.exit(1);
console.log(`ok   ${count} checkers, each with a known-bad control and run with --self-test by CI`);
