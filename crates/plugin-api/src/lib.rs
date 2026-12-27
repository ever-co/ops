// SPDX-License-Identifier: Apache-2.0
//! The plugin model (tier T1): every third-party integration is a plugin behind a contract, and
//! hosted-only parts sit behind feature flags so one code path serves hosted and self-hosted
//! instances (architecture §12 P14).

use serde::Serialize;

/// A feature flag known to Ever Ops (`EVER_OPS_FLAGS`, comma-separated).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Flag {
    /// The flag name as written in `EVER_OPS_FLAGS`.
    pub name: &'static str,
    /// What it switches on.
    pub description: &'static str,
    /// Whether only the hosted service may turn it on.
    pub hosted_only: bool,
}

/// Provider payouts through Stripe Connect (hosted only; a self-hosted listing is paid by Ever Now
/// directly to the workspace owner).
pub const PAYOUTS_STRIPE_CONNECT: Flag = Flag {
    name: "payouts.stripe_connect",
    description: "Provider payouts through Stripe Connect transfers",
    hosted_only: true,
};

/// The Ever Now seller-workspace link (on only with credentials).
pub const EVER_NOW_SELLER_WORKSPACE: Flag = Flag {
    name: "ever_now.seller_workspace",
    description: "List on Ever Now, purchases in, usage reports out",
    hosted_only: false,
};

/// The Ever Works door.
pub const EVERWORKS_DOOR: Flag = Flag {
    name: "everworks.door",
    description: "Ever Works channel (activation door, catalogue sync, settlement)",
    hosted_only: false,
};

/// Every flag Ever Ops knows. An unknown name in `EVER_OPS_FLAGS` fails the boot.
pub const KNOWN_FLAGS: [Flag; 3] = [
    PAYOUTS_STRIPE_CONNECT,
    EVER_NOW_SELLER_WORKSPACE,
    EVERWORKS_DOOR,
];

/// Looks a flag up by name.
#[must_use]
pub fn flag(name: &str) -> Option<Flag> {
    KNOWN_FLAGS.iter().copied().find(|f| f.name == name)
}

/// A plugin: one integration behind one contract.
pub trait Plugin: Send + Sync {
    /// Stable identifier (`notify`, `mail-resend`, `platform-fake`, …).
    fn id(&self) -> &'static str;

    /// The flag that must be on for the plugin to be active, if any.
    fn flag(&self) -> Option<Flag> {
        None
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn flags_are_known_by_name() {
        assert_eq!(
            super::flag("everworks.door").map(|f| f.hosted_only),
            Some(false)
        );
        assert!(super::flag("payouts.stripe_connect").is_some_and(|f| f.hosted_only));
        assert!(super::flag("checkout").is_none());
    }
}
