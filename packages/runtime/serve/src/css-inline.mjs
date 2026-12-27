// SPDX-License-Identifier: Apache-2.0
// The inline critical-CSS budget (architecture §12 P15): Ever Ops's marketing routes carry the full
// Tailwind + Kobalte kit, and the stylesheet is inlined into the HTML when it fits 64 KB — a
// recorded deviation from Ever Now's 32 KB rule. One decision function, shared by the production
// server (serve.mjs) and the CI gate (tools/check-css-budget.mjs), so the two can never disagree.

/** 64 KB. */
export const CSS_INLINE_MAX_BYTES = 64 * 1024;

/** Whether a stylesheet of `css` is inlined; the reason says why not. */
export function inlineDecision(css, href = "stylesheet") {
  const bytes = Buffer.byteLength(css, "utf8");
  if (bytes > CSS_INLINE_MAX_BYTES) {
    return {
      inline: false,
      bytes,
      reason: `${href} is ${bytes} bytes, over the ${CSS_INLINE_MAX_BYTES}-byte inline budget`,
    };
  }
  return { inline: true, bytes, reason: "within budget" };
}

/** Stylesheet hrefs linked from an HTML document. */
export function stylesheetHrefs(html) {
  const hrefs = [];
  for (const m of html.matchAll(/<link\b[^>]*>/gi)) {
    const tag = m[0];
    if (!/\brel=["']?stylesheet/i.test(tag)) continue;
    const href = tag.match(/\bhref=["']([^"']+)["']/i);
    if (href) hrefs.push(href[1]);
  }
  return hrefs;
}
