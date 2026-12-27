// SPDX-License-Identifier: Apache-2.0
// Minimal, dependency-free reading of the Cargo.toml shapes this workspace uses: the workspace
// `members` list, a package `name`, and the `ever-ops-*` / `ever-one-*` entries of every dependency table.

import { readFileSync } from "node:fs";

/** The `members = [ … ]` strings of a workspace manifest. */
export function workspaceMembers(text) {
  const m = text.match(/^members\s*=\s*\[([\s\S]*?)\]/m);
  if (!m) return [];
  return [...m[1].matchAll(/"([^"]+)"/g)].map((x) => x[1]);
}

/** The package name of a crate manifest. */
export function packageName(text) {
  const section = text.split(/^\[/m).find((s) => s.startsWith("package]"));
  const m = section?.match(/^name\s*=\s*"([^"]+)"/m);
  return m ? m[1] : null;
}

/**
 * `ever-ops-*` (and vendored `ever-one-*`) dependencies by kind: { normal: [...], dev: [...], build: [...] }.
 * Handles `[dependencies]`, `[dev-dependencies]`, `[build-dependencies]` and their
 * `[target.'…'.<kind>]` forms; entries may be `name = …` or `name.workspace = true`.
 */
export function opsDeps(text) {
  const out = { normal: [], dev: [], build: [] };
  let kind = null;
  for (const raw of text.split(/\r?\n/)) {
    const line = raw.trim();
    const header = line.match(/^\[(.+)\]$/);
    if (header) {
      const h = header[1];
      kind = /(^|\.)dev-dependencies$/.test(h)
        ? "dev"
        : /(^|\.)build-dependencies$/.test(h)
          ? "build"
          : /(^|\.)dependencies$/.test(h)
            ? "normal"
            : null;
      continue;
    }
    if (!kind) continue;
    const dep = line.match(/^((?:ever-ops|ever-one)-[a-z0-9-]+)\s*(=|\.)/);
    if (dep) out[kind].push(dep[1]);
  }
  return out;
}

export function read(path) {
  return readFileSync(path, "utf8");
}
