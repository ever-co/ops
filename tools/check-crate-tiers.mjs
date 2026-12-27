#!/usr/bin/env node
// SPDX-License-Identifier: Apache-2.0
// The crate-tier checker (docs/architecture.md §13): T0 core → T1 contracts → T2 primitives →
// T3 domain → T4 host → T5 plugins → T6 bins.
//   1. every workspace member sits at a path of the frozen tree (its tier comes from the path);
//   2. no crate depends on a higher tier (normal, build and dev dependencies alike);
//   3. no plugin depends on another plugin;
//   4. no dependency cycle among non-dev edges;
//   5. vendored upstream crates (`vendor/<origin>/<crate>`, e.g. Ever One's platform contract) sit
//      outside the tiers: they never depend on a `ever-ops-*` crate, and the upstream test double
//      `ever-one-platform-fake` is never a normal dependency of an Ever Ops crate (dev-dependencies, the
//      integration tests and Ever Ops's own `*-fake` plugins only — a test double, never a service).
// Usage: node tools/check-crate-tiers.mjs [root]      → checks a workspace (default: repo root)
//        node tools/check-crate-tiers.mjs --self-test → each known-bad fixture MUST fail
import { existsSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { opsDeps, packageName, read, workspaceMembers } from "./lib/cargo-toml.mjs";

const TIERS = [
  [/^crates\/(core|test-utils)$/, 0, "core"],
  [/^crates\/(plugin-api|contracts\/[a-z0-9-]+)$/, 1, "contracts"],
  [/^crates\/(db|auth|realtime|ledger)$/, 2, "primitives"],
  [/^crates\/domain\/[a-z0-9-]+$/, 3, "domain"],
  [/^crates\/plugin-host$/, 4, "host"],
  [/^crates\/plugins\/[a-z0-9-]+$/, 5, "plugins"],
  [/^crates\/(api|gateway|worker|server|cli|integration-tests)$/, 6, "bins"],
  [/^vendor\/[a-z0-9-]+\/[a-z0-9-]+$/, -1, "vendored"],
];

/** The upstream test double: only tests and Ever Ops's own fakes may depend on it normally. */
const TEST_DOUBLE = "ever-one-platform-fake";
const mayUseTestDouble = (name) => name === "ever-ops-integration-tests" || /-fake$/.test(name);

function tierOf(member) {
  for (const [re, tier, label] of TIERS) if (re.test(member)) return { tier, label };
  return null;
}

export function check(root) {
  const errors = [];
  const members = workspaceMembers(read(join(root, "Cargo.toml")));
  if (members.length === 0) errors.push("no workspace members found");
  const crates = new Map(); // package name → { member, tier, label, deps }
  for (const member of members) {
    const manifest = join(root, member, "Cargo.toml");
    if (!existsSync(manifest)) {
      errors.push(`${member}: listed in the workspace but has no Cargo.toml`);
      continue;
    }
    const t = tierOf(member);
    if (!t) {
      errors.push(`${member}: not a path of the frozen tree (architecture §13)`);
      continue;
    }
    const text = read(manifest);
    crates.set(packageName(text), { member, ...t, deps: opsDeps(text) });
  }
  for (const [name, c] of crates) {
    for (const kind of ["normal", "build", "dev"]) {
      for (const dep of c.deps[kind]) {
        const d = crates.get(dep);
        if (!d) {
          errors.push(`${name} → ${dep}: unknown workspace crate`);
          continue;
        }
        if (c.tier === -1 && d.tier !== -1) {
          errors.push(`${name} (vendored) → ${dep}: a vendored upstream crate never depends on Ever Ops`);
        }
        if (dep === TEST_DOUBLE && kind !== "dev" && c.tier !== -1 && !mayUseTestDouble(name)) {
          errors.push(`${name} → ${dep}: the upstream test double is a dev-dependency only (${kind})`);
        }
        if (d.tier === -1) continue; // vendored crates are outside the tiers
        if (d.tier > c.tier) {
          errors.push(
            `${name} (T${c.tier} ${c.label}) → ${dep} (T${d.tier} ${d.label}): upward edge (${kind})`,
          );
        }
        if (c.tier === 5 && d.tier === 5) {
          errors.push(`${name} → ${dep}: plugin → plugin edge (plugins meet through contracts)`);
        }
      }
    }
  }
  // cycles over normal + build edges
  const state = new Map();
  const stack = [];
  const visit = (name) => {
    state.set(name, "open");
    stack.push(name);
    const c = crates.get(name);
    for (const dep of [...(c?.deps.normal ?? []), ...(c?.deps.build ?? [])]) {
      if (!crates.has(dep)) continue;
      if (state.get(dep) === "open") {
        errors.push(`cycle: ${[...stack.slice(stack.indexOf(dep)), dep].join(" → ")}`);
      } else if (!state.has(dep)) visit(dep);
    }
    stack.pop();
    state.set(name, "done");
  };
  for (const name of crates.keys()) if (!state.has(name)) visit(name);
  return { errors, crates: crates.size };
}

const here = dirname(fileURLToPath(import.meta.url));
const repo = join(here, "..");

if (process.argv.includes("--self-test")) {
  const fixtures = {
    upward: /upward edge/,
    "domain-upward": /\(T3 domain\) → ever-ops-plugin-host \(T4 host\): upward edge/,
    "plugin-sibling": /plugin → plugin/,
    cycle: /cycle:/,
    "vendor-upward": /\(vendored\) → ever-ops-core: a vendored upstream crate never depends on Ever Ops/,
    "fake-in-prod":
      /ever-ops-api → ever-one-platform-fake: the upstream test double is a dev-dependency only/,
    outside: /not a path of the frozen tree/,
  };
  let failed = false;
  for (const [name, expected] of Object.entries(fixtures)) {
    const { errors } = check(join(here, "fixtures", "tiers", name));
    const ok = errors.some((e) => expected.test(e));
    console.log(
      `${ok ? "ok  " : "FAIL"} control ${name}: ${ok ? "rejected as expected" : `not rejected (${errors.join("; ") || "no errors"})`}`,
    );
    failed ||= !ok;
  }
  const real = check(repo);
  console.log(`${real.errors.length === 0 ? "ok  " : "FAIL"} repository: ${real.crates} crates`);
  process.exit(failed || real.errors.length > 0 ? 1 : 0);
}

const root = process.argv[2] ?? repo;
const { errors, crates } = check(root);
if (errors.length > 0) {
  for (const e of errors) console.error(`check-crate-tiers: ${e}`);
  process.exit(1);
}
console.log(`check-crate-tiers: ${crates} crates, no upward edge, no plugin → plugin edge, no cycle`);
