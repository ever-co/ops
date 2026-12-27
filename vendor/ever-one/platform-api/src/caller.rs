//! Who is calling: the caller's identity from its client certificate (spec 014 decision 6;
//! provisioning spec §2A.1).
//!
//! A caller (Ever Ops, later Ever Apps hosting and Ever Zero agents) presents a client certificate
//! issued by Ever One's caller CA whose URI SAN is `spiffe://<trust domain>/caller/<caller>/<env>`
//! (Ever Ops in production: `spiffe://one.ever.co/caller/ever-ops/prod`). The platform listener
//! verifies the chain, parses the SAN and puts a [`CallerIdentity`] into every request of the
//! connection; plugins read it from the request extensions.

use serde::{Deserialize, Serialize};

/// The default trust domain.
pub const TRUST_DOMAIN: &str = "one.ever.co";

/// Optional request header naming the caller's human subject, recorded in the audit trail
/// (spec 014 decision 8): opaque, at most 128 characters.
pub const SUBJECT_HEADER: &str = "x-caller-subject";

/// Request header every mutating request carries (PS §2A.2).
pub const IDEMPOTENCY_HEADER: &str = "idempotency-key";

/// The header `platform-fake` reads the caller from instead of a certificate (spec 014
/// decision 19). The real service never reads it.
pub const FAKE_CALLER_HEADER: &str = "x-ever-fake-caller";

/// An authenticated caller.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct CallerIdentity {
    /// The registered caller name (`ever-ops`).
    pub caller: String,
    /// The environment its certificate is for (`dev`, `stage`, `prod`).
    pub env: String,
}

/// Why a certificate does not name a caller.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CallerRefusal {
    /// No URI SAN of the form `spiffe://<domain>/caller/<caller>/<env>`.
    NotACallerCertificate,
    /// A caller certificate of another trust domain.
    WrongTrustDomain(String),
    /// A caller certificate for another environment.
    WrongEnvironment {
        /// What the certificate says.
        presented: String,
        /// What this installation is.
        expected: String,
    },
}

impl std::fmt::Display for CallerRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotACallerCertificate => f.write_str(
                "the client certificate has no URI SAN spiffe://<trust domain>/caller/<caller>/<env>",
            ),
            Self::WrongTrustDomain(domain) => {
                write!(f, "the client certificate is for trust domain `{domain}`")
            }
            Self::WrongEnvironment {
                presented,
                expected,
            } => write!(
                f,
                "the client certificate is for environment `{presented}`, this installation is `{expected}`"
            ),
        }
    }
}

/// Whether `name` is a caller or environment name: `[a-z][a-z0-9-]{0,31}`.
#[must_use]
pub fn valid_caller_name(name: &str) -> bool {
    let bytes = name.as_bytes();
    !bytes.is_empty()
        && bytes.len() <= 32
        && bytes[0].is_ascii_lowercase()
        && bytes
            .iter()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'-')
}

/// The URI SAN a caller certificate carries.
#[must_use]
pub fn caller_spiffe_id(trust_domain: &str, caller: &str, env: &str) -> String {
    format!("spiffe://{trust_domain}/caller/{caller}/{env}")
}

/// The caller named by one URI SAN, if it is a caller SAN of `trust_domain`.
///
/// # Errors
/// [`CallerRefusal`] when the URI is not a caller SAN of this trust domain.
pub fn parse_caller_spiffe(uri: &str, trust_domain: &str) -> Result<CallerIdentity, CallerRefusal> {
    let rest = uri
        .strip_prefix("spiffe://")
        .ok_or(CallerRefusal::NotACallerCertificate)?;
    let (domain, path) = rest
        .split_once('/')
        .ok_or(CallerRefusal::NotACallerCertificate)?;
    let mut parts = path.split('/');
    let (Some("caller"), Some(caller), Some(env), None) =
        (parts.next(), parts.next(), parts.next(), parts.next())
    else {
        return Err(CallerRefusal::NotACallerCertificate);
    };
    if !valid_caller_name(caller) || !valid_caller_name(env) {
        return Err(CallerRefusal::NotACallerCertificate);
    }
    if domain != trust_domain {
        return Err(CallerRefusal::WrongTrustDomain(domain.to_owned()));
    }
    Ok(CallerIdentity {
        caller: caller.to_owned(),
        env: env.to_owned(),
    })
}

