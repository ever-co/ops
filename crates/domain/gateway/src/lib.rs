// SPDX-License-Identifier: Apache-2.0
//! The connector gateway's domain (connector-gateway-spec): everything between a buyer's tool and an agent
//! instance that is not HTTP.
//!
//! - [`policy`]: the policy gate — one pure function over agent-repo-spec §3.5 kinds (gate modes, waivers, class C,
//!   hard blocks);
//! - [`redact`]: the secret patterns (inbound redacted, outbound blocked);
//! - [`templates`]: the instant acks, the disclosure intro ("via Ever") and the footers the gateway posts;
//! - [`secrets`]: connector credentials sealed under the connectors key;
//! - [`apps`]: the tool apps (`provider_apps`) staff register;
//! - [`connections`]: a customer's connections (OAuth connect) and the routes that bind them to instances;
//! - [`ingress`]: a delivery verified, sealed raw for 72 h, normalised, redacted and stored once.

pub mod apps;
pub mod connections;
pub mod ingress;
pub mod policy;
pub mod redact;
pub mod secrets;
pub mod templates;
