// SPDX-License-Identifier: Apache-2.0
/**
 * Theme resolution: dark is the default; an absent or unknown choice is dark and the
 * OS setting (`prefers-color-scheme`) is never consulted. Light only by the explicit toggle.
 *
 * Where the choice lives (ui-kit-spec §1 "stored per user server-side and mirrored in localStorage"):
 *   1. the `ops_theme` cookie, set by the app server's `POST /theme` and read during SSR, so the
 *      first paint is already right (`themeFromCookieHeader`);
 *   2. the user row, through `PATCH /v1/me {theme}` (api-spec §5.1) — the app server forwards the
 *      choice for a signed-in person and copies `user.theme` back into the cookie at sign-in, so
 *      the choice follows the person to another device. Until the API serves that field the
 *      forward is a no-op (seam documented in docs/ui-kit/README.md);
 *   3. a localStorage mirror, re-applied by the pre-paint script, guarded for private mode.
 */
export type Theme = "dark" | "light";

/** Cookie and localStorage key of the explicit choice. */
export const THEME_KEY = "ops_theme";

/** The app-server endpoint that records the explicit choice (form POST: `theme`, `back`). */
export const THEME_ENDPOINT = "/theme";

/** Absent, empty or unknown → dark. Only the literal "light" selects light. */
export function resolveTheme(stored: string | null | undefined): Theme {
  return stored === "light" ? "light" : "dark";
}

/** The other theme (what the toggle switches to). */
export function otherTheme(theme: Theme): Theme {
  return theme === "light" ? "dark" : "light";
}

/** Reads the theme from a `Cookie` header value. */
export function themeFromCookieHeader(cookieHeader: string | null | undefined): Theme {
  const match = (cookieHeader ?? "").match(/(?:^|;\s*)ops_theme=([^;]*)/);
  let value: string | null = null;
  if (match) {
    try {
      value = decodeURIComponent(match[1] ?? "");
    } catch {
      value = null;
    }
  }
  return resolveTheme(value);
}

/** The inline pre-paint script (runs before first paint; never reads the OS preference). */
export const PRE_PAINT_SCRIPT =
  '(function(){try{var t=localStorage.getItem("ops_theme");' +
  'if(t==="light"||t==="dark"){document.documentElement.setAttribute("data-theme",t)}}catch(e){}})();';

interface ThemeTarget {
  documentElement: { setAttribute(name: string, value: string): void };
}
interface ThemeStorage {
  setItem(key: string, value: string): void;
}

/**
 * Applies an explicit choice in the browser: pins `<html data-theme>` and writes the localStorage
 * mirror. Storage failures (private mode, blocked site data) are ignored — the cookie and the user
 * row remain the record.
 */
export function applyTheme(theme: Theme, doc?: ThemeTarget, storage?: () => ThemeStorage | undefined): void {
  const target = doc ?? (globalThis as { document?: ThemeTarget }).document;
  target?.documentElement.setAttribute("data-theme", theme);
  try {
    const store = storage ? storage() : (globalThis as { localStorage?: ThemeStorage }).localStorage;
    store?.setItem(THEME_KEY, theme);
  } catch {
    // private mode: the mirror is a convenience only
  }
}
