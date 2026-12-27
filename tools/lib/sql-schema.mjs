// SPDX-License-Identifier: Apache-2.0
// A small parser for the migration files (enough for the gates, not a SQL grammar): tables with their
// columns (CREATE TABLE bodies split at top-level commas, plus ALTER TABLE … ADD COLUMN), views, row-level
// security switches and policy targets. Comments and string literals are handled so a "--" or ")" inside a
// literal never confuses it.
import { existsSync, readdirSync, readFileSync, statSync } from "node:fs";
import { join } from "node:path";

/** Every `.sql` file in a `migrations` directory under `<root>/crates`, sorted by path. */
export function migrationFiles(root) {
  const out = [];
  const walk = (dir) => {
    if (!existsSync(dir)) return;
    for (const name of readdirSync(dir)) {
      if (name === "target" || name === "node_modules") continue;
      const p = join(dir, name);
      if (statSync(p).isDirectory()) walk(p);
      else if (/[\\/]migrations[\\/][^\\/]+\.sql$/.test(p)) out.push(p);
    }
  };
  walk(join(root, "crates"));
  return out.sort();
}

/** Removes line and block comments, keeping string literals and dollar-quoted bodies intact. */
export function stripComments(sql) {
  let out = "";
  let i = 0;
  while (i < sql.length) {
    const c = sql[i];
    const two = sql.slice(i, i + 2);
    if (two === "--") {
      while (i < sql.length && sql[i] !== "\n") i++;
    } else if (two === "/*") {
      const end = sql.indexOf("*/", i + 2);
      i = end < 0 ? sql.length : end + 2;
    } else if (c === "'") {
      let j = i + 1;
      while (j < sql.length) {
        if (sql[j] === "'" && sql[j + 1] === "'") j += 2;
        else if (sql[j] === "'") break;
        else j++;
      }
      out += sql.slice(i, j + 1);
      i = j + 1;
    } else if (c === "$") {
      const m = /^\$[A-Za-z_]*\$/.exec(sql.slice(i));
      if (m) {
        const end = sql.indexOf(m[0], i + m[0].length);
        const stop = end < 0 ? sql.length : end + m[0].length;
        out += sql.slice(i, stop);
        i = stop;
      } else {
        out += c;
        i++;
      }
    } else {
      out += c;
      i++;
    }
  }
  return out;
}

/** Splits `text` at commas that are not inside parentheses, brackets or string literals. */
export function splitTopLevel(text) {
  const parts = [];
  let depth = 0;
  let cur = "";
  for (let i = 0; i < text.length; i++) {
    const c = text[i];
    if (c === "'") {
      let j = i + 1;
      while (j < text.length && !(text[j] === "'" && text[j + 1] !== "'")) j += text[j] === "'" ? 2 : 1;
      cur += text.slice(i, j + 1);
      i = j;
      continue;
    }
    if (c === "(" || c === "[") depth++;
    if (c === ")" || c === "]") depth--;
    if (c === "," && depth === 0) {
      parts.push(cur);
      cur = "";
    } else cur += c;
  }
  if (cur.trim()) parts.push(cur);
  return parts.map((p) => p.trim()).filter(Boolean);
}

/** The text between the parenthesis at `open` and its match (string-literal aware). */
function balanced(text, open) {
  let depth = 0;
  for (let i = open; i < text.length; i++) {
    const c = text[i];
    if (c === "'") {
      let j = i + 1;
      while (j < text.length && !(text[j] === "'" && text[j + 1] !== "'")) j += text[j] === "'" ? 2 : 1;
      i = j;
      continue;
    }
    if (c === "(") depth++;
    if (c === ")") {
      depth--;
      if (depth === 0) return { body: text.slice(open + 1, i), end: i };
    }
  }
  return { body: text.slice(open + 1), end: text.length };
}

const CONSTRAINT_START = /^(CONSTRAINT|CHECK|UNIQUE|PRIMARY|FOREIGN|EXCLUDE|LIKE)\b/i;

