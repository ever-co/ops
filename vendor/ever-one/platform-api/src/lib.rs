//! `ever-one-platform-api` — the Ever platform API contract (spec 014; owner ruling Q-CP4).
//!
//! Ever One serves its engine to **callers** — Ever Ops first, later Ever Apps hosting and Ever Zero
//! agents — through general, versioned, tenant-aware APIs on an internal mTLS listener:
//!
//! | API | Defined in | Paths |
//! |---|---|---|
//! | Provisioner API v1 | [`provisioner`] (provisioning spec §2A.3) | `/v1/…` |
//! | Inference control API v1 | [`inference`] (inference-gateway spec §3.2) | `/control/v1/…` |
//! | Runtime API v1 (`instance-proto`) | the `ever-one-instance-proto` crate (IA §0A) | `/v1/instance/…`, served by the controller |
//!
//! This crate is the single source of the first two: the wire types, the one problem set
//! ([`problem`]), caller identity ([`caller`]), the target-policy engine ([`policy`]), and the
//! `OpenAPI` documents ([`openapi`], checked in under `openapi/`). The real service (the
//! `provisioner` and `inference-gateway` plugins), `platform-fake`, the client crate and the
//! conformance suite all build on it, so they cannot drift. The `axum` feature adds the
//! server-side helpers ([`server`]); callers do not need it.
//!
//! Nothing is published to crates.io before the owner's launch decision (spec 001, D19): callers
//! pin a git tag of `ever-co/one` (`platform-api-v1.x`).

// `Problem` (RFC 9457 with its extension members) is the error type of every platform route;
// errors are rare and answered at once, so its size is not worth a box at every call site.
#![allow(
    clippy::result_large_err,
    reason = "Problem is the API's one error body"
)]
#![cfg_attr(
    test,
    allow(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        reason = "assertions in tests are the point; a failed expect IS the test failing"
    )
)]

pub mod caller;
pub mod ids;
pub mod inference;
pub mod openapi;
pub mod policy;
pub mod problem;
pub mod provisioner;
#[cfg(feature = "axum")]
pub mod server;

pub use caller::{CallerIdentity, caller_spiffe_id, parse_caller_spiffe};
pub use problem::{Code, Problem};

/// The Provisioner API's path version.
pub const PROVISIONER_API_VERSION: &str = "v1";
/// The Inference control API's path version.
pub const INFERENCE_API_VERSION: &str = "v1";
