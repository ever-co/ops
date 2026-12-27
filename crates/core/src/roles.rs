// SPDX-License-Identifier: Apache-2.0
//! The roles of the one `ever-ops-server` binary (`--roles api,worker,gateway,instance,hooks`) and the
//! deployment mode (`EVER_OPS_MODE`).

use std::fmt;
use std::str::FromStr;

use serde::Serialize;

/// One role of the `ever-ops-server` binary.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    /// Public, client, provider and staff API routers (`ops-app.ever.co/v1/*` behind the web proxy).
    Api,
    /// Background jobs.
    Worker,
    /// The connector gateway.
    Gateway,
    /// The instance link on `ops-instance.ever.co` (Ever One mesh only, mTLS).
    Instance,
    /// Inbound webhooks on `ops-hooks.ever.co`.
    Hooks,
}

impl Role {
    /// Every role, in the canonical order (the default `--roles`).
    pub const ALL: [Self; 5] = [
        Self::Api,
        Self::Worker,
        Self::Gateway,
        Self::Instance,
        Self::Hooks,
    ];

    /// The role's name as written in `--roles`.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Api => "api",
            Self::Worker => "worker",
            Self::Gateway => "gateway",
            Self::Instance => "instance",
            Self::Hooks => "hooks",
        }
    }
}

impl fmt::Display for Role {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for Role {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim() {
            "api" => Ok(Self::Api),
            "worker" => Ok(Self::Worker),
            "gateway" => Ok(Self::Gateway),
            "instance" => Ok(Self::Instance),
            "hooks" => Ok(Self::Hooks),
            other => Err(format!(
                "unknown role `{other}` (expected api, worker, gateway, instance, hooks)"
            )),
        }
    }
}

/// Parses a comma-separated role list; an empty list means every role.
pub fn parse_roles(list: &str) -> Result<Vec<Role>, String> {
    let mut roles = Vec::new();
    for part in list.split(',').map(str::trim).filter(|p| !p.is_empty()) {
        let role: Role = part.parse()?;
        if !roles.contains(&role) {
            roles.push(role);
        }
    }
    if roles.is_empty() {
        roles.extend(Role::ALL);
    }
    roles.sort();
    Ok(roles)
}

/// Hosted by Ever or self-hosted by an agency.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    /// `ops-app.ever.co` and its dev / stage environments.
    Hosted,
    /// Any agency's own instance (`docker compose -f deploy/selfhost/compose.yaml up`).
    Selfhost,
}

impl FromStr for Mode {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim() {
            "hosted" => Ok(Self::Hosted),
            "selfhost" => Ok(Self::Selfhost),
            other => Err(format!(
                "unknown mode `{other}` (expected hosted or selfhost)"
            )),
        }
    }
}

impl fmt::Display for Mode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Hosted => "hosted",
            Self::Selfhost => "selfhost",
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roles_parse_dedupe_and_default() {
        assert_eq!(parse_roles(""), Ok(Role::ALL.to_vec()));
        assert_eq!(
            parse_roles("hooks, api,api"),
            Ok(vec![Role::Api, Role::Hooks])
        );
        assert!(parse_roles("api,checkout").is_err());
    }

    #[test]
    fn mode_parses() {
        assert_eq!("selfhost".parse::<Mode>(), Ok(Mode::Selfhost));
        assert!("prod".parse::<Mode>().is_err());
    }
}
