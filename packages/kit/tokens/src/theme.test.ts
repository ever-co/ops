// SPDX-License-Identifier: Apache-2.0
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { describe, expect, it } from "vitest";
import { TOKEN_NAMES } from "./index.ts";
import { applyTheme, otherTheme, PRE_PAINT_SCRIPT, resolveTheme, themeFromCookieHeader } from "./theme.ts";

const here = import.meta.dirname;
const css = readFileSync(join(here, "tokens.css"), "utf8");
const tailwind = readFileSync(join(here, "tailwind.css"), "utf8");

describe("theme: dark by default, the OS is never consulted", () => {
  it("an absent, empty or unknown choice is dark", () => {
    for (const stored of [null, undefined, "", "auto", "system", "DARK", "Light"]) {
      expect(resolveTheme(stored)).toBe("dark");
    }
    expect(resolveTheme("dark")).toBe("dark");
  });

  it("light only by the explicit choice", () => {
    expect(resolveTheme("light")).toBe("light");
    expect(themeFromCookieHeader("a=1; ops_theme=light; b=2")).toBe("light");
    expect(themeFromCookieHeader("a=1")).toBe("dark");
    expect(themeFromCookieHeader(undefined)).toBe("dark");
    expect(themeFromCookieHeader("ops_theme=%E0%A4%A")).toBe("dark");
  });

  it("nothing reads prefers-color-scheme (no media query, no matchMedia)", () => {
    const ts = readFileSync(join(here, "theme.ts"), "utf8");
    expect(css).not.toMatch(/@media\s*\(\s*prefers-color-scheme/);
    expect(ts).not.toMatch(/matchMedia\s*\(/);
    expect(PRE_PAINT_SCRIPT).not.toMatch(/matchMedia|prefers-color-scheme/);
    expect(css).toMatch(/:root,\s*:root\[data-theme="dark"\]\s*\{\s*color-scheme:\s*dark;/);
  });

  it("the toggle flips between the two themes", () => {
    expect(otherTheme("dark")).toBe("light");
    expect(otherTheme("light")).toBe("dark");
  });

  it("applyTheme pins <html data-theme> and mirrors to storage; a throwing storage is ignored", () => {
    const attrs: Record<string, string> = {};
    const stored: Record<string, string> = {};
    const doc = {
      documentElement: {
        setAttribute: (k: string, v: string) => {
          attrs[k] = v;
        },
      },
    };
    applyTheme("light", doc, () => ({
      setItem: (k, v) => {
        stored[k] = v;
      },
    }));
    expect(attrs["data-theme"]).toBe("light");
    expect(stored.ops_theme).toBe("light");
    expect(() =>
      applyTheme("dark", doc, () => {
        throw new Error("SecurityError: private mode");
      }),
    ).not.toThrow();
    expect(attrs["data-theme"]).toBe("dark");
  });
});

describe("token contract (ui-kit-spec §2)", () => {
  it.each(TOKEN_NAMES)("%s is declared in tokens.css", (token) => {
    expect(css).toMatch(new RegExp(`\\s${token}:`));
  });

  it("no raw hex colour in the Tailwind mapping (tokens only)", () => {
    expect(tailwind).not.toMatch(/#[0-9a-f]{3,8}\b/i);
  });

  it("system font stacks only", () => {
    expect(css).toMatch(/--font-sans:\s*system-ui/);
    expect(css).not.toMatch(/url\(/); // font files and @-rules: tools/check-no-webfonts.mjs
  });
});

// WCAG contrast of the light-dark() pairs, checked in BOTH themes.
function luminance(hex: string): number {
  const n = Number.parseInt(hex.slice(1), 16);
  const channel = (v: number) => {
    const s = v / 255;
    return s <= 0.03928 ? s / 12.92 : ((s + 0.055) / 1.055) ** 2.4;
  };
  return 0.2126 * channel((n >> 16) & 255) + 0.7152 * channel((n >> 8) & 255) + 0.0722 * channel(n & 255);
}
function contrast(a: string, b: string): number {
  const [hi, lo] = [luminance(a), luminance(b)].sort((x, y) => y - x) as [number, number];
  return (hi + 0.05) / (lo + 0.05);
}
function pair(token: string): [string, string] {
  const m = css.match(new RegExp(`${token}:\\s*light-dark\\((#[0-9a-f]{6}),\\s*(#[0-9a-f]{6})\\)`));
  if (!m) throw new Error(`${token} is not a light-dark() hex pair`);
  return [m[1] as string, m[2] as string];
}

describe("token contrast in both themes", () => {
  const grounds = ["--bg", "--surface", "--surface-2"].map(pair);
  // Text tokens: body ≥ 7:1 (AAA); everything rendered as text (labels, badges, states) ≥ 4.5:1.
  // The Ever Ops kind / badge / state / gate tokens are text colours in badges and chips.
  it.each([
    ["--fg", 7],
    ["--muted", 4.5],
    ["--faint", 4.5],
    ["--link", 4.5],
    ["--danger-fg", 4.5],
    ["--warn-fg", 4.5],
    ["--ok", 4.5],
    ["--brand", 4.5],
    ["--kind-human", 4.5],
    ["--kind-agent", 4.5],
    ["--kind-team", 4.5],
    ["--badge-operated", 4.5],
    ["--badge-automated", 4.5],
    ["--state-working", 4.5],
    ["--state-waiting", 4.5],
    ["--state-paused", 4.5],
    ["--state-failed", 4.5],
    ["--gate-buyer", 4.5],
    ["--gate-provider", 4.5],
    ["--gate-none", 4.5],
    // Non-text (WCAG 1.4.11): control boundaries ≥ 3:1.
    ["--line-control", 3],
    ["--line-control-hover", 3],
  ])("%s on --bg, --surface and --surface-2 ≥ %s:1", (token, min) => {
    const [light, dark] = pair(token);
    for (const [groundLight, groundDark] of grounds) {
      expect(contrast(light, groundLight)).toBeGreaterThanOrEqual(min);
      expect(contrast(dark, groundDark)).toBeGreaterThanOrEqual(min);
    }
  });

  it.each([
    ["--warn-fg", "--warn-bg", 4.5],
    ["--danger-fg", "--danger-bg", 4.5],
    ["--accent-ink", "--accent", 7],
    ["--signal-ink", "--signal", 4.5],
    ["--signal-ink", "--badge-operated", 4.5],
    ["--fg", "--brand-hl", 7],
  ])("%s on %s ≥ %s:1", (fg, bg, min) => {
    const [fl, fd] = pair(fg);
    const [bl, bd] = pair(bg);
    expect(contrast(fl, bl)).toBeGreaterThanOrEqual(min);
    expect(contrast(fd, bd)).toBeGreaterThanOrEqual(min);
  });
});
