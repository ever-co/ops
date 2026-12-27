// SPDX-License-Identifier: Apache-2.0
/**
 * Joins class names, dropping falsy parts. No class merging: a caller's `class` is appended after
 * the component's own classes (ui-kit decision: `cva` for variants, no tailwind-merge — the kit
 * avoids conflicting utilities instead of resolving them at runtime).
 */
export function cn(...parts: Array<string | false | null | undefined>): string {
  return parts.filter(Boolean).join(" ");
}
