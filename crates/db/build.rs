// SPDX-License-Identifier: Apache-2.0
//! `sqlx::migrate!` embeds `migrations/` at compile time, but on stable Rust cargo does not know the
//! macro read that directory: without this, adding a migration file leaves every already-built
//! artefact with the old set (a test then fails on a column that "does not exist").
fn main() {
    println!("cargo:rerun-if-changed=migrations");
}
