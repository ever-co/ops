// SPDX-License-Identifier: Apache-2.0
// Known-bad control for tools/check-no-skips.mjs: the other extensions count too.
const { it } = require("node:test");
it.only("focused in CommonJS", () => {}); // expect: js-only
