// SPDX-License-Identifier: Apache-2.0
// Known-bad control for tools/check-no-skips.mjs: every marked line MUST be reported with its rule.
import { describe, it, test } from "vitest";
describe.only("focused", () => {}); // expect: js-only
it.skip("skipped", () => {}); // expect: js-skip
xit("x-prefixed", () => {}); // expect: js-x-prefix
describe.skip.each([1])("each skipped", () => {}); // expect: js-skip
it.concurrent.only("focused behind a modifier", () => {}); // expect: js-only
test.skipIf(true)("skipped on a condition", () => {}); // expect: js-skip
test.todo("never written"); // expect: js-skip
test.describe.only("Playwright focus", () => {}); // expect: js-only
fetch("http://example.test"); it.only("after a URL", () => {}); // expect: js-only
