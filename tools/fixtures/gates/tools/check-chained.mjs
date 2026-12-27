// SPDX-License-Identifier: Apache-2.0
// Known-bad control: has a control, but CI passes the flag to the next command after &&.
if (process.argv.includes("--self-test")) {}
