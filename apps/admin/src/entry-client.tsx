// SPDX-License-Identifier: Apache-2.0
// @refresh reload
import { mount, StartClient } from "@solidjs/start/client";

const root = document.getElementById("app");
if (root) mount(() => <StartClient />, root);

// GlitchTip: the browser SDK talks only to this origin's /_errors tunnel, and only when a
// DSN is configured (optional for self-hosters). Loaded lazily so pages without a DSN pay nothing.
const dsn = document.querySelector('meta[name="ops-glitchtip-dsn"]')?.getAttribute("content");
if (dsn) {
  const release = document.querySelector('meta[name="ops-build"]')?.getAttribute("content") ?? "dev";
  void import("@sentry/browser").then((Sentry) => {
    Sentry.init({ dsn, tunnel: "/_errors", release });
  });
}
