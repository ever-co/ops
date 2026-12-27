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
    // an activation link (`/activate/ops_act_…`) is a credential: no event carries one — not in its URL, not in
    // a breadcrumb, not in a message
    const scrub = <T,>(event: T): T =>
      JSON.parse(JSON.stringify(event).replace(/ops_act_[\w-]+/g, "ops_act_redacted")) as T;
    Sentry.init({
      dsn,
      tunnel: "/_errors",
      release,
      beforeSend: (event) => scrub(event),
      beforeBreadcrumb: (crumb) => scrub(crumb),
    });
  });
}
