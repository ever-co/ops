#!/usr/bin/env node
// SPDX-License-Identifier: Apache-2.0
// Anti-absence guard (testing-strategy §3.4): no skipped or focused test outside a `quarantine/` folder.
// A skipped test is green by absence; a focused one silently drops every other test of its file.
//
// - Rust: `#[ignore]`, and `#[cfg_attr(…, ignore)]`;
// - TS and JS (`.ts .tsx .mts .cts .js .jsx .mjs .cjs`): a skip (`.skip`, `.skipIf`, `.fixme`, `.todo`) or a
//   focus (`.only`) on `it` / `test` / `describe` / `suite` / `bench`, also behind other modifiers
//   (`describe.skip.each`, `it.concurrent.only`, `test.describe.only`), and `xit` / `xdescribe` / `xtest`.
//
// Comments never count (prose about a rule never trips it): line comments and block comments that start a
// token are dropped, line numbers kept; `://` (a URL) is never taken for a comment.
//
// Usage: node tools/check-no-skips.mjs [--self-test]
//   --self-test   first scans tools/fixtures/no-skips: every line of `bad/` marked `expect: <rule>` MUST be
//                 reported with that rule and no other line; `good/` (look-alikes) MUST report nothing.
import { existsSync, readdirSync, readFileSync, statSync } from "node:fs";
import { dirname, extname, join, relative } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const repo = join(here, "..");
const ROOTS = ["crates", "apps", "packages", "tools"];
const SKIP_DIRS = new Set([
  "node_modules",
  "target",
  "dist",
  ".vinxi",
  ".output",
  "vendor",
  "fixtures",
  "quarantine",
]);
const JS = [".ts", ".tsx", ".mts", ".cts", ".js", ".jsx", ".mjs", ".cjs"];
const SUBJECT = String.raw`\b(?:it|test|describe|suite|bench)(?:\s*\.\s*[A-Za-z]+)*?\s*\.\s*`;
const RULES = [
  { id: "rust-ignore", ext: [".rs"], re: /#\[\s*ignore\b|#\[\s*cfg_attr\s*\([^\]]*\bignore\b/ },
  { id: "js-skip", ext: JS, re: new RegExp(`${SUBJECT}(?:skip|skipIf|fixme|todo)\\b`) },
  { id: "js-only", ext: JS, re: new RegExp(`${SUBJECT}only\\b`) },
  { id: "js-x-prefix", ext: JS, re: /\b(?:xit|xdescribe|xtest)\s*\(/ },
];

function walk(dir, out = []) {
  if (!existsSync(dir)) return out;
  for (const name of readdirSync(dir)) {
    if (SKIP_DIRS.has(name)) continue;
    const p = join(dir, name);
    if (statSync(p).isDirectory()) walk(p, out);
    else out.push(p);
  }
  return out;
}

// one-line string literals (a quote in a regex literal at worst blanks the rest of its own line)
const STRINGS_JS = /"(?:[^"\\\n]|\\.)*"|'(?:[^'\\\n]|\\.)*'|`(?:[^`\\\n]|\\.)*`/g;
const STRINGS_RS = /'"'|"(?:[^"\\\n]|\\.)*"/g;

/**
 * The code without string contents (a title that mentions `it.skip` is no skip) and without comments, every
 * newline kept (so line numbers still match). Strings go first, so a URL in a string is never a comment.
 */
export function uncomment(text, ext = ".ts") {
  return text
    .replace(ext === ".rs" ? STRINGS_RS : STRINGS_JS, (m) =>
      m.length === 3 && m[1] === '"' ? " " : `${m[0]}${m[0]}`,
    )
    .replace(/(^|\s)\/\*[\s\S]*?\*\//g, (m, lead) => lead + m.slice(lead.length).replace(/[^\n]/g, ""))
    .replace(/(^|[\s;,(){}])\/\/.*$/gm, "$1");
}

/** Findings `{ rule, file, line }`. */
export function scan(files, base) {
  const found = [];
  for (const file of files) {
    const rules = RULES.filter((r) => r.ext.includes(extname(file)));
    if (rules.length === 0) continue;
    uncomment(readFileSync(file, "utf8"), extname(file))
      .split("\n")
      .forEach((code, i) => {
        for (const r of rules)
          if (r.re.test(code))
            found.push({ rule: r.id, file: relative(base, file).replaceAll("\\", "/"), line: i + 1 });
      });
  }
  return found;
}

/** Self-test: `bad/` reports exactly its marked lines with their rules; `good/` reports nothing. */
function control() {
  const root = join(here, "fixtures", "no-skips");
  const key = (f) => `${f.rule} ${f.file}:${f.line}`;
  const bad = join(root, "bad");
  const files = walk(bad);
  const expected = new Set();
  for (const file of files)
    readFileSync(file, "utf8")
      .split("\n")
      .forEach((text, i) => {
        const m = /expect: ([a-z-]+)/.exec(text);
        if (m)
          expected.add(key({ rule: m[1], file: relative(bad, file).replaceAll("\\", "/"), line: i + 1 }));
      });
  const got = new Set(scan(files, bad).map(key));
  const missed = [...expected].filter((k) => !got.has(k));
  const extra = [...got].filter((k) => !expected.has(k));
  const good = scan(walk(join(root, "good")), join(root, "good")).map(key);
  const rulesSeen = new Set([...expected].map((k) => k.split(" ")[0]));
  const unplanted = RULES.filter((r) => !rulesSeen.has(r.id)).map((r) => r.id);
  if (missed.length || extra.length || good.length || unplanted.length || expected.size < 8) {
    console.error(
      `FAIL control: missed ${JSON.stringify(missed)}, unexpected ${JSON.stringify(extra)}, look-alikes reported ${JSON.stringify(good)}, rules never planted ${JSON.stringify(unplanted)}`,
    );
    process.exit(1);
  }
  console.log(
    `ok   control: ${expected.size} planted skips and focuses reported (${[...rulesSeen].sort().join(", ")}); look-alikes clean`,
  );
}

if (process.argv.includes("--self-test")) control();
const files = ROOTS.flatMap((r) => walk(join(repo, r)));
if (files.length < 50) {
  console.error(`check-no-skips: only ${files.length} files scanned (green by absence is red)`);
  process.exit(1);
}
const findings = scan(files, repo);
for (const f of findings) console.error(`check-no-skips: ${f.rule} ${f.file}:${f.line}`);
if (findings.length) process.exit(1);
console.log(`ok   ${files.length} files: no skipped or focused test outside quarantine/`);
