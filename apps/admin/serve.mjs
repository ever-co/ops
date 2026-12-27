// SPDX-License-Identifier: Apache-2.0
// ops-admin.ever.co production server (own origin, noindex, origin guard in hosted mode) — see packages/runtime/serve/src/serve.mjs.
import { startServer } from "@ever-ops/serve";

await startServer({ appDir: import.meta.dirname, kind: "admin", service: "ever-ops-admin" });