/// The caller among a certificate's URI SANs, checked against this installation's trust domain and
/// environment. A certificate with SANs of several callers is refused.
///
/// # Errors
/// [`CallerRefusal`] when no SAN names a caller of this domain and environment.
pub fn caller_from_sans<'a>(
    uris: impl IntoIterator<Item = &'a str>,
    trust_domain: &str,
    env: &str,
) -> Result<CallerIdentity, CallerRefusal> {
    let mut found: Option<CallerIdentity> = None;
    let mut refusal = CallerRefusal::NotACallerCertificate;
    for uri in uris {
        match parse_caller_spiffe(uri, trust_domain) {
            Ok(identity) => {
                if found.as_ref().is_some_and(|f| *f != identity) {
                    return Err(CallerRefusal::NotACallerCertificate);
                }
                found = Some(identity);
            }
            Err(CallerRefusal::NotACallerCertificate) => {}
            Err(other) => refusal = other,
        }
    }
    let identity = found.ok_or(refusal)?;
    if identity.env != env {
        return Err(CallerRefusal::WrongEnvironment {
            presented: identity.env,
            expected: env.to_owned(),
        });
    }
    Ok(identity)
}

/// The subject header's value, if it is usable (1–128 printable characters).
#[must_use]
pub fn valid_subject(subject: &str) -> bool {
    !subject.is_empty() && subject.chars().count() <= 128 && !subject.chars().any(char::is_control)
}

#[cfg(test)]
mod tests {
    use super::{
        CallerIdentity, CallerRefusal, caller_from_sans, caller_spiffe_id, parse_caller_spiffe,
    };

    #[test]
    fn caller_sans_round_trip() {
        let uri = caller_spiffe_id("one.ever.co", "ever-ops", "prod");
        assert_eq!(uri, "spiffe://one.ever.co/caller/ever-ops/prod");
        assert_eq!(
            parse_caller_spiffe(&uri, "one.ever.co"),
            Ok(CallerIdentity {
                caller: "ever-ops".into(),
                env: "prod".into()
            })
        );
    }

    #[test]
    fn other_sans_are_refused() {
        for uri in [
            "spiffe://one.ever.co/instance/0192f4a0",
            "spiffe://one.ever.co/caller/ever-ops",
            "spiffe://one.ever.co/caller/ever-ops/prod/extra",
            "spiffe://one.ever.co/caller/Ever-Ops/prod",
            "https://one.ever.co/caller/ever-ops/prod",
        ] {
            assert_eq!(
                parse_caller_spiffe(uri, "one.ever.co"),
                Err(CallerRefusal::NotACallerCertificate),
                "{uri}"
            );
        }
        assert_eq!(
            parse_caller_spiffe("spiffe://evil.example/caller/ever-ops/prod", "one.ever.co"),
            Err(CallerRefusal::WrongTrustDomain("evil.example".into()))
        );
    }

    /// A dev certificate never reaches prod (spec 014 decision 6).
    #[test]
    fn the_environment_must_match() {
        let refused = caller_from_sans(
            ["spiffe://one.ever.co/caller/ever-ops/dev"],
            "one.ever.co",
            "prod",
        );
        assert_eq!(
            refused,
            Err(CallerRefusal::WrongEnvironment {
                presented: "dev".into(),
                expected: "prod".into()
            })
        );
        let ok = caller_from_sans(
            ["urn:other", "spiffe://one.ever.co/caller/ever-ops/prod"],
            "one.ever.co",
            "prod",
        );
        assert_eq!(ok.map(|c| c.caller), Ok("ever-ops".to_owned()));
        let two = caller_from_sans(
            [
                "spiffe://one.ever.co/caller/ever-ops/prod",
                "spiffe://one.ever.co/caller/other/prod",
            ],
            "one.ever.co",
            "prod",
        );
        assert!(two.is_err(), "one certificate, one caller");
    }
}
