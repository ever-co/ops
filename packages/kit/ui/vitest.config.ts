// SPDX-License-Identifier: Apache-2.0
import solid from "vite-plugin-solid";
import { defineConfig } from "vitest/config";

// Two projects (testing-strategy §2.3 "Apps U" and "Apps S"):
//   dom — behaviour, keyboard and a11y attributes in happy-dom (Solid compiled for the browser);
//   ssr — server-rendered HTML snapshots of the key views (Solid compiled for the server).
export default defineConfig({
  test: {
    projects: [
      {
        plugins: [solid({ hot: false })],
        resolve: { conditions: ["development", "browser"] },
        test: {
          name: "dom",
          environment: "happy-dom",
          include: ["src/**/*.test.tsx", "src/**/*.test.ts"],
          exclude: ["src/**/*.ssr.test.tsx"],
          setupFiles: ["src/test/setup.ts"],
          server: { deps: { inline: [/solid-js/, /@kobalte/, /@solidjs/] } },
        },
      },
      {
        plugins: [solid({ hot: false, ssr: true, solid: { generate: "ssr", hydratable: false } })],
        resolve: { conditions: ["node"] },
        test: {
          name: "ssr",
          environment: "node",
          include: ["src/**/*.ssr.test.tsx"],
          server: { deps: { inline: [/solid-js/, /@kobalte/] } },
        },
      },
    ],
  },
});
