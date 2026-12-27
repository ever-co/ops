// SPDX-License-Identifier: Apache-2.0
/** Hours and start-time formatting shared by the kit (customer-app §8.2 `HoursText`). */

/** Integer minutes as "4 h 06 min"; under an hour "45 min". Negative values read as 0. */
export function formatMinutes(minutes: number): string {
  const m = Math.max(0, Math.round(minutes));
  const h = Math.floor(m / 60);
  const rest = m % 60;
  if (h === 0) return `${rest} min`;
  return `${h} h ${String(rest).padStart(2, "0")} min`;
}

/** "Tue 12 Nov, 09:00" in the given IANA time zone (the organization's; default UTC). */
export function formatStart(startsAt: string | Date, timeZone = "UTC"): string {
  return new Intl.DateTimeFormat("en-GB", {
    weekday: "short",
    day: "numeric",
    month: "short",
    hour: "2-digit",
    minute: "2-digit",
    timeZone,
  }).format(typeof startsAt === "string" ? new Date(startsAt) : startsAt);
}

/** ISO string for `<time datetime>`. */
export function isoOf(value: string | Date): string {
  return (typeof value === "string" ? new Date(value) : value).toISOString();
}

/** Two-letter initials of a name ("Rhea S." → "RS", "Jigsaw Squad" → "JS"). */
export function initialsOf(name: string): string {
  const words = name
    .replace(/[^\p{L}\p{N}\s]/gu, " ")
    .split(/\s+/)
    .filter(Boolean);
  const letters = words.length >= 2 ? [words[0]?.[0], words[1]?.[0]] : [words[0]?.[0], words[0]?.[1]];
  return letters.filter(Boolean).join("").toUpperCase() || "?";
}

/**
 * A typed duration → integer minutes: "4:06" (h:mm), "4.1" or "4" (hours), "246m", "4h", "4h 6m".
 * Anything else → null.
 */
export function parseMinutes(text: string): number | null {
  const t = text.trim().toLowerCase();
  let m = t.match(/^(\d+):([0-5]\d)$/);
  if (m) return Number(m[1]) * 60 + Number(m[2]);
  m = t.match(/^(\d+(?:\.\d+)?)\s*h?$/);
  if (m) return Math.round(Number(m[1]) * 60);
  m = t.match(/^(\d+)\s*m(?:in)?$/);
  if (m) return Number(m[1]);
  m = t.match(/^(\d+)\s*h\s*(\d+)\s*m(?:in)?$/);
  if (m) return Number(m[1]) * 60 + Number(m[2]);
  return null;
}
