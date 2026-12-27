#!/usr/bin/env node
// SPDX-License-Identifier: Apache-2.0
// The `ci-complete` aggregator (testing-strategy §3.2/§3.4): the only required check. It reads the
// `needs` context of the aggregator job and fails unless every expected job is `success` — a
// skipped, cancelled or failed job is NOT a pass (green by absence is red).
// Usage: NEEDS_JSON='${{ toJSON(needs) }}' node tools/ci-complete.mjs <job> [<job> …]
//        node tools/ci-complete.mjs --self-test  (a "skipped but expected" fixture MUST fail)

export function verdict(needs, expected) {
  const problems = [];
  for (const job of expected) {
    const result = needs?.[job]?.result;
    if (result !== "success") problems.push(`${job}: ${result ?? "missing"}`);
  }
  if (expected.length === 0) problems.push("no expected jobs given");
  return problems;
}

if (process.argv.includes("--self-test")) {
  const skipped = verdict({ gates: { result: "success" }, licence: { result: "skipped" } }, [
    "gates",
    "licence",
  ]);
  const missing = verdict({ gates: { result: "success" } }, ["gates", "licence"]);
  const green = verdict({ gates: { result: "success" }, licence: { result: "success" } }, [
    "gates",
    "licence",
  ]);
  const ok = skipped.length === 1 && missing.length === 1 && green.length === 0;
  console.log(
    `${ok ? "ok  " : "FAIL"} controls: skipped → ${skipped.join(",")}; missing → ${missing.join(",")}; all green → ${green.length} problem(s)`,
  );
  process.exit(ok ? 0 : 1);
}

const needs = JSON.parse(process.env.NEEDS_JSON ?? "{}");
const expected = process.argv.slice(2);
const problems = verdict(needs, expected);
for (const [job, v] of Object.entries(needs)) console.log(`${job}: ${v.result}`);
if (problems.length > 0) {
  console.error(`ci-complete: not every expected job succeeded — ${problems.join("; ")}`);
  process.exit(1);
}
console.log(`ci-complete: ${expected.length} job(s) succeeded`);
