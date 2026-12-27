#!/usr/bin/env node
// SPDX-License-Identifier: Apache-2.0
// The licence gate (testing-strategy §3.2 `licence`): Ever Ops is Apache-2.0 from day one.
//   1. LICENSE is the Apache License 2.0 and NOTICE exists;
//   2. the Cargo workspace (and the root package.json, when present) declare Apache-2.0;
//   3. every source file carries `SPDX-License-Identifier: Apache-2.0` in its first 5 lines;
//   4. vendored third-party trees (`vendor/<origin>/`, kept byte-identical to their upstream tag, so
//      they carry no header of ours) are exempt from rule 3 only while the tree holds a `VENDORED.md`
//      (source repo, tag, sha, re-sync), its upstream `LICENSE` is the Apache License 2.0 and every
//      crate manifest in it declares `license = "Apache-2.0"`.
// Usage: node tools/check-spdx.mjs [root] | --self-test (the fixture without a header MUST fail)
import { execFileSync } from "node:child_process";
import { existsSync, readdirSync, readFileSync, statSync } from "node:fs";
import { basename, dirname, extname, join, relative } from "node:path";
import { fileURLToPath } from "node:url";

const SOURCE_EXT = new Set([
  ".rs",
  ".ts",
  ".tsx",
  ".js",
  ".jsx",
  ".mjs",
  ".cjs",
  ".css",
  ".sh",
  ".sql",
  ".toml",
  ".yaml",
  ".yml",
]);
const SOURCE_NAMES = [/^Dockerfile(\..+)?$/, /^justfile$/, /^\.gitattributes$/];
// Files that cannot carry a comment, or are generated, or are third-party / test controls.
const EXEMPT = [
  /^docs\//,
  /(^|\/)Cargo\.lock$/,
  /(^|\/)pnpm-lock\.yaml$/,
  /^tools\/fixtures\/spdx\/missing/,
  /(^|\/)node_modules\//,
  /(^|\/)target\//,
  /(^|\/)dist\//,
  /^vendor\//, // rule 4: checked as whole trees by checkVendor()
];
const MARKER = "SPDX-License-Identifier: Apache-2.0";

function listFiles(root) {
  try {
    const out = execFileSync("git", ["ls-files", "-co", "--exclude-standard"], {
      cwd: root,
      encoding: "utf8",
      maxBuffer: 64 * 1024 * 1024,
    });
    return out.split("\n").filter(Boolean);
  } catch {
    const files = [];
    const walk = (dir) => {
      for (const name of readdirSync(dir)) {
        const p = join(dir, name);
        if (statSync(p).isDirectory()) walk(p);
        else files.push(relative(root, p).replaceAll("\\", "/"));
      }
    };
    walk(root);
    return files;
  }
}

/**
 * Rule 4: every `vendor/<origin>/` tree must say where it came from and be Apache-2.0 upstream.
 * Returns the problems found (none for a compliant tree, or when there is no vendor/ at all).
 */
export function checkVendor(root) {
  const errors = [];
  const vendor = join(root, "vendor");
  if (!existsSync(vendor)) return errors;
  for (const origin of readdirSync(vendor)) {
    const dir = join(vendor, origin);
    if (!statSync(dir).isDirectory()) continue;
    if (!existsSync(join(dir, "VENDORED.md"))) {
      errors.push(`vendor/${origin}: no VENDORED.md (source repo, tag, sha, licence, how to re-sync)`);
    }
    const license = existsSync(join(dir, "LICENSE")) ? readFileSync(join(dir, "LICENSE"), "utf8") : "";
    if (!/Apache License/.test(license) || !/Version 2\.0/.test(license)) {
      errors.push(`vendor/${origin}: LICENSE is missing or is not the Apache License 2.0`);
    }
    const walk = (d) => {
      for (const name of readdirSync(d)) {
        const p = join(d, name);
        if (statSync(p).isDirectory()) walk(p);
        else if (name === "Cargo.toml" && !/^license\s*=\s*"Apache-2\.0"/m.test(readFileSync(p, "utf8"))) {
          errors.push(
            `${relative(root, p).replaceAll("\\", "/")}: a vendored crate must declare license = "Apache-2.0"`,
          );
        }
      }
    };
    walk(dir);
  }
  return errors;
}

