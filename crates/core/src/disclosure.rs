// SPDX-License-Identifier: Apache-2.0
//! The disclosure an agent shows inside a buyer's tools.
//!
//! Inside buyers' tools the platform is named **"via Ever"** only — never with the product
//! letter. `tools/check-disclosure.mjs` fails the build if a buyer-facing string says otherwise.

/// The one disclosure template. Placeholders: `{agent}`, `{provider}`, `{operator}`.
pub const DISCLOSURE_TEMPLATE: &str =
    "Hi, I'm {agent}, an AI agent operated by {provider} via Ever. {operator} supervises my work.";

/// The shared app identity shown in a buyer's tool, e.g. `Jolt Crane · Ever`.
#[must_use]
pub fn shared_app_identity(agent: &str) -> String {
    format!("{agent} · Ever")
}

/// Renders the disclosure for one agent.
#[must_use]
pub fn render(agent: &str, provider: &str, operator: &str) -> String {
    DISCLOSURE_TEMPLATE
        .replace("{agent}", agent)
        .replace("{provider}", provider)
        .replace("{operator}", operator)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disclosure_names_ever_only() {
        let text = render("Jolt Crane", "Sample Agency", "Rhea S.");
        assert!(text.contains("via Ever."));
        assert!(!text.contains("Ever Ops"));
        assert_eq!(shared_app_identity("Jolt Crane"), "Jolt Crane · Ever");
    }
}
