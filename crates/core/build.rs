// SPDX-License-Identifier: Apache-2.0
//! Re-run when the build sha changes, so `BUILD_SHA` never reports a stale commit.
fn main() {
    println!("cargo:rerun-if-env-changed=EVER_OPS_BUILD_SHA");
}
