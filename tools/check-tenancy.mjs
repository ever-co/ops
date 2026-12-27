#!/usr/bin/env node
// SPDX-License-Identifier: Apache-2.0
// The tenancy gate (architecture §12 P8, testing-strategy §2.1 X):
//   1. migrations: every tenant table — one with an `org_id` or `provider_id` column anywhere in its column
//      list (CREATE TABLE or ALTER TABLE … ADD COLUMN), plus the tenant roots `organizations` and `providers`
//      — has ROW LEVEL SECURITY enabled and at least one policy (data-model §3.4). Exemptions live in
//      tools/tenancy-exempt.txt, one `table  # reason` per line: a reason is required, a stale exemption
//      (not a tenant table, or one that has RLS after all) fails, and the runtime probe proves the app role
//      cannot SELECT an exempt table.
//   2. queries: every SQL string in crates/{api,auth,domain} that reads or writes a tenant table names a
//      tenant key (`org_id`, `provider_id`, `app_org_ids()`, `app_provider_ids()`) or carries an explicit
//      `/* tenancy: <reason> */` waiver.
// The runtime half — the isolation probe over every RLS table that goes red with RLS off — is the
// `ever-ops-integration-tests` suite (tests/tenancy.rs).
// Usage: node tools/check-tenancy.mjs [root] | --self-test (every known-bad fixture MUST fail)
import { existsSync, readdirSync, readFileSync, statSync } from "node:fs";
import { dirname, join, relative } from "node:path";
import { fileURLToPath } from "node:url";
import { migrationFiles, parseSchema, readReasonList } from "./lib/sql-schema.mjs";

const ROOTS = new Set(["organizations", "providers"]);
const KEY = /\b(org_id|provider_id)\b|app_org_ids\(\)|app_provider_ids\(\)|\/\*\s*tenancy:/;

function walk(dir, pred, out = []) {
  if (!existsSync(dir)) return out;
  for (const name of readdirSync(dir)) {
    if (name === "target" || name === "node_modules") continue;
    const p = join(dir, name);
    if (statSync(p).isDirectory()) walk(p, pred, out);
    else if (pred(p)) out.push(p);
  }
  return out;
}

export function tenantTables(sqlTexts) {
  const { tables, rls, policies } = parseSchema(sqlTexts.map((text, i) => ({ path: `#${i}`, text })));
  const tenant = new Set();
  for (const [name, t] of tables) {
    if (ROOTS.has(name) || t.columns.has("org_id") || t.columns.has("provider_id")) tenant.add(name);
  }
  return { tenant, rls, policies: new Set(policies.keys()) };
}

/** SQL-looking string literals of a Rust source (handles escapes and `\` line continuations). */
export function sqlStrings(rust) {
  const out = [];
  for (const m of rust.matchAll(/"((?:[^"\\]|\\.)*)"/gs)) {
    const s = m[1].replace(/\\\r?\n\s*/g, " ");
    if (/\b(SELECT|INSERT|UPDATE|DELETE)\b/.test(s) && /\b(FROM|INTO|UPDATE|JOIN)\b/.test(s)) out.push(s);
  }
  return out;
}

export function check(root) {
  const errors = [];
  const migrations = migrationFiles(root);
  if (migrations.length === 0) errors.push("no migration files found (green by absence)");
  const { tenant, rls, policies } = tenantTables(migrations.map((p) => readFileSync(p, "utf8")));
  const { entries: exempt, missing } = readReasonList(join(root, "tools", "tenancy-exempt.txt"));
  for (const t of missing) errors.push(`tools/tenancy-exempt.txt: ${t} has no reason (\`table  # reason\`)`);
  for (const t of exempt.keys()) {
    if (!tenant.has(t)) errors.push(`tools/tenancy-exempt.txt: ${t} is not a tenant table (stale exemption)`);
    else if (rls.has(t))
      errors.push(`tools/tenancy-exempt.txt: ${t} has row-level security (stale exemption)`);
  }
  for (const t of [...tenant].sort()) {
    if (exempt.has(t)) continue;
    if (!rls.has(t)) errors.push(`migrations: tenant table ${t} has no ENABLE ROW LEVEL SECURITY`);
    if (!policies.has(t)) errors.push(`migrations: tenant table ${t} has no policy`);
  }
  const sources = ["api", "auth", "domain"].flatMap((d) =>
    walk(join(root, "crates", d), (p) => p.endsWith(".rs") && !/[\\/]tests?[\\/]/.test(relative(root, p))),
  );
  let queries = 0;
  for (const file of sources) {
    for (const sql of sqlStrings(readFileSync(file, "utf8"))) {
      const tables = [...sql.matchAll(/\b(?:FROM|JOIN|INTO|UPDATE)\s+(\w+)/gi)].map((m) => m[1]);
      const touched = tables.filter((t) => tenant.has(t) && !exempt.has(t));
      if (touched.length === 0) continue;
      queries += 1;
      if (!KEY.test(sql)) {
        errors.push(
          `${relative(root, file).replaceAll("\\", "/")}: query on ${touched.join(", ")} names no tenant key: ${sql.slice(0, 120)}`,
        );
      }
    }
  }
  return { errors, tenant: tenant.size, queries };
}

const here = dirname(fileURLToPath(import.meta.url));
const repo = join(here, "..");

if (process.argv.includes("--self-test")) {
  const controls = {
    "bad-migration": /has no ENABLE ROW LEVEL SECURITY/,
    "bad-query": /names no tenant key/,
    "bad-inline-column": /tenant table engagement_notes has no ENABLE ROW LEVEL SECURITY/,
    "bad-exempt": /has no reason/,
  };
  let failed = false;
  for (const [name, expected] of Object.entries(controls)) {
    const { errors } = check(join(here, "fixtures", "tenancy", name));
    const ok = errors.some((e) => expected.test(e));
    console.log(
      `${ok ? "ok  " : "FAIL"} control ${name}: ${ok ? "rejected as expected" : `not rejected (${errors.join("; ") || "no errors"})`}`,
    );
    failed ||= !ok;
  }
  const real = check(repo);
  console.log(
    `${real.errors.length === 0 ? "ok  " : "FAIL"} repository: ${real.tenant} tenant tables, ${real.queries} tenant queries`,
  );
  for (const e of real.errors) console.error(`  ${e}`);
  process.exit(failed || real.errors.length > 0 ? 1 : 0);
}

const root = process.argv[2] ?? repo;
const { errors, tenant, queries } = check(root);
if (errors.length > 0) {
  for (const e of errors) console.error(`check-tenancy: ${e}`);
  process.exit(1);
}
console.log(
  `check-tenancy: ${tenant} tenant tables with RLS + policies; ${queries} tenant queries name a tenant key`,
);
