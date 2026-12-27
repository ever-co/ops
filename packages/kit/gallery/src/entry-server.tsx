// SPDX-License-Identifier: Apache-2.0
// @refresh reload
import { PRE_PAINT_SCRIPT, resolveTheme, themeFromCookieHeader } from "@ever-ops/tokens";
import { createHandler, StartServer } from "@solidjs/start/server";
import { getRequestEvent } from "solid-js/web";

/**
 * The gallery renders dark unless asked otherwise: `?theme=light` pins a theme for
 * screenshots and the a11y run; otherwise the `ops_theme` cookie decides, exactly as in the apps.
 */
export default createHandler(() => (
  <StartServer
    document={({ assets, children, scripts }) => {
      const request = getRequestEvent()?.request;
      const pinned = request ? new URL(request.url).searchParams.get("theme") : null;
      const theme = pinned ? resolveTheme(pinned) : themeFromCookieHeader(request?.headers.get("cookie"));
      return (
        <html lang="en" data-theme={theme}>
          <head>
            <meta charset="utf-8" />
            <meta name="viewport" content="width=device-width, initial-scale=1" />
            <meta name="robots" content="noindex, nofollow" />
            {pinned ? null : <script innerHTML={PRE_PAINT_SCRIPT} />}
            {assets}
          </head>
          <body>
            <div id="app">{children}</div>
            {scripts}
          </body>
        </html>
      );
    }}
  />
));
