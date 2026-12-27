// SPDX-License-Identifier: Apache-2.0
// Known-bad control for tools/check-no-skips.mjs: the other extensions count too.
xdescribe("x-prefixed in JSX", () => <div />); // expect: js-x-prefix