const isSource = (f) => SOURCE_EXT.has(extname(f)) || SOURCE_NAMES.some((re) => re.test(basename(f)));

export function check(root, { repoLevel = true } = {}) {
  const errors = [];
  if (repoLevel) {
    const license = existsSync(join(root, "LICENSE")) ? readFileSync(join(root, "LICENSE"), "utf8") : "";
    if (!/Apache License/.test(license) || !/Version 2\.0/.test(license)) {
      errors.push("LICENSE is missing or is not the Apache License 2.0");
    }
    if (!existsSync(join(root, "NOTICE"))) errors.push("NOTICE is missing");
    const cargo = existsSync(join(root, "Cargo.toml")) ? readFileSync(join(root, "Cargo.toml"), "utf8") : "";
    if (cargo && !/^license\s*=\s*"Apache-2\.0"/m.test(cargo)) {
      errors.push('Cargo.toml [workspace.package] must say license = "Apache-2.0"');
    }
    if (existsSync(join(root, "package.json"))) {
      const pkg = JSON.parse(readFileSync(join(root, "package.json"), "utf8"));
      if (pkg.license !== "Apache-2.0") errors.push('package.json must say "license": "Apache-2.0"');
    }
  }
  if (repoLevel) errors.push(...checkVendor(root));
  let checked = 0;
  for (const file of listFiles(root)) {
    if (!isSource(file) || EXEMPT.some((re) => re.test(file))) continue;
    const path = join(root, file);
    if (!existsSync(path)) continue; // deleted in the working tree
    checked += 1;
    const head = readFileSync(path, "utf8").split(/\r?\n/, 5).join("\n");
    if (!head.includes(MARKER)) errors.push(`${file}: no "${MARKER}" in its first 5 lines`);
  }
  return { errors, checked };
}

const here = dirname(fileURLToPath(import.meta.url));
const repo = join(here, "..");

if (process.argv.includes("--self-test")) {
  const fixture = join(here, "fixtures", "spdx");
  const files = readdirSync(fixture);
  const errors = [];
  for (const name of files) {
    const head = readFileSync(join(fixture, name), "utf8").split(/\r?\n/, 5).join("\n");
    if (!head.includes(MARKER)) errors.push(name);
  }
  const vendorBad = checkVendor(join(here, "fixtures", "spdx-vendor", "bad"));
  const vendorOk =
    vendorBad.some((e) => /VENDORED\.md/.test(e)) &&
    vendorBad.some((e) => /LICENSE is missing/.test(e)) &&
    vendorBad.some((e) => /must declare license/.test(e));
  const ok = errors.includes("missing.rs") && !errors.includes("good.rs") && vendorOk;
  console.log(
    `${ok ? "ok  " : "FAIL"} control: missing.rs ${errors.includes("missing.rs") ? "rejected" : "NOT rejected"}, good.rs ${errors.includes("good.rs") ? "rejected" : "accepted"}, vendored tree without VENDORED.md / Apache LICENSE / licence ${vendorOk ? "rejected" : `NOT rejected (${vendorBad.join("; ") || "no errors"})`}`,
  );
  const real = check(repo);
  console.log(`${real.errors.length === 0 ? "ok  " : "FAIL"} repository: ${real.checked} source files`);
  for (const e of real.errors) console.error(`  ${e}`);
  process.exit(ok && real.errors.length === 0 ? 0 : 1);
}

const root = process.argv[2] ?? repo;
const { errors, checked } = check(root);
if (errors.length > 0) {
  for (const e of errors) console.error(`check-spdx: ${e}`);
  process.exit(1);
}
console.log(`check-spdx: LICENSE Apache-2.0, NOTICE present, ${checked} source files carry the SPDX header`);
