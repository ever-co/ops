// SPDX-License-Identifier: Apache-2.0
// @refresh reload
import { PRE_PAINT_SCRIPT, themeFromCookieHeader } from "@ever-ops/tokens";
import { createHandler, StartServer } from "@solidjs/start/server";
import { getRequestEvent } from "solid-js/web";

export default createHandler(() => (
  <StartServer
    document={({ assets, children, scripts }) => {
      // Dark unless the person chose light: the cookie is read here, so the first paint
      // is already right; the pre-paint script re-applies the localStorage mirror.
      const theme = themeFromCookieHeader(getRequestEvent()?.request.headers.get("cookie"));
      const dsn = process.env.EVER_OPS_GLITCHTIP_ADMIN_DSN;
      return (
        <html lang="en" data-theme={theme}>
          <head>
            <meta charset="utf-8" />
            <meta name="viewport" content="width=device-width, initial-scale=1" />
            <meta name="robots" content="noindex, nofollow" />
            <link rel="icon" href="/favicon.svg" type="image/svg+xml" />
            <meta name="ops-build" content={process.env.EVER_OPS_BUILD_SHA ?? "dev"} />
            {dsn ? <meta name="ops-glitchtip-dsn" content={dsn} /> : null}
            <script innerHTML={PRE_PAINT_SCRIPT} />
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
