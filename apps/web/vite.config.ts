// SPDX-License-Identifier: Apache-2.0
import { solidStart } from "@solidjs/start/config";
import tailwindcss from "@tailwindcss/vite";
import { defineConfig, type Plugin } from "vite";

/**
 * SolidStart's development toolbar ships stylesheets that are side-effect imports of its error
 * boundary; they survive the production build and would count against the 64 KB inline budget
 * for a toolbar nobody in production can open. At build time they resolve to nothing.
 */
const noDevToolbarCss = (): Plugin => ({
  name: "ever-ops:no-dev-toolbar-css",
  apply: "build",
  enforce: "pre",
  load(id) {
    return /@solidjs[\\/]start[\\/]dist[\\/]shared[\\/].+\.css/.test(id) ? "" : null;
  },
});

const API = process.env.EVER_OPS_API_URL ?? "http://127.0.0.1:8080";

export default defineConfig(({ command }) => ({
  plugins: [noDevToolbarCss(), tailwindcss(), solidStart({ devOverlay: command !== "build" })],
  server: {
    headers: { "X-Frame-Options": "DENY", "Content-Security-Policy": "frame-ancestors 'none'" },
    proxy: { "/v1": { target: API, changeOrigin: true }, "/rt": { target: API, changeOrigin: true } },
  },
}));
