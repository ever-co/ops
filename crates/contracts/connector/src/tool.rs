// SPDX-License-Identifier: Apache-2.0
//! The buyer's tools the gateway speaks to (connector-gateway-spec §0: the column `provider` of the spec means a
//! **tool provider**; here it is `Tool`, so it is never confused with a provider (agency)).

use serde::{Deserialize, Serialize};

/// A tool provider.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Tool {
    /// Slack (the shared "Ever Agents" app).
    Slack,
    /// Telegram (one bot per agent profile).
    Telegram,
    /// Discord (one application per agent profile).
    Discord,
    /// GitHub (one GitHub App per agent profile).
    Github,
    /// Linear (one OAuth app per agent profile).
    Linear,
    /// Plane (a member + API token).
    Plane,
    /// E-mail (Postmark).
    Email,
    /// Ever Works (the marketplace bridge).
    Everworks,
}

/// What kind of conversation a tool holds (`Event.channel_kind`, §4.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChannelKind {
    /// Chat (Slack, Telegram, Discord).
    Chat,
    /// Trackers (Linear, Plane, Ever Works).
    Tracker,
    /// Code (GitHub).
    Code,
    /// E-mail.
    Email,
    /// The gateway itself.
    System,
}

impl ChannelKind {
    /// The kind's name (a metric label).
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Chat => "chat",
            Self::Tracker => "tracker",
            Self::Code => "code",
            Self::Email => "email",
            Self::System => "system",
        }
    }
}

impl Tool {
    /// Every tool.
    pub const ALL: [Self; 8] = [
        Self::Slack,
        Self::Telegram,
        Self::Discord,
        Self::Github,
        Self::Linear,
        Self::Plane,
        Self::Email,
        Self::Everworks,
    ];

    /// The tool's name (the `{tool}` of `/v1/webhooks/{tool}/…`, `connections.kind`).
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Slack => "slack",
            Self::Telegram => "telegram",
            Self::Discord => "discord",
            Self::Github => "github",
            Self::Linear => "linear",
            Self::Plane => "plane",
            Self::Email => "email",
            Self::Everworks => "everworks",
        }
    }

    /// The tool of a name.
    #[must_use]
    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|t| t.as_str() == name)
    }

    /// Its conversation kind.
    #[must_use]
    pub const fn channel_kind(self) -> ChannelKind {
        match self {
            Self::Slack | Self::Telegram | Self::Discord => ChannelKind::Chat,
            Self::Github => ChannelKind::Code,
            Self::Linear | Self::Plane | Self::Everworks => ChannelKind::Tracker,
            Self::Email => ChannelKind::Email,
        }
    }

    /// The feature switch of the tool (`EVER_OPS_GW_<TOOL>_ENABLED`, deployment-spec §2.3).
    #[must_use]
    pub fn flag_variable(self) -> String {
        format!("EVER_OPS_GW_{}_ENABLED", self.as_str().to_ascii_uppercase())
    }
}

impl std::fmt::Display for Tool {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_round_trip() {
        for t in Tool::ALL {
            assert_eq!(Tool::parse(t.as_str()), Some(t));
            assert_eq!(
                serde_json::to_value(t).ok(),
                Some(serde_json::Value::from(t.as_str()))
            );
        }
        assert_eq!(Tool::parse("jira"), None);
        assert_eq!(Tool::Linear.flag_variable(), "EVER_OPS_GW_LINEAR_ENABLED");
        assert_eq!(Tool::Github.channel_kind(), ChannelKind::Code);
    }
}
