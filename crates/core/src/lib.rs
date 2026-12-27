// SPDX-License-Identifier: Apache-2.0
//! Ever Ops core (tier T0): the types every other crate shares and nothing else.
//!
//! No database driver, no HTTP, no I/O beyond reading environment variables at boot.

pub mod disclosure;
pub mod env;
pub mod ids;
pub mod metrics;
pub mod money;
pub mod principal;
pub mod roles;

/// The commit this binary was built from (`EVER_OPS_BUILD_SHA` at compile time), or `dev`.
///
/// Boot smokes compare it with the expected sha (`/healthz/version`, `ever-ops-server --version`).
pub const BUILD_SHA: &str = match option_env!("EVER_OPS_BUILD_SHA") {
    Some(sha) => sha,
    None => "dev",
};

/// The package version of the Ever Ops workspace.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
