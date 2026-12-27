// SPDX-License-Identifier: Apache-2.0
//! The texts the gateway itself posts in buyers' tools (connector-gateway-spec §7.5, §6.6, §6.7): instant acks, the
//! disclosure intro (EU AI Act Art. 50 — once per conversation, never optional) and the PR / e-mail footers.
//!
//! Templates live in `templates/<locale>.toml` (`en` only). Rendering substitutes **only** the allow-listed
//! variables, whose values come from Ever Ops's own records (agent, provider, operator, org, team names; portal and Ever
//! Now URLs; the scheduled start) — never any text from an event, so a buyer's message can never inject into what the
//! gateway posts. An unknown placeholder or a missing value is an error, not an empty string.

use std::collections::BTreeMap;
use std::sync::OnceLock;

/// The variables a template may use (§7.5).
pub const VARIABLES: [&str; 9] = [
    "agent_first_name",
    "agent_full_name",
    "operator_name",
    "org_name",
    "portal_url",
    "provider_name",
    "team_name",
    "profile_url",
    "start_at",
];

const EN: &str = include_str!("../templates/en.toml");

fn table() -> &'static BTreeMap<String, String> {
    static T: OnceLock<BTreeMap<String, String>> = OnceLock::new();
    T.get_or_init(|| {
        let mut out = BTreeMap::new();
        if let Ok(root) = toml::from_str::<toml::Table>(EN) {
            for (section, v) in root {
                if let toml::Value::Table(entries) = v {
                    for (name, text) in entries {
                        if let toml::Value::String(s) = text {
                            out.insert(format!("{section}.{name}"), s);
                        }
                    }
                }
            }
        }
        out
    })
}

/// Why a template cannot be rendered.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum TemplateError {
    /// No such template.
    #[error("no template `{0}`")]
    Unknown(String),
    /// A placeholder outside the allow-list.
    #[error("template `{0}` uses `{{{1}}}`, which is not an allowed variable")]
    NotAllowed(String, String),
    /// A value the template needs was not given.
    #[error("template `{0}` needs `{1}`")]
    Missing(String, String),
}

/// The raw text of a template (`ack.start`, `disclose.operated`, …).
#[must_use]
pub fn text(id: &str) -> Option<&'static str> {
    table().get(id).map(String::as_str)
}

/// Every template id.
#[must_use]
pub fn ids() -> Vec<&'static str> {
    table().keys().map(String::as_str).collect()
}

/// Renders a template with `vars` (allow-listed names only).
///
/// # Errors
/// An unknown template, a placeholder outside the allow-list, or a value missing.
pub fn render(id: &str, vars: &BTreeMap<&str, String>) -> Result<String, TemplateError> {
    let raw = text(id).ok_or_else(|| TemplateError::Unknown(id.to_owned()))?;
    let mut out = String::with_capacity(raw.len() + 32);
    let mut rest = raw;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        let Some(close) = after.find('}') else {
            out.push_str(&rest[open..]);
            rest = "";
            break;
        };
        let name = &after[..close];
        if !VARIABLES.contains(&name) {
            return Err(TemplateError::NotAllowed(id.to_owned(), name.to_owned()));
        }
        let value = vars
            .get(name)
            .filter(|v| !v.trim().is_empty())
            .ok_or_else(|| TemplateError::Missing(id.to_owned(), name.to_owned()))?;
        out.push_str(value);
        rest = &after[close + 1..];
    }
    out.push_str(rest);
    Ok(out)
}

/// The disclosure template of an agent (§7.5): operated or automated (by gate mode), alone or in a team.
#[must_use]
pub fn disclosure_id(managed: bool, team: bool, gate_mode: &str) -> String {
    match (managed, team) {
        (true, false) => "disclose.operated".to_owned(),
        (true, true) => "disclose.operated_team".to_owned(),
        (false, team) => {
            let mode = match gate_mode {
                "provider_decides" | "no_gate" => gate_mode,
                _ => "buyer_approves",
            };
            format!(
                "disclose.automated_{}{mode}",
                if team { "team_" } else { "" }
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all_vars() -> BTreeMap<&'static str, String> {
        VARIABLES
            .iter()
            .map(|v| {
                (
                    *v,
                    match *v {
                        "portal_url" => "https://ops-app.ever.co/approvals".to_owned(),
                        "profile_url" => "https://now.ever.co/@jolt-crane".to_owned(),
                        _ => format!("<{v}>"),
                    },
                )
            })
            .collect()
    }

    #[test]
    fn every_template_renders_with_the_allow_list_only() {
        assert!(ids().len() >= 25, "{:?}", ids());
        for id in ids() {
            let out = render(id, &all_vars()).unwrap_or_else(|e| panic!("{e}"));
            assert!(!out.contains('{') && !out.contains('}'), "{id}: {out}");
        }
        let mut v = all_vars();
        v.remove("operator_name");
        assert_eq!(
            render("disclose.operated", &v),
            Err(TemplateError::Missing(
                "disclose.operated".to_owned(),
                "operator_name".to_owned()
            ))
        );
        assert!(matches!(
            render("ack.nope", &v),
            Err(TemplateError::Unknown(_))
        ));
    }

    #[test]
    fn buyer_facing_strings_say_via_ever_never_the_product_letter() {
        // T15: every disclosure and footer names the platform "via Ever", none says "Ever Ops"
        for id in ids() {
            let out = render(id, &all_vars()).unwrap_or_default();
            assert!(!out.contains("Ever Ops"), "{id}: {out}");
            if id.starts_with("disclose.") && id != "disclose.no_gate_deploys"
                || id.starts_with("footer.") && id != "footer.pr_team"
            {
                assert!(out.contains("via Ever"), "{id}: {out}");
            }
        }
        // the operated disclosure is the canonical one of crates/core (tools/check-disclosure.mjs)
        let canonical = text("disclose.operated")
            .unwrap_or_default()
            .replace("{agent_full_name}", "{agent}")
            .replace("{provider_name}", "{provider}")
            .replace("{operator_name}", "{operator}");
        assert_eq!(canonical, ever_ops_core::disclosure::DISCLOSURE_TEMPLATE);
    }

    #[test]
    fn hours_exhausted_links_ever_now_never_a_payment_page_of_ours() {
        let out = render("ack.hours_exhausted_ever_now", &all_vars()).unwrap_or_default();
        assert!(out.contains("https://now.ever.co/@jolt-crane") && out.contains("Ever Now"));
        for id in ids() {
            let raw = text(id).unwrap_or_default();
            assert!(
                !raw.contains("ops-app.ever.co/") && !raw.contains("checkout"),
                "{id}"
            );
        }
        let direct = render("ack.hours_exhausted_direct", &all_vars()).unwrap_or_default();
        assert!(!direct.contains("now.ever.co"));
    }

    #[test]
    fn the_disclosure_follows_agent_team_and_mode() {
        assert_eq!(disclosure_id(true, false, "no_gate"), "disclose.operated");
        assert_eq!(
            disclosure_id(true, true, "no_gate"),
            "disclose.operated_team"
        );
        assert_eq!(
            disclosure_id(false, false, "provider_decides"),
            "disclose.automated_provider_decides"
        );
        assert_eq!(
            disclosure_id(false, true, "weird"),
            "disclose.automated_team_buyer_approves"
        );
        for managed in [true, false] {
            for team in [true, false] {
                for mode in ["buyer_approves", "provider_decides", "no_gate"] {
                    assert!(text(&disclosure_id(managed, team, mode)).is_some());
                }
            }
        }
    }
}
