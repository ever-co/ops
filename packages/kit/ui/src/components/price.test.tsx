// SPDX-License-Identifier: Apache-2.0
import { render } from "@solidjs/testing-library";
import { describe, expect, it } from "vitest";
import { formatAmount, isMirroredPrice, type MirroredPrice } from "../lib/price.ts";
import { spokenText, squash } from "../test/a11y.ts";
import { mirrored, READ_AT } from "../test/fixtures.ts";
import { HoursBalance, HoursMeter } from "./hours.tsx";
import { ListedPrice, RateChip } from "./price.tsx";

describe("no price without Ever Now (Now-vs-Ops boundary)", () => {
  // Known-bad controls: each of these must render NOTHING.
  const notMirrored: Array<[string, unknown]> = [
    ["no source", { amountMinor: 2900, currency: "USD", unit: "hour", readAt: READ_AT }],
    [
      "another source",
      { amountMinor: 2900, currency: "USD", unit: "hour", source: "ever_ops", readAt: READ_AT },
    ],
    ["no read time", { amountMinor: 2900, currency: "USD", unit: "hour", source: "ever_now" }],
    [
      "unreadable read time",
      { amountMinor: 2900, currency: "USD", unit: "hour", source: "ever_now", readAt: "x" },
    ],
    [
      "fractional minor units",
      { amountMinor: 29.5, currency: "USD", unit: "hour", source: "ever_now", readAt: READ_AT },
    ],
    ["zero", { amountMinor: 0, currency: "USD", unit: "hour", source: "ever_now", readAt: READ_AT }],
    [
      "unknown unit",
      { amountMinor: 2900, currency: "USD", unit: "seat", source: "ever_now", readAt: READ_AT },
    ],
    ["null", null],
  ];

  it.each(notMirrored)("RateChip renders nothing: %s", (_, price) => {
    const { container } = render(() => <RateChip price={price as MirroredPrice} />);
    expect(container.innerHTML).toBe("");
    expect(isMirroredPrice(price)).toBe(false);
  });

  it.each(notMirrored)("ListedPrice renders nothing: %s", (_, price) => {
    const { container } = render(() => (
      <ListedPrice price={price as MirroredPrice} profileUrl="https://now.ever.co/@x" />
    ));
    expect(container.innerHTML).toBe("");
  });

  it("a mirrored price renders with its unit and read time (tooltip + spoken)", () => {
    const { container } = render(() => <RateChip price={mirrored(29, "operated_agent_hour")} />);
    const el = container.firstElementChild as HTMLElement;
    expect(el.dataset.priceSource).toBe("ever_now");
    expect(el.title).toBe("Price on Ever Now, read 24 Oct 2026, 17:05 UTC");
    expect(squash(spokenText(el))).toBe(
      "$29 per operated agent-hour, on Ever Now, read 24 Oct 2026, 17:05 UTC",
    );
  });

  it("amounts: whole dollars without cents, any positive value (no floor)", () => {
    expect(formatAmount(mirrored(85, "team_hour"))).toBe("$85");
    expect(formatAmount({ ...mirrored(1, "hour"), amountMinor: 2950 })).toBe("$29.50");
    expect(formatAmount({ ...mirrored(1, "hour"), amountMinor: 1 })).toBe("$0.01");
  });
});

describe("ListedPrice — the read-only mirror of an Ever Now listing", () => {
  it("is labelled on Ever Now, links the profile, shows the read time, and has no checkout lines", () => {
    const { container } = render(() => (
      <ListedPrice
        price={mirrored(85, "team_hour")}
        billingMode="team_rate"
        blockDiscounts={[{ minHours: 40, percentOff: 10 }]}
        profileUrl="https://now.ever.co/@jigsaw-squad"
      />
    ));
    const text = squash(container.textContent ?? "");
    expect(text).toContain("Price on Ever Now");
    expect(text).toContain("$85 per team-hour");
    expect(text).toContain("Billed as a team");
    expect(text).toContain("10 % off from 40 h");
    expect(container.querySelector("time")?.getAttribute("datetime")).toBe("2026-10-24T17:05:00.000Z");
    expect(container.querySelector("a")?.getAttribute("href")).toBe("https://now.ever.co/@jigsaw-squad");
    expect(text).not.toMatch(/subtotal|total|fee|tax|checkout|pay now/i);
  });
});

describe("HoursMeter and HoursBalance", () => {
  it("meter: role, range and value text", () => {
    const { getByRole } = render(() => <HoursMeter used={246} total={600} />);
    const meter = getByRole("meter");
    expect(meter.getAttribute("aria-valuenow")).toBe("246");
    expect(meter.getAttribute("aria-valuemax")).toBe("600");
    expect(meter.getAttribute("aria-valuetext")).toBe("4 h 06 min of 10 h 00 min used");
  });

  it("with an Ever Now profile: 'Buy more hours on Ever Now' is a plain external link", () => {
    const { container } = render(() => (
      <HoursBalance used={300} bought={600} profileUrl="https://now.ever.co/@eider-dune" />
    ));
    const link = [...container.querySelectorAll("a")].find((a) =>
      a.textContent?.includes("Buy more hours on Ever Now"),
    );
    expect(link?.getAttribute("href")).toBe("https://now.ever.co/@eider-dune");
    expect(link?.getAttribute("rel")).toBe("noopener noreferrer");
    expect(container.querySelector("form, button")).toBeNull();
    expect(squash(container.textContent ?? "")).toContain("5 h 00 min of 10 h 00 min bought on Ever Now");
  });

  it("a direct engagement (no Ever Now profile) shows hours only, no button", () => {
    const { container } = render(() => <HoursBalance used={300} bought={600} />);
    expect(container.querySelector("a, button")).toBeNull();
    expect(container.textContent).not.toMatch(/Ever Now/);
  });

  it("warns under 20 % left", () => {
    const { container } = render(() => <HoursBalance used={540} bought={600} />);
    expect(container.querySelector("[role='status']")?.textContent).toBe(
      "Less than 20 % of the hours are left.",
    );
  });
});