/** Parses one column definition (`name type …`); `null` for table constraints. */
export function parseColumn(item) {
  if (CONSTRAINT_START.test(item)) return null;
  const m = /^("?)([A-Za-z_][A-Za-z0-9_]*)\1\s+([\s\S]*)$/.exec(item);
  if (!m) return null;
  const rest = m[3];
  return {
    name: m[2].toLowerCase(),
    type: rest.split(/\s+/)[0].toLowerCase(),
    notNull: /\bNOT\s+NULL\b/i.test(rest) || /\bPRIMARY\s+KEY\b/i.test(rest),
    definition: rest,
  };
}

/**
 * Parses migration texts. Returns `{ tables: Map<name, {columns: Map<col, column>, file}>, views: Set,
 * rls: Set, policies: Map<table, string[]> }`.
 */
export function parseSchema(files) {
  const tables = new Map();
  const views = new Set();
  const rls = new Set();
  const policies = new Map();
  for (const { path, text } of files) {
    const sql = stripComments(text);
    for (const m of sql.matchAll(
      /CREATE\s+TABLE\s+(?:IF\s+NOT\s+EXISTS\s+)?([A-Za-z_][A-Za-z0-9_.]*)\s*\(/gi,
    )) {
      const name = m[1].toLowerCase().replace(/^public\./, "");
      const { body } = balanced(sql, m.index + m[0].length - 1);
      const columns = new Map();
      for (const item of splitTopLevel(body)) {
        const col = parseColumn(item);
        if (col) columns.set(col.name, col);
      }
      tables.set(name, { columns, file: path });
    }
    for (const m of sql.matchAll(
      /ALTER\s+TABLE\s+(?:ONLY\s+)?([A-Za-z_][A-Za-z0-9_]*)\s+ADD\s+COLUMN\s+(?:IF\s+NOT\s+EXISTS\s+)?([^;]*)/gi,
    )) {
      const t = tables.get(m[1].toLowerCase());
      const col = parseColumn(m[2].trim());
      if (t && col) t.columns.set(col.name, col);
    }
    for (const m of sql.matchAll(
      /CREATE\s+(?:OR\s+REPLACE\s+)?(?:MATERIALIZED\s+)?VIEW\s+([A-Za-z_][A-Za-z0-9_]*)/gi,
    )) {
      views.add(m[1].toLowerCase());
    }
    for (const m of sql.matchAll(
      /ALTER\s+TABLE\s+([A-Za-z_][A-Za-z0-9_]*)\s+ENABLE\s+ROW\s+LEVEL\s+SECURITY/gi,
    )) {
      rls.add(m[1].toLowerCase());
    }
    for (const m of sql.matchAll(
      /CREATE\s+POLICY\s+([A-Za-z_][A-Za-z0-9_]*)\s+ON\s+([A-Za-z_][A-Za-z0-9_]*)/gi,
    )) {
      const t = m[2].toLowerCase();
      policies.set(t, [...(policies.get(t) ?? []), m[1].toLowerCase()]);
    }
  }
  return { tables, views, rls, policies };
}

/** Reads and parses every migration under `root`. */
export function schemaOf(root) {
  return parseSchema(migrationFiles(root).map((path) => ({ path, text: readFileSync(path, "utf8") })));
}

/** Reads a `name  # reason` list; returns Map<name, reason> and the lines that lack a reason. */
export function readReasonList(path) {
  const entries = new Map();
  const missing = [];
  if (!existsSync(path)) return { entries, missing };
  for (const raw of readFileSync(path, "utf8").split(/\r?\n/)) {
    const line = raw.trim();
    if (!line || line.startsWith("#")) continue;
    const [name, ...rest] = line.split("#");
    const key = name.trim().split(/\s+/)[0];
    const reason = rest.join("#").trim();
    if (!reason) missing.push(key);
    entries.set(key, reason);
  }
  return { entries, missing };
}
