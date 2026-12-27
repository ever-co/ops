#!/usr/bin/env node
// SPDX-License-Identifier: Apache-2.0
// The kit's source rules (ui-kit-spec §2, §5; testing-strategy §2.3 "UI kit"), over the kit, the
// gallery and both apps:
//   raw-hex          no raw colour past packages/kit/tokens/src/tokens.css (tokens only)
//   physical-dir     logical properties only: no ml-/mr-/pl-/pr-/left-/right-/text-left/border-l … utilities
//   important        no `!important`, no Tailwind important modifier
//   inline-style     inline styles may set CSS variables only
//   money-format     only packages/kit/ui/src/lib/price.ts formats money; no "$<digits>" literal elsewhere —
//                    a price exists only as the Ever Now mirror (Ever Ops has no commerce)
//   price-input      the apps never let anyone type a price: no MoneyInput, no form field named with price
//                    vocabulary (price, rate, fee, discount, billing mode, *_minor …) — prices are set in
//                    Ever Now's seller console and only mirrored (provider portal)
//   commerce-cta     no checkout wording ("Add to cart", "Pay now", "Buy now", "Proceed to checkout")
//   brand            never "Managed Agents" as a brand
//   via-ever         a buyer's-tool preview (AgentIdentityPreview) never says "Ever Ops" and never renders
//                    the Operated mark
// Comments are ignored (prose about a rule never trips it); tests are exempt from the style rules.
// Usage: node tools/check-ui-kit.mjs | --self-test (the known-bad fixture MUST trip every rule)
import { existsSync, readdirSync, readFileSync, statSync } from "node:fs";
import { dirname, extname, join, relative } from "node:path";
import { fileURLToPath } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const repo = join(here, "..");
const ROOTS = [
  "packages/kit/ui/src",
  "packages/kit/tokens/src",
  "packages/kit/gallery/src",
  "apps/web/src",
  "apps/admin/src",
];
const SKIP_DIRS = new Set(["node_modules", "dist", ".vinxi", ".output", "__snapshots__"]);
const TEXT = new Set([".ts", ".tsx", ".css", ".mjs", ".js"]);
const RULES = [
  "raw-hex",
  "physical-dir",
  "important",
  "inline-style",
  "money-format",
  "price-input",
  "commerce-cta",
  "brand",
  "via-ever",
];
const PRICE_FILE = "packages/kit/ui/src/lib/price.ts";
/** A form field name that would carry a price (word-bounded: `concurrency` is not `currency`). */
const PRICE_FIELD =
  /\b(price|prices|pricing|rate|rates|fee|fees|discount|discounts|amount|amounts|currency|billing|billing_mode|cents|cost|costs|charge|tariff)\b|_minor\b|\bprice_|\brate_/i;
const TOKENS_FILE = "packages/kit/tokens/src/tokens.css";

