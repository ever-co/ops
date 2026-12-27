#!/usr/bin/env node
// SPDX-License-Identifier: Apache-2.0
// The metric registry gate (observability-spec §2: "names are the contract"; "every
// emitted metric is in the registry"). Every metric the code declares — a `# TYPE <name> <type>` line or a
// `header(&mut out, "<name>", "<type>", …)` call in the Rust roles, the worker and the web servers — must be
// in the §2.1 table with the same type. Alert rules and dashboards are generated against the same table, so a
// renamed metric fails here before it blinds a rule.
//
// Usage: node tools/check-metrics.mjs [--self-test]
//   --self-test   first runs the gate on tools/fixtures/metrics/bad.rs — an unregistered name and a
//                 registered name with the wrong type MUST both be reported.
import { existsSync, readdirSync, readFileSync, statSync } from "node:fs";
import { dirname, extname, join, relative } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const repo = join(here, "..");
const SPEC = join(repo, "docs", "specs", "observability-spec.md");
const ROOTS = ["crates", "packages/runtime/serve/src"];
const SKIP = new Set(["node_modules", "target", "dist", "vendor", "fixtures"]);

/** `name → type` from the §2.1 table (`` `ever_ops_x` counter (labels) ``). */
export function registry(markdown) {
  const start = markdown.indexOf("### 2.1 Ever Ops");
  const end = markdown.indexOf("### 2.2", start);
  if (start < 0 || end < 0) throw new Error("observability-spec §2.1 not found");
  const out = new Map();
  const typed = /`(ever_ops_[a-z0-9_]+)`\**\s+(counter|gauge|histogram|recording rule)/g;
  for (const m of markdown.slice(start, end).matchAll(typed)) {
    out.set(m[1], m[2]);
  }
  return out;
}

/**
 * `{ name, type, file, line }` for every metric a source text declares (`# TYPE`, `header(…)`; with its
 * type) or writes (a sample line `ever_ops_x{…`, a histogram `render(…, "ever_ops_x", …)`; `type` null). Rust unit
 * tests (after `#[cfg(test)]`) are left out: they render made-up names on purpose.
 */
export function declared(raw, file) {
  const text = file.endsWith(".rs") ? raw.split("#[cfg(test)]")[0] : raw;
  const found = [];
  const line = (i) => text.slice(0, i).split("\n").length;
  for (const m of text.matchAll(/# TYPE (ever_ops_[a-z0-9_]+) (counter|gauge|histogram)/g))
    found.push({ name: m[1], type: m[2], file, line: line(m.index) });
  for (const m of text.matchAll(
    /header\(\s*&mut \w+,\s*"(ever_ops_[a-z0-9_]+)",\s*"(counter|gauge|histogram)"/g,
  ))
    found.push({ name: m[1], type: m[2], file, line: line(m.index) });
  // a sample with labels: `ever_ops_x{label=` (JS) or `ever_ops_x{{label=` (a Rust format string)
  for (const m of text.matchAll(/["`](ever_ops_[a-z0-9_]+)\{\{?[a-z_]+=/g))
    found.push({ name: m[1].replace(/_(bucket|sum|count)$/, ""), type: null, file, line: line(m.index) });
  for (const m of text.matchAll(/\.render\(\s*&mut \w+,\s*"(ever_ops_[a-z0-9_]+)"/g))
    found.push({ name: m[1], type: null, file, line: line(m.index) });
  return found;
}

function walk(dir, out = []) {
  if (!existsSync(dir)) return out;
  for (const name of readdirSync(dir)) {
    if (SKIP.has(name)) continue;
    const p = join(dir, name);
    if (statSync(p).isDirectory()) walk(p, out);
    else if ([".rs", ".mjs", ".ts"].includes(extname(p)) && !/\.test\.[cm]?[jt]s$/.test(p)) out.push(p);
  }
  return out;
}

export function check(known, files) {
  const problems = [];
  let count = 0;
  for (const file of files) {
    for (const d of declared(readFileSync(file, "utf8"), relative(repo, file).replaceAll("\\", "/"))) {
      count += 1;
      const type = known.get(d.name);
      if (!type)
        problems.push(`${d.file}:${d.line} ${d.name} is not in the observability-spec §2.1 registry`);
      else if (d.type !== null && type !== d.type)
        problems.push(`${d.file}:${d.line} ${d.name} is a ${d.type} here, a ${type} in the registry`);
    }
  }
  return { problems, count };
}

const known = registry(readFileSync(SPEC, "utf8"));
if (known.size < 80) {
  console.error(`check-metrics: only ${known.size} registry names parsed (green by absence is red)`);
  process.exit(1);
}
if (process.argv.includes("--self-test")) {
  const control = check(known, [join(here, "fixtures", "metrics", "bad.rs")]);
  const unregistered = control.problems.some((p) => p.includes("ever_ops_not_in_the_registry_total"));
  const wrongType = control.problems.some((p) => p.includes("ever_ops_jobs_total is a gauge"));
  const unregisteredSample = control.problems.some((p) => p.includes("ever_ops_typo_seconds "));
  if (!unregistered || !wrongType || !unregisteredSample) {
    console.error(`FAIL control: the known-bad fixture was not caught (${control.problems.join("; ")})`);
    process.exit(1);
  }
  console.log(
    "ok   control: an unregistered name, a wrong type and an unregistered sample in the bad fixture are reported",
  );
}
const files = ROOTS.flatMap((r) => walk(join(repo, r)));
const { problems, count } = check(known, files);
if (count === 0) {
  console.error("check-metrics: no metric declaration found in the code (green by absence is red)");
  process.exit(1);
}
for (const p of problems) console.error(`check-metrics: ${p}`);
if (problems.length) process.exit(1);
console.log(
  `ok   ${count} metric declarations in the code, all in the registry (${known.size} names) with their type`,
);
