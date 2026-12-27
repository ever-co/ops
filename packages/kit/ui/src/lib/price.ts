// SPDX-License-Identifier: Apache-2.0
/**
 * Mirrored prices (Ever Ops has no commerce): Ever Ops has no commerce and never shows a
 * price it did not read from Ever Now. Every price the kit renders is a `MirroredPrice` — the row of
 * `ever_now_listing_current` with its `read_at` — and this is the ONLY file in the kit and
 * the apps that formats money (`tools/check-kit-copy.mjs` enforces it, with a known-bad control).
 */
import { PRICE_UNIT, type PriceUnit } from "./copy.ts";

export interface MirroredPrice {
  /** Integer minor units (cents), as mirrored; any positive value (no floor). */
  amountMinor: number;
  /** ISO 4217; Ever Now prices in USD. */
  currency: string;
  unit: PriceUnit;
  /** Required and literal: the price was read from Ever Now. */
  source: "ever_now";
  /** ISO 8601 time the mirror read the price from Ever Now. */
  readAt: string;
}

/** Whether a value is a price the kit may render (source Ever Now, a valid read time, a positive integer). */
export function isMirroredPrice(price: unknown): price is MirroredPrice {
  if (typeof price !== "object" || price === null) return false;
  const p = price as Partial<MirroredPrice>;
  return (
    p.source === "ever_now" &&
    typeof p.readAt === "string" &&
    !Number.isNaN(Date.parse(p.readAt)) &&
    typeof p.amountMinor === "number" &&
    Number.isInteger(p.amountMinor) &&
    p.amountMinor > 0 &&
    typeof p.currency === "string" &&
    /^[A-Z]{3}$/.test(p.currency) &&
    typeof p.unit === "string" &&
    p.unit in PRICE_UNIT
  );
}

/** "$29" for whole amounts, "$29.50" otherwise (en-US, the currency's symbol). */
export function formatAmount(price: MirroredPrice): string {
  const whole = price.amountMinor % 100 === 0;
  return new Intl.NumberFormat("en-US", {
    style: "currency",
    currency: price.currency,
    minimumFractionDigits: whole ? 0 : 2,
    maximumFractionDigits: 2,
  }).format(price.amountMinor / 100);
}

/** "per operated agent-hour", … */
export function unitLabel(price: MirroredPrice): string {
  return PRICE_UNIT[price.unit];
}

/** "24 Oct 2026, 17:05 UTC" — when the mirror read the price (shown with every price). */
export function formatReadAt(readAt: string, timeZone = "UTC"): string {
  return new Intl.DateTimeFormat("en-GB", {
    day: "numeric",
    month: "short",
    year: "numeric",
    hour: "2-digit",
    minute: "2-digit",
    timeZone,
    timeZoneName: "short",
  }).format(new Date(readAt));
}

export interface BlockDiscount {
  /** Hours bought at once from which the discount applies. */
  minHours: number;
  /** Whole percent off (the provider decides, in Ever Now). */
  percentOff: number;
}

/** "10 % off from 40 h". */
export function formatBlockDiscount(d: BlockDiscount): string {
  return `${d.percentOff} % off from ${d.minHours} h`;
}

/**
 * An amount Ever Ops itself owns (a payout threshold, an Ever One cost cap — never a buyer price) as
 * "$29.50", from integer minor units. Lives here so money is formatted in exactly one file.
 */
export function formatMinorAmount(minor: number, currency = "USD"): string {
  return new Intl.NumberFormat("en-US", { style: "currency", currency }).format(minor / 100);
}

/** "29.50" / "1,234.5" / "29" → integer minor units; anything else (or negative, or > 2 decimals) → null. */
export function parseMinorAmount(text: string): number | null {
  const t = text.trim().replace(/^\$/, "").replaceAll(",", "");
  if (!/^\d+(\.\d{1,2})?$/.test(t)) return null;
  const [whole, frac = ""] = t.split(".");
  return Number(whole) * 100 + Number(frac.padEnd(2, "0"));
}
