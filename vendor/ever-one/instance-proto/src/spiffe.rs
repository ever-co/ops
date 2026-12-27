//! Instance identity (spec 014 decision 24; reconciliation C1, I1, J20): Ever One's Instance CA
//! issues 7-day certificates whose URI SAN is `spiffe://one.ever.co/instance/<instance_id>`, the
//! only identity controllers and Ever One trust on mTLS routes.

/// Ever One's trust domain.
pub const TRUST_DOMAIN: &str = "one.ever.co";

/// The trust domain of the old SAN, accepted by verifiers **only** while the PS Q-NEW-P13 rename
/// reaches running instances, and never issued.
pub const LEGACY_TRUST_DOMAIN: &str = "ever.tech";

/// Certificate lifetime in days.
pub const CERT_TTL_DAYS: u32 = 7;

/// The URI SAN of an instance certificate.
#[must_use]
pub fn instance_spiffe_id(instance_id: &str) -> String {
    format!("spiffe://{TRUST_DOMAIN}/instance/{instance_id}")
}

/// The instance an URI SAN names: `spiffe://one.ever.co/instance/<id>`, or the legacy
/// `spiffe://ever.tech/instance/<id>` when `accept_legacy` (verifiers during the rename only).
#[must_use]
pub fn parse_instance_spiffe(uri: &str, accept_legacy: bool) -> Option<String> {
    let rest = uri.strip_prefix("spiffe://")?;
    let (domain, path) = rest.split_once('/')?;
    if domain != TRUST_DOMAIN && !(accept_legacy && domain == LEGACY_TRUST_DOMAIN) {
        return None;
    }
    let id = path.strip_prefix("instance/")?;
    let valid = !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'));
    valid.then(|| id.to_owned())
}

/// When a certificate issued for `ttl_seconds` should be renewed: at ⅔ of its lifetime (C1).
#[must_use]
pub const fn renew_after_seconds(ttl_seconds: u64) -> u64 {
    ttl_seconds / 3 * 2
}

#[cfg(test)]
mod tests {
    use super::{instance_spiffe_id, parse_instance_spiffe, renew_after_seconds};

    #[test]
    fn instance_sans_round_trip_and_legacy_needs_the_flag() {
        let id = "0192f4a0-7c3e-7d2a-9b1e-3c5d8e2f4a61";
        let san = instance_spiffe_id(id);
        assert_eq!(san, format!("spiffe://one.ever.co/instance/{id}"));
        assert_eq!(parse_instance_spiffe(&san, false).as_deref(), Some(id));
        let legacy = format!("spiffe://ever.tech/instance/{id}");
        assert_eq!(
            parse_instance_spiffe(&legacy, false),
            None,
            "never by default"
        );
        assert_eq!(parse_instance_spiffe(&legacy, true).as_deref(), Some(id));
        assert_eq!(
            parse_instance_spiffe("spiffe://one.ever.co/caller/ever-ops/prod", true),
            None
        );
        assert_eq!(
            parse_instance_spiffe("spiffe://one.ever.co/instance/a/b", false),
            None
        );
        assert_eq!(renew_after_seconds(7 * 86_400), 403_200, "⅔ of 7 days");
    }
}
