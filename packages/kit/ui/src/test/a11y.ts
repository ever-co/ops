// SPDX-License-Identifier: Apache-2.0
/** The text assistive technology reads from a subtree: text nodes, skipping `aria-hidden` parts. */
export function spokenText(node: Node): string {
  if (node.nodeType === 3) return node.textContent ?? "";
  if (node.nodeType !== 1) return "";
  const el = node as Element;
  if (el.getAttribute("aria-hidden") === "true") return "";
  let out = "";
  for (const child of Array.from(el.childNodes)) out += spokenText(child);
  return out;
}

export function squash(text: string): string {
  return text.replace(/\s+/g, " ").trim();
}
