#!/usr/bin/env node
// SPDX-License-Identifier: Apache-2.0
// Working-tree secret scan (testing-strategy §3.1): fails on credential-shaped strings in tracked
// or untracked (non-ignored) files. CI also runs a history scanner; this is the fast local gate.
// A finding can be waived only by moving the value to `.env` (git-ignored) / OpenBao.
// Usage: node tools/check-secrets.mjs [root] | --self-test (the planted fixture MUST be caught)
import { execFileSync } from "node:child_process";
import { existsSync, readFileSync, statSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const RULES = [
  ["private key block", /-----BEGIN (?:RSA |EC |OPENSSH |DSA |PGP )?PRIVATE KEY-----/],
  ["AWS access key id", /\b(?:AKIA|ASIA)[0-9A-Z]{16}\b/],
  ["GitHub token", /\bgh[pousr]_[A-Za-z0-9]{36,}\b/],
  ["GitHub fine-grained token", /\bgithub_pat_[A-Za-z0-9_]{60,}\b/],
  ["Stripe live key", /\b(?:sk|rk)_live_[A-Za-z0-9]{20,}\b/],
  ["Slack token", /\bxox[abprs]-[A-Za-z0-9-]{20,}\b/],
  ["Resend key", /\bre_[A-Za-z0-9]{8}_[A-Za-z0-9]{20,}\b/],
  ["Cloudflare API token", /\bcfat_[A-Za-z0-9_-]{30,}\b/],
  ["Sentry/GlitchTip DSN with key", /\bhttps:\/\/[0-9a-f]{32}@[a-z0-9.-]+\/\d+\b/],
];
const EXEMPT = [/(^|\/)Cargo\.lock$/, /(^|\/)pnpm-lock\.yaml$/, /(^|\/)node_modules\//];

export function scanText(file, text) {
  const findings = [];
  text.split(/\r?\n/).forEach((line, i) => {
    for (const [name, re] of RULES) if (re.test(line)) findings.push(`${file}:${i + 1}: ${name}`);
  });
  return findings;
}

export function check(root) {
  const files = execFileSync("git", ["ls-files", "-co", "--exclude-standard"], {
    cwd: root,
    encoding: "utf8",
    maxBuffer: 64 * 1024 * 1024,
  })
    .split("\n")
    .filter(Boolean);
  const findings = [];
  for (const file of files) {
    if (EXEMPT.some((re) => re.test(file))) continue;
    const path = join(root, file);
    if (!existsSync(path) || statSync(path).size > 2_000_000) continue;
    const text = readFileSync(path, "utf8");
    if (text.includes("\u0000")) continue; // binary
    findings.push(...scanText(file, text));
  }
  return { findings, files: files.length };
}

const here = dirname(fileURLToPath(import.meta.url));
const repo = join(here, "..");

if (process.argv.includes("--self-test")) {
  // The planted control is assembled at run time so no credential-shaped literal is ever committed.
  const planted = [
    `AWS_ACCESS_KEY_ID=${"AKIA"}${"IOSFODNN7EXAMPLE"}`,
    `${"-----BEGIN "}${"PRIVATE KEY-----"}`,
    `STRIPE=${"sk_"}${"live_"}${"x".repeat(24)}`,
    `TOKEN=${"ghp_"}${"a".repeat(36)}`,
  ].join(String.fromCharCode(10));
  const caught = scanText("planted.env (generated)", planted);
  const ok = caught.length >= 3;
  console.log(`${ok ? "ok  " : "FAIL"} control: planted fixture → ${caught.length} finding(s)`);
  const real = check(repo);
  console.log(`${real.findings.length === 0 ? "ok  " : "FAIL"} repository: ${real.files} files`);
  for (const f of real.findings) console.error(`  ${f}`);
  process.exit(ok && real.findings.length === 0 ? 0 : 1);
}

const { findings, files } = check(process.argv[2] ?? repo);
if (findings.length > 0) {
  for (const f of findings) console.error(`check-secrets: ${f}`);
  process.exit(1);
}
console.log(`check-secrets: ${files} files, no credential-shaped strings`);
