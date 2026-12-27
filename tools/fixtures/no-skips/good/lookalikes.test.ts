// SPDX-License-Identifier: Apache-2.0
// Look-alikes for tools/check-no-skips.mjs: nothing here may be reported.
// it.skip("in a line comment") and describe.only( in prose
/* test.only("in a block comment",
   it.skip("across lines") */
const items = { only: () => 1, skip: () => 2 };
items.only();
items.skip();
const url = "http://example.test/it.skip";
process.exit(0);
const testing = { only: true };
console.log(testing.only, "**/*.test.ts");
it("runs", () => {});
describe.each([1])("each runs", () => {});
