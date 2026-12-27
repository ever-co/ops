#!/usr/bin/env node
// SPDX-License-Identifier: Apache-2.0
// M9 — no commerce in Ever Ops (the Now-vs-Ops boundary): Ever Now is the commerce
// master; Ever Ops has no checkout, price list, fee engine, buyer invoice or payment route, and stores no price
// it did not read from Ever Now.
//   1. the OpenAPI document (`ever-ops-admin openapi`) has no path segment about checkout, payments, prices,
//      fees, buyer invoices, charges, refunds, carts or purchases; **no operation accepts a price** — no
//      request body property or query parameter speaks the price / fee / charge vocabulary; a response
//      may carry a price only as a mirror (the property's object, or the object holding it, has `source`
//      and `read_at`: read from Ever Now, with its time), and never on `/v1/public/*` except the Ever
//      Works catalogue route;
//   2. no migration creates a commerce table (checkout, price list, fee rule, buyer invoice, payment,
//      refund, hour block, cart, coupon …); the mirror and provider-side tables are allowed by name;
//   3. the schema rule: every column whose name speaks the price / fee / charge vocabulary must be listed in
//      tools/no-commerce-columns.txt as `table.column  # <category>: <reason>` with a category from
//      CATEGORIES; a `mirror` column must sit in a table with a `read_at timestamptz NOT NULL` column (the
//      provenance of a value read from Ever Now); a few names can never be allowed (buyer / platform fees, list
//      and unit prices, fee rules, payment intents, cards, checkout). Stale entries fail too.
// Usage: node tools/check-no-commerce.mjs <openapi.json> [root] | --self-test (every known-bad control MUST fail)
import { existsSync, readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { readReasonList, schemaOf } from "./lib/sql-schema.mjs";

const FORBIDDEN_SEGMENT =
  /^(checkouts?|payments?|payment-intents?|prices?|pricing|price-lists?|fees?|invoices?|charges?|refunds?|carts?|purchases?|buy|subscriptions?)$/;
const ALLOWED_PATHS = [
  /\/usage-invoices(\/|$)/,
  /\/payout-statements(\/|$)/,
  /^\/v1\/webhooks\/stripe\/connect$/,
];
const FORBIDDEN_TABLE =
  /^(checkout\w*|price_lists?|rate_cards?|fee_rules?|fees|transaction_fees|invoices?|invoice_lines|buyer_invoices?|credit_notes?|payments?|payment_intents?|refunds?|hour_blocks?|carts?|cart_items|charges|coupons?|discounts?)$/;
const ALLOWED_TABLES = new Set([
  "ever_now_price_mirror",
  "provider_usage_invoices",
  "platform_usage_charges",
]);

/** Column-name tokens (split at `_`) that speak commerce. */
const VOCAB = new Set([
  "price",
  "prices",
  "pricing",
  "hourly",
  "rate",
  "rates",
  "discount",
  "discounts",
  "fee",
  "fees",
  "charge",
  "charges",
  "charged",
  "checkout",
  "invoice",
  "invoices",
  "payment",
  "payments",
  "refund",
  "refunds",
  "card",
  "tariff",
  "markup",
  "coupon",
  "subscription",
]);
/** Token sequences that are never allowed, whatever the allowlist says. */
const NEVER = [
  ["buyer", "fee"],
  ["platform", "fee"],
  ["seller", "fee"],
  ["fee", "rule"],
  ["fee", "bps"],
  ["fee", "pct"],
  ["fee", "rate"],
  ["list", "price"],
  ["unit", "price"],
  ["price", "list"],
  ["buyer", "price"],
  ["payment", "intent"],
  ["checkout"],
  ["card"],
  ["markup"],
  ["coupon"],
  ["stripe", "customer"],
  ["charge", "id"],
  ["invoice", "issuer"],
  ["amount", "charged"],
];
const CATEGORIES = new Set([
  "mirror", // a value read from Ever Now, kept with its read_at (the only kind of price Ever Ops holds)
  "reported", // a fact of one purchase / payout as the channel reported it (Ever Now, Ever Works)
  "pass-through", // money that passes through to the provider (payout statement lines, trial fee)
  "at-cost", // Ever One usage recovered from providers at cost (no mark-up)
  "provider-invoice", // the at-cost CMU- usage invoices to providers, never to buyers
  "display", // display-only conversion data
]);

function tokens(name) {
  return name.toLowerCase().split("_").filter(Boolean);
}

function containsSeq(toks, seq) {
  for (let i = 0; i + seq.length <= toks.length; i++) {
    if (seq.every((s, k) => toks[i + k] === s)) return true;
  }
  return false;
}

/** The one public route allowed to carry mirrored prices (api-spec §4.5). */
const PUBLIC_PRICE_ROUTE = /^\/v1\/public\/catalogue$/;
const METHODS = ["get", "put", "post", "patch", "delete"];

const speaksPrice = (name) =>
  !API_NOT_COMMERCE.has(name) && tokens(name.replaceAll("-", "_")).some((tk) => VOCAB.has(tk));

/** Resolves a local `$ref` (`#/components/schemas/X`). */
function deref(doc, schema) {
  let s = schema;
  for (let i = 0; i < 16 && s && typeof s.$ref === "string"; i++) {
    const parts = s.$ref.replace(/^#\//, "").split("/");
    s = parts.reduce((node, p) => node?.[p.replaceAll("~1", "/").replaceAll("~0", "~")], doc);
  }
  return s ?? {};
}

/** The channels a price may be mirrored from (Ever Now listings; Ever Works prices on its one route). */
const MIRROR_SOURCES = new Set(["ever_now", "ever_works"]);

/**
 * A mirror is an object with `read_at` and a `source` whose schema pins it to mirror channels (`const`, or an
 * `enum` of only those values). A free-text `source` does not make an object a mirror: the exemption covers a
 * whole subtree, so it must be earned by the type, not by a field name.
 */
function isMirror(doc, o) {
  if (!o?.properties?.read_at || !o?.properties?.source) return false;
  const src = deref(doc, o.properties.source);
  const values = src.const !== undefined ? [src.const] : Array.isArray(src.enum) ? src.enum : [];
  return values.length > 0 && values.every((v) => MIRROR_SOURCES.has(v));
}

/**
 * Calls `visit(name, propSchema, inMirror)` for every property reachable from `schema`. `inMirror` is true
 * once the walk is inside an object that is a mirror (see `isMirror`), or the property's own
 * object is one: everything under a mirror carries its provenance.
 */
function walkProperties(doc, schema, visit, inMirror = false, visited = new Map()) {
  const s = deref(doc, schema);
  if (!s || typeof s !== "object") return;
  const mirrored = inMirror || isMirror(doc, s);
  const states = visited.get(s) ?? new Set();
  if (states.has(mirrored)) return; // once per schema and mirror state (also ends cycles)
  states.add(mirrored);
  visited.set(s, states);
  for (const [name, prop] of Object.entries(s.properties ?? {})) {
    const p = deref(doc, prop);
    visit(name, p, mirrored || isMirror(doc, p));
    walkProperties(doc, prop, visit, mirrored, visited);
  }
  for (const k of ["allOf", "oneOf", "anyOf"])
    for (const sub of s[k] ?? []) walkProperties(doc, sub, visit, mirrored, visited);
  if (s.items) walkProperties(doc, s.items, visit, mirrored, visited);
  if (s.additionalProperties && typeof s.additionalProperties === "object") {
    walkProperties(doc, s.additionalProperties, visit, mirrored, visited);
  }
}

/**
 * API property names that contain a price-vocabulary token but are not commerce, each with its reason.
 * (Columns have their own list, tools/no-commerce-columns.txt.)
 */
const API_NOT_COMMERCE = new Map([
  ["card_blurb", "a catalogue card's blurb (data-model agent_profiles.tr.card_blurb), not a payment card"],
]);

/**
 * Response properties that carry provider money passed through on the provider's own payout statement — the same
 * pass-through columns `tools/no-commerce-columns.txt` allows on `payout_statements` — each allowed ONLY in a
 * response of the routes its pattern names (never in a request, never on a public route, never anywhere else).
 */
const API_PASS_THROUGH = [
  {
    route: /^\/v1\/provider\/\{provider\}\/payout-statements(\/\{id\})?$/,
    method: "get",
    fields: new Map([
      [
        "channel_fees_minor",
        "pass-through: the channel's seller fee the provider bears (payout_statements, ledger)",
      ],
      ["trial_fees_minor", "pass-through: trial verification fees paid to the provider in full"],
    ]),
  },
];

const passThrough = (method, path, name) =>
  API_PASS_THROUGH.some((r) => r.method === method && r.route.test(path) && r.fields.has(name));

export function checkOpenapi(doc) {
  const errors = [];
  for (const [path, item] of Object.entries(doc.paths ?? {})) {
    if (!ALLOWED_PATHS.some((re) => re.test(path))) {
      const bad = path.split("/").filter((seg) => FORBIDDEN_SEGMENT.test(seg));
      if (bad.length > 0) errors.push(`OpenAPI path ${path} is a commerce route (${bad.join(", ")})`);
    }
    for (const method of METHODS) {
      const op = item?.[method];
      if (!op) continue;
      const where = `${method.toUpperCase()} ${path}`;
      for (const param of [...(item.parameters ?? []), ...(op.parameters ?? [])]) {
        const p = deref(doc, param);
        if (p.in !== "path" && p.in !== "header" && speaksPrice(p.name ?? "")) {
          errors.push(`${where} accepts the ${p.in} parameter "${p.name}" (M9: no endpoint accepts a price)`);
        }
      }
      for (const media of Object.values(deref(doc, op.requestBody ?? {}).content ?? {})) {
        walkProperties(doc, media.schema, (name) => {
          if (speaksPrice(name)) {
            errors.push(`${where} accepts "${name}" in its body (M9: no endpoint accepts a price)`);
          }
        });
      }
      for (const [status, answer] of Object.entries(op.responses ?? {})) {
        for (const media of Object.values(deref(doc, answer).content ?? {})) {
          walkProperties(doc, media.schema, (name, _prop, mirrored) => {
            if (!speaksPrice(name) || passThrough(method, path, name)) return;
            if (path.startsWith("/v1/public/") && !PUBLIC_PRICE_ROUTE.test(path)) {
              errors.push(`${where} → ${status} carries "${name}" on a public route (no public price)`);
            } else if (!mirrored) {
              errors.push(
                `${where} → ${status} carries "${name}" without "source" + "read_at" (M9: a price is only ever an Ever Now mirror)`,
              );
            }
          });
        }
      }
    }
  }
  return errors;
}

/** Tables and columns of the migrations under `root` against the M9 rules. */
export function checkSchema(root) {
  const errors = [];
  const { tables } = schemaOf(root);
  const { entries: allow, missing } = readReasonList(join(root, "tools", "no-commerce-columns.txt"));
  for (const key of missing) errors.push(`no-commerce-columns.txt: ${key} has no reason`);
  for (const [name, t] of tables) {
    if (FORBIDDEN_TABLE.test(name) && !ALLOWED_TABLES.has(name)) {
      errors.push(`migration creates commerce table ${name} (${t.file})`);
    }
    for (const col of t.columns.keys()) {
      const toks = tokens(col);
      const never = NEVER.find((seq) => containsSeq(toks, seq));
      if (never) {
        errors.push(`column ${name}.${col} is commerce and can never be allowed (${never.join("_")}; M9)`);
        continue;
      }
      if (!toks.some((tk) => VOCAB.has(tk))) continue;
      const key = `${name}.${col}`;
      if (!allow.has(key)) {
        errors.push(
          `column ${key} speaks the price/fee/charge vocabulary and is not in tools/no-commerce-columns.txt (M9: Ever Ops stores no price it did not read from Ever Now)`,
        );
      }
    }
  }
  for (const [key, reason] of allow) {
    const [table, col] = key.split(".");
    const t = tables.get(table);
    if (!t || !col || !t.columns.has(col)) {
      errors.push(`no-commerce-columns.txt: ${key} does not exist (stale entry)`);
      continue;
    }
    const category = reason.split(":")[0].trim();
    if (!CATEGORIES.has(category)) {
      errors.push(
        `no-commerce-columns.txt: ${key} has category "${category}", not one of ${[...CATEGORIES].join(", ")}`,
      );
      continue;
    }
    if (category === "mirror") {
      const readAt = t.columns.get("read_at");
      if (readAt?.type !== "timestamptz" || !readAt.notNull) {
        errors.push(
          `no-commerce-columns.txt: ${key} is a mirror but ${table} has no "read_at timestamptz NOT NULL" (provenance)`,
        );
      }
    }
  }
  return errors;
}

/** Back-compat name used by older callers. */
export const checkMigrations = checkSchema;

const here = dirname(fileURLToPath(import.meta.url));
const repo = join(here, "..");

if (process.argv.includes("--self-test")) {
  const fx = join(here, "fixtures", "no-commerce");
  const bad = JSON.parse(readFileSync(join(fx, "openapi-bad.json"), "utf8"));
  const badApi = JSON.parse(readFileSync(join(fx, "openapi-bad-api.json"), "utf8"));
  const good = JSON.parse(readFileSync(join(fx, "openapi-good.json"), "utf8"));
  const controls = [
    ["bad OpenAPI document", checkOpenapi(bad), /is a commerce route/, 2],
    ["API accepting a price in a body", checkOpenapi(badApi), /accepts "hourly_rate" in its body/, 1],
    ["API accepting a price in a query", checkOpenapi(badApi), /accepts the query parameter "max_price"/, 1],
    [
      "API answering a price without provenance",
      checkOpenapi(badApi),
      /carries "price" without "source" \+ "read_at"/,
      1,
    ],
    ["public route carrying a price", checkOpenapi(badApi), /carries "price" on a public route/, 1],
    [
      "pass-through field outside the payout-statement routes",
      checkOpenapi(badApi),
      /GET \/v1\/client\/statements → 200 carries "channel_fees_minor" without/,
      1,
    ],
    [
      "price under a free-text `source` (not a mirror)",
      checkOpenapi(badApi),
      /GET \/v1\/client\/notifications → 200 carries "(invoice|fee)" without/,
      1,
    ],
    [
      "bad migration (price list table)",
      checkSchema(join(fx, "bad-migration")),
      /commerce table price_lists/,
      1,
    ],
    [
      "bad schema (unlisted rate column)",
      checkSchema(join(fx, "bad-schema")),
      /teams\.team_hourly_minor .*not in tools/,
      1,
    ],
    [
      "bad schema (buyer fee column)",
      checkSchema(join(fx, "bad-schema")),
      /engagements\.buyer_fee_minor is commerce and can never be allowed/,
      1,
    ],
    [
      "bad schema (mirror without read_at)",
      checkSchema(join(fx, "bad-schema")),
      /people\.hourly_minor is a mirror but people has no "read_at/,
      1,
    ],
    [
      "bad schema (stale allowlist entry)",
      checkSchema(join(fx, "bad-schema")),
      /gone\.price_minor does not exist/,
      1,
    ],
  ];
  let failed = false;
  for (const [name, errors, expected, min] of controls) {
    const hits = errors.filter((e) => expected.test(e)).length;
    const ok = hits >= min;
    console.log(
      `${ok ? "ok  " : "FAIL"} control ${name}: ${ok ? "rejected as expected" : `not rejected (${errors.join("; ") || "no errors"})`}`,
    );
    failed ||= !ok;
  }
  const goodErrors = checkOpenapi(good);
  console.log(`${goodErrors.length === 0 ? "ok  " : "FAIL"} good OpenAPI document passes`);
  failed ||= goodErrors.length > 0;
  const real = checkSchema(repo);
  console.log(`${real.length === 0 ? "ok  " : "FAIL"} repository schema (tables + columns)`);
  for (const e of real) console.error(`  ${e}`);
  process.exit(failed || real.length > 0 ? 1 : 0);
}

const openapiFile = process.argv[2];
if (!openapiFile || !existsSync(openapiFile)) {
  console.error("usage: check-no-commerce.mjs <openapi.json> [root] | --self-test");
  process.exit(2);
}
const doc = JSON.parse(readFileSync(openapiFile, "utf8"));
const errors = [...checkOpenapi(doc), ...checkSchema(process.argv[3] ?? repo)];
if (Object.keys(doc.paths ?? {}).length === 0)
  errors.push("the OpenAPI document lists no paths (green by absence)");
if (errors.length > 0) {
  for (const e of errors) console.error(`check-no-commerce: ${e}`);
  process.exit(1);
}
console.log(
  `check-no-commerce: ${Object.keys(doc.paths).length} API paths, no commerce route, table or column (M9)`,
);
