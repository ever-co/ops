// SPDX-License-Identifier: Apache-2.0
// ops-app.ever.co production server — see packages/runtime/serve/src/serve.mjs.
import { startServer } from "@ever-ops/serve";

await startServer({ appDir: import.meta.dirname, kind: "web", service: "ever-ops-web" });
