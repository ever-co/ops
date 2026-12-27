// SPDX-License-Identifier: Apache-2.0
//! The plugin host (tier T4): which plugins are registered and which feature flags are on.
//!
//! `EVER_OPS_FLAGS` names the flags; an unknown flag fails the boot, and a hosted-only flag
//! (`payouts.stripe_connect`) is refused on a self-hosted instance (architecture §12 P14).

use std::collections::BTreeSet;

use ever_ops_core::env::{ConfigError, Env, Source};
use ever_ops_core::roles::Mode;
use ever_ops_plugin_api::{Flag, KNOWN_FLAGS, Plugin, flag};
use serde::Serialize;

/// The registry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Host {
    mode: Mode,
    flags: BTreeSet<&'static str>,
    plugins: Vec<&'static str>,
}

impl Host {
    /// Reads `EVER_OPS_FLAGS` for `mode`.
    pub fn from_env<S: Source>(env: &Env<S>, mode: Mode) -> Result<Self, ConfigError> {
        let mut flags = BTreeSet::new();
        for name in env.set("EVER_OPS_FLAGS")? {
            let Some(known) = flag(&name) else {
                return Err(ConfigError::Malformed {
                    name: "EVER_OPS_FLAGS".to_owned(),
                    reason: format!(
                        "unknown flag `{name}` (known: {})",
                        KNOWN_FLAGS
                            .iter()
                            .map(|f| f.name)
                            .collect::<Vec<_>>()
                            .join(", ")
                    ),
                });
            };
            if known.hosted_only && mode == Mode::Selfhost {
                return Err(ConfigError::Malformed {
                    name: "EVER_OPS_FLAGS".to_owned(),
                    reason: format!(
                        "`{name}` is hosted-only and cannot be enabled on a self-hosted instance"
                    ),
                });
            }
            flags.insert(known.name);
        }
        Ok(Self {
            mode,
            flags,
            plugins: Vec::new(),
        })
    }

    /// Registers a plugin (it is active only when its flag, if any, is on).
    pub fn register(&mut self, plugin: &dyn Plugin) {
        if plugin.flag().is_none_or(|f| self.enabled(f)) && !self.plugins.contains(&plugin.id()) {
            self.plugins.push(plugin.id());
        }
    }

    /// Whether a flag is on.
    #[must_use]
    pub fn enabled(&self, flag: Flag) -> bool {
        self.flags.contains(flag.name)
    }

    /// The deployment mode.
    #[must_use]
    pub const fn mode(&self) -> Mode {
        self.mode
    }

    /// Every known flag with its state (for `/v1/meta`).
    #[must_use]
    pub fn flag_states(&self) -> Vec<(&'static str, bool)> {
        KNOWN_FLAGS
            .iter()
            .map(|f| (f.name, self.flags.contains(f.name)))
            .collect()
    }

    /// The active plugin ids.
    #[must_use]
    pub fn plugins(&self) -> &[&'static str] {
        &self.plugins
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use ever_ops_plugin_api::{EVER_NOW_SELLER_WORKSPACE, EVERWORKS_DOOR, PAYOUTS_STRIPE_CONNECT};

    use super::*;

    fn env(flags: &str) -> Env<HashMap<String, String>> {
        Env::from_source(HashMap::from([(
            "EVER_OPS_FLAGS".to_owned(),
            flags.to_owned(),
        )]))
    }

    struct Gated;
    impl Plugin for Gated {
        fn id(&self) -> &'static str {
            "gated"
        }
        fn flag(&self) -> Option<Flag> {
            Some(EVERWORKS_DOOR)
        }
    }

    #[test]
    fn flags_and_modes() {
        let hosted = Host::from_env(&env("payouts.stripe_connect"), Mode::Hosted);
        assert!(
            hosted
                .as_ref()
                .is_ok_and(|h| h.enabled(PAYOUTS_STRIPE_CONNECT))
        );
        assert!(Host::from_env(&env("payouts.stripe_connect"), Mode::Selfhost).is_err());
        assert!(Host::from_env(&env("checkout.enabled"), Mode::Hosted).is_err());
        let mut host = Host::from_env(&env(""), Mode::Selfhost).unwrap_or_else(|e| panic!("{e}"));
        assert!(!host.enabled(EVER_NOW_SELLER_WORKSPACE));
        host.register(&Gated);
        assert!(host.plugins().is_empty());
    }
}
