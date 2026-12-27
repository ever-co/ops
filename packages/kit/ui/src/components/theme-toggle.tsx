// SPDX-License-Identifier: Apache-2.0
import {
  applyTheme,
  otherTheme,
  resolveTheme,
  THEME_ENDPOINT,
  type Theme,
  themeFromCookieHeader,
} from "@ever-ops/tokens";
import { createSignal, Show } from "solid-js";
import { getRequestEvent, isServer } from "solid-js/web";
import { THEME_TOGGLE } from "../lib/copy.ts";
import { Button } from "./button.tsx";

export interface ThemeToggleProps {
  /** The theme the server renders; default: the request's `ops_theme` cookie (absent = dark). */
  theme?: Theme;
  /** Where the no-JS form returns to (default the current path, else "/"). */
  back?: string;
  /** Button texts (apps pass their message-catalogue strings). */
  labels?: { toLight: string; toDark: string };
  class?: string;
}

/**
 * Switches between the dark default and light. Without JavaScript it is a plain form
 * POST to `/theme` (the app server sets the `ops_theme` cookie and records the choice on the user
 * row). With JavaScript the page flips at once (`<html data-theme>` + the localStorage mirror) and
 * the same POST is sent in the background. The OS preference is never read.
 */
export function ThemeToggle(props: ThemeToggleProps) {
  const initial = (): Theme =>
    isServer
      ? (props.theme ?? themeFromCookieHeader(getRequestEvent()?.request.headers.get("cookie")))
      : resolveTheme(document.documentElement.getAttribute("data-theme"));
  const [theme, setTheme] = createSignal<Theme>(initial());
  const next = () => otherTheme(theme());
  const labels = () => props.labels ?? THEME_TOGGLE;
  const back = () => props.back ?? (isServer ? "/" : `${location.pathname}${location.search}`);

  const onSubmit = (event: SubmitEvent) => {
    event.preventDefault();
    const chosen = next();
    applyTheme(chosen);
    setTheme(chosen);
    const body = new URLSearchParams({ theme: chosen, back: back() });
    void fetch(THEME_ENDPOINT, {
      method: "POST",
      body,
      redirect: "manual",
      credentials: "same-origin",
    }).catch(() => {
      // offline: the localStorage mirror keeps the choice on this device until the next save
    });
  };

  return (
    <form method="post" action={THEME_ENDPOINT} onSubmit={onSubmit} class={props.class} data-theme-toggle>
      <input type="hidden" name="back" value={back()} />
      <Button
        type="submit"
        name="theme"
        value={next()}
        variant="ghost"
        size="sm"
        leadingIcon={
          <Show
            when={next() === "light"}
            fallback={
              <svg aria-hidden="true" viewBox="0 0 24 24" class="size-4 fill-none stroke-current stroke-2">
                <path d="M21 12.8A9 9 0 1 1 11.2 3a7 7 0 0 0 9.8 9.8Z" />
              </svg>
            }
          >
            <svg aria-hidden="true" viewBox="0 0 24 24" class="size-4 fill-none stroke-current stroke-2">
              <circle cx="12" cy="12" r="4" />
              <path d="M12 2v2M12 20v2M4.9 4.9l1.4 1.4M17.7 17.7l1.4 1.4M2 12h2M20 12h2M4.9 19.1l1.4-1.4M17.7 6.3l1.4-1.4" />
            </svg>
          </Show>
        }
      >
        {next() === "light" ? labels().toLight : labels().toDark}
      </Button>
    </form>
  );
}