// Physical-direction utilities: prefixes that need a value, and whole utilities.
const PHYSICAL = [
  /^-?(?:ml|mr|pl|pr|left|right|border-l|border-r|rounded-l|rounded-r|rounded-tl|rounded-tr|rounded-bl|rounded-br|scroll-ml|scroll-mr|scroll-pl|scroll-pr)-[\w[\]./%#-]+$/,
  /^(?:border-l|border-r|rounded-l|rounded-r|text-left|text-right|float-left|float-right|clear-left|clear-right|space-x-reverse)$/,
];
const CLASS_LIKE = /^[\w\s:[\]&_/.%()#,>*=+!-]*$/;
const HEX_IN_CODE =
  /\[#[0-9a-f]{3,8}\]|(?:color|background|fill|stroke|border)\w*["']?\s*[:=]\s*["']#[0-9a-f]{3,8}\b|["']#(?:[0-9a-f]{6}|[0-9a-f]{8})["']/i;

function walk(dir, out = []) {
  if (!existsSync(dir)) return out;
  for (const name of readdirSync(dir)) {
    if (SKIP_DIRS.has(name)) continue;
    const p = join(dir, name);
    if (statSync(p).isDirectory()) walk(p, out);
    else if (TEXT.has(extname(p))) out.push(p);
  }
  return out;
}

const isTest = (rel) => /\.test\.[cm]?[jt]sx?$/.test(rel) || rel.includes("/test/");

/** Blanks comments (keeping line breaks) so prose about a rule never trips it. */
function stripComments(text, ext) {
  const blank = (m) => m.replace(/[^\n]/g, " ");
  let out = text.replace(/\/\*[\s\S]*?\*\//g, blank);
  if (ext !== ".css") out = out.replace(/^[ \t]*\/\/.*$/gm, blank);
  return out;
}

/** String literals of a TS/TSX source (double, single, template) with their line numbers. */
function strings(text) {
  const out = [];
  const re = /"(?:[^"\\\n]|\\.)*"|'(?:[^'\\\n]|\\.)*'|`(?:[^`\\]|\\.)*`/g;
  for (const m of text.matchAll(re)) {
    out.push({ value: m[0].slice(1, -1), line: text.slice(0, m.index).split("\n").length });
  }
  return out;
}

/** Utility tokens of a class string, without variant prefixes (hover:, sm:, [&_a]:). */
function utilities(value) {
  return value
    .split(/\s+/)
    .filter(Boolean)
    .map((t) => t.replace(/^(?:[\w-]+:|\[[^\]]*\]:)+/, ""));
}

/** Returns findings `{ rule, file, line, text }` for one file. */
export function scanFile(rel, raw) {
  const ext = extname(rel);
  const text = stripComments(raw, ext);
  const lines = text.split("\n");
  const test = isTest(rel);
  const findings = [];
  const add = (rule, line, what) =>
    findings.push({ rule, file: rel, line, text: String(what).trim().slice(0, 120) });

  if (!test) {
    lines.forEach((l, i) => {
      if (!rel.endsWith(TOKENS_FILE)) {
        if (ext === ".css" ? /#[0-9a-f]{3,8}\b/i.test(l) : HEX_IN_CODE.test(l)) add("raw-hex", i + 1, l);
      }
      if (/!important/.test(l)) add("important", i + 1, l);
      if (/\b(add to cart|pay now|buy now|proceed to checkout|checkout now)\b/i.test(l))
        add("commerce-cta", i + 1, l);
      if (/managed agents?\b/i.test(l) && !/\bnever\b/i.test(l)) add("brand", i + 1, l);
      if (
        (ext === ".ts" || ext === ".tsx") &&
        !rel.endsWith(PRICE_FILE) &&
        /style\s*:\s*["']currency["']/.test(l)
      )
        add("money-format", i + 1, l);
    });
  }

  if ((ext === ".ts" || ext === ".tsx") && !test) {
    for (const s of strings(text)) {
      if (CLASS_LIKE.test(s.value)) {
        for (const u of utilities(s.value)) {
          if (PHYSICAL.some((re) => re.test(u))) add("physical-dir", s.line, `${u} in "${s.value}"`);
          if (/^![a-z]|^[a-z][\w-]*!$/.test(u)) add("important", s.line, `${u} in "${s.value}"`);
        }
      }
      if (!rel.endsWith(PRICE_FILE) && /\$\d/.test(s.value.replace(/\$\{[^}]*\}/g, "")))
        add("money-format", s.line, s.value);
    }
    // Outside the kit (the apps, the control): no price input of any kind.
    if (!rel.startsWith("packages/")) {
      const lineOf = (index) => text.slice(0, index).split("\n").length;
      for (const m of text.matchAll(/<MoneyInput\b/g)) add("price-input", lineOf(m.index), "MoneyInput");
      for (const m of text.matchAll(/\bname=(?:"([^"]*)"|\{`([^`]*)`\}|\{"([^"]*)"\})/g)) {
        const value = (m[1] ?? m[2] ?? m[3] ?? "").replace(/\$\{[^}]*\}/g, "");
        if (PRICE_FIELD.test(value.replaceAll(".", " ")))
          add("price-input", lineOf(m.index), `name="${value}"`);
      }
    }
    for (const m of text.matchAll(/style=\{\{([\s\S]*?)\}\}/g)) {
      const line = text.slice(0, m.index).split("\n").length;
      for (const k of (m[1] ?? "").matchAll(/(?:^|,)\s*["']?([\w-]+)["']?\s*:/g)) {
        if (!k[1]?.startsWith("--")) add("inline-style", line, `style key "${k[1]}"`);
      }
    }
    for (const m of text.matchAll(/style="([^"]*)"/g)) {
      const line = text.slice(0, m.index).split("\n").length;
      for (const decl of (m[1] ?? "").split(";").filter((d) => d.trim())) {
        if (!decl.trim().startsWith("--")) add("inline-style", line, decl);
      }
    }
  }

  if (/identity-preview/.test(rel) && !test) {
    lines.forEach((l, i) => {
      if (/Ever Ops\b/.test(l)) add("via-ever", i + 1, l);
      if (/\b(OperatedBadge|AgentModeBadge)\b/.test(l)) add("via-ever", i + 1, l);
    });
  }
  return findings;
}

function scanTree(base, roots) {
  const findings = [];
  for (const root of roots) {
    for (const file of walk(join(base, root))) {
      const rel = relative(base, file).replaceAll("\\", "/");
      findings.push(...scanFile(rel, readFileSync(file, "utf8")));
    }
  }
  return findings;
}

if (process.argv.includes("--self-test")) {
  const control = scanTree(join(here, "fixtures", "ui-kit"), ["bad"]);
  const tripped = new Set(control.map((f) => f.rule));
  const missing = RULES.filter((r) => !tripped.has(r));
  const ok = missing.length === 0;
  console.log(
    `${ok ? "ok  " : "FAIL"} control: bad fixture → ${[...tripped].sort().join(", ")}${ok ? "" : ` (missing: ${missing.join(", ")})`}`,
  );
  const findings = scanTree(repo, ROOTS);
  console.log(
    `${findings.length === 0 ? "ok  " : "FAIL"} kit, gallery and apps: ${findings.length} finding(s)`,
  );
  for (const f of findings) console.error(`  ${f.rule} ${f.file}:${f.line} ${f.text}`);
  process.exit(ok && findings.length === 0 ? 0 : 1);
}

const findings = scanTree(repo, ROOTS);
if (findings.length > 0) {
  for (const f of findings) console.error(`check-ui-kit: ${f.rule} ${f.file}:${f.line} ${f.text}`);
  process.exit(1);
}
console.log(
  "check-ui-kit: tokens only, logical properties, no !important, CSS-variable inline styles, no price outside the Ever Now mirror",
);
