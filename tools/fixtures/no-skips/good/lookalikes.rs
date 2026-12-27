// SPDX-License-Identifier: Apache-2.0
// Look-alikes for tools/check-no-skips.mjs: nothing here may be reported.
// #[ignore] in prose
/* #[ignore] in a block comment */
#[test]
fn ignore_case_is_not_an_attribute() {}
#[cfg_attr(feature = "slow", allow(dead_code))]
fn not_ignored() {}
