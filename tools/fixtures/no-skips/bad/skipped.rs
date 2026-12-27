// SPDX-License-Identifier: Apache-2.0
// Known-bad control for tools/check-no-skips.mjs: every marked line MUST be reported with its rule.
#[test]
#[ignore] // expect: rust-ignore
fn skipped() {}

#[test]
#[cfg_attr(not(feature = "slow"), ignore)] // expect: rust-ignore
fn skipped_unless_slow() {}
