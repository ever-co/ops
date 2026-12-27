// SPDX-License-Identifier: Apache-2.0
// The gallery's server (dev and CI only — never deployed): the same @ever-ops/serve the apps use, so the
// gallery is checked through the production CSS-inlining path. The gallery calls no API.
import { startServer } from "@ever-ops/serve";

process.env.EVER_OPS_API_URL ||= "http://127.0.0.1:9";
await startServer({ appDir: import.meta.dirname, kind: "web", service: "ever-ui-gallery" });
