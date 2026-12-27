#!/usr/bin/env node
// SPDX-License-Identifier: Apache-2.0
// Vendored upstream code stays byte-identical to its tag (vendor/<origin>/VENDORED.md).
//   Every `vendor/<origin>/SHA256SUMS` line (`<sha256>  <path>`, the upstream blob hashes recorded when
//   the tree was vendored) must match the file on disk, and every file of the tree must be either listed
//   there or be one of the files the vendoring itself owns (VENDORED.md, SHA256SUMS, the rewritten
//   Cargo.toml manifests). An edit to vendored code fails here: change it upstream, re-tag, re-sync.
// Usage: node tools/check-vendor.mjs [root] | --self-test (the tampered fixture MUST fail)
import { createHash } from "node:crypto";
import { existsSync, readdirSync, readFileSync, statSync } from "node:fs";
import { basename, dirname, join, relative } from "node:path";
import { fileURLToPath } from "node:url";

const OWNED = new Set(["VENDORED.md", "SHA256SUMS", "Cargo.toml"]);

function walk(dir, out = []) {
  for (const name of readdirSync(dir)) {
    const p = join(dir, name);
    if (statSync(p).isDirectory()) walk(p, out);
    else out.push(p);
  }
  return out;
}

export function check(root) {
  const errors = [];
  let files = 0;
  const vendor = join(root, "vendor");
  if (!existsSync(vendor)) return { errors, files };
  for (const origin of readdirSync(vendor)) {
    const dir = join(vendor, origin);
    if (!statSync(dir).isDirectory()) continue;
    const sums = join(dir, "SHA256SUMS");
    if (!existsSync(sums)) {
      errors.push(`vendor/${origin}: no SHA256SUMS (the upstream blob hashes)`);
      continue;
    }
    const listed = new Map();
    for (const line of readFileSync(sums, "utf8").split(/\r?\n/)) {
      if (!line.trim()) continue;
      const m = line.match(/^([0-9a-f]{64}) {2}(.+)$/);
      if (!m) {
        errors.push(`vendor/${origin}/SHA256SUMS: malformed line "${line}"`);
        continue;
      }
      listed.set(m[2], m[1]);
    }
    for (const [path, want] of listed) {
      const p = join(dir, path);
      if (!existsSync(p)) {
        errors.push(`vendor/${origin}/${path}: listed in SHA256SUMS but missing`);
        continue;
      }
      const got = createHash("sha256").update(readFileSync(p)).digest("hex");
      files += 1;
      if (got !== want)
        errors.push(`vendor/${origin}/${path}: differs from the upstream tag (edit upstream, re-sync)`);
    }
    for (const p of walk(dir)) {
      const rel = relative(dir, p).replaceAll("\\", "/");
      if (!listed.has(rel) && !OWNED.has(basename(rel))) {
        errors.push(`vendor/${origin}/${rel}: not an upstream file (not in SHA256SUMS)`);
      }
    }
  }
  return { errors, files };
}

const here = dirname(fileURLToPath(import.meta.url));
const repo = join(here, "..");

if (process.argv.includes("--self-test")) {
  const bad = check(join(here, "fixtures", "vendor", "tampered"));
  const ok =
    bad.errors.some((e) => /differs from the upstream tag/.test(e)) &&
    bad.errors.some((e) => /not an upstream file/.test(e));
  console.log(
    `${ok ? "ok  " : "FAIL"} control tampered: ${ok ? "rejected as expected" : `not rejected (${bad.errors.join("; ") || "no errors"})`}`,
  );
  const real = check(repo);
  console.log(
    `${real.errors.length === 0 ? "ok  " : "FAIL"} repository: ${real.files} vendored files match their tag`,
  );
  for (const e of real.errors) console.error(`  ${e}`);
  process.exit(ok && real.errors.length === 0 ? 0 : 1);
}

const root = process.argv[2] ?? repo;
const { errors, files } = check(root);
if (errors.length > 0) {
  for (const e of errors) console.error(`check-vendor: ${e}`);
  process.exit(1);
}
console.log(`check-vendor: ${files} vendored files match their upstream tag`);
