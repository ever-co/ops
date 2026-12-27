// SPDX-License-Identifier: Apache-2.0
//! Connector contract (connector-gateway-spec §2.2, §4, §5): the buyer's tools (Slack, Telegram, Discord, Linear,
//! Plane, GitHub, e-mail) behind one seam.
//!
//! - [`tool`]: the tools and their conversation kinds;
//! - [`event`]: the canonical inbound `Event` a plugin normalises a delivery into;
//! - [`action`]: the canonical outbound operations, and the one map from an operation on a target to its
//!   agent-repo-spec §3.5 action kind (the closed vocabulary the policy gate, approvals and the audit use);
//! - [`plugin`]: the `ConnectorPlugin` trait — verify over the raw bytes, normalise, execute — and the registry of the
//!   enabled plugins.

pub mod action;
pub mod event;
pub mod plugin;
pub mod tool;
