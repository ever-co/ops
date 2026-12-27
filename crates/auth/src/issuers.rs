// SPDX-License-Identifier: Apache-2.0
//! The identity issuers an instance offers, and the switch that picks them (architecture §12 P7).
//!
//! **The switch** is the issuer list itself, one per origin, in button order:
//!
//! - `EVER_OPS_OIDC_ISSUERS` — the customer app (`web` origin, `ops-app.ever.co`).
//! - `EVER_OPS_OIDC_ADMIN_ISSUERS` — the staff origin (`ops-admin.ever.co`), each issuer with its own
//!   confidential client (`ever-ops-admin-{env}`, admin-spec §2.1).
//!
//! Each is a comma-separated list of `<id>|<issuer url>|<client id>`. `<id>` is `ever_id` (Ever ID,
//! ZITADEL: `https://auth.ever.co` on the hosted service) or `rauthy` (Rauthy
//! identity, `https://auth.ever.co`, or a self-hosted instance's own OIDC issuer). The client
//! secret of each listed issuer comes from `EVER_OPS_OIDC_<ID>_CLIENT_SECRET` (admin:
//! `EVER_OPS_OIDC_ADMIN_<ID>_CLIENT_SECRET`). So
//! `ever_id|…` alone offers Ever ID only, `ever_id|…,rauthy|…` both (Ever ID first), `rauthy|…` Rauthy only.
//!
//! Unset or empty = no OIDC button on that origin: the magic link only. The magic
//! link stays on either way. A malformed entry, an unknown or repeated id, a plain-http issuer on a
//! hosted instance (`EVER_OPS_MODE=hosted`), or a listed issuer without its secret stops the server at
//! start-up with a clear error; nothing is ever hidden silently.
//!
//! The relying party itself is [`crate::oidc`].

use ever_ops_core::env::{ConfigError, Env, Source};
use serde::Serialize;

use crate::Origin;

/// The issuer ids an instance can configure (the `identity_issuer` enum, minus `magic_link`).
pub const ISSUER_IDS: [&str; 2] = ["ever_id", "rauthy"];

/// An OAuth client secret. It never appears in `Debug`, logs or answers.
#[derive(Clone, PartialEq, Eq)]
pub struct ClientSecret(String);

impl ClientSecret {
    /// Wraps a secret.
    #[must_use]
    pub fn new(raw: impl Into<String>) -> Self {
        Self(raw.into())
    }

    /// The secret itself (the token request and the state-sealing key only).
    #[must_use]
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for ClientSecret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ClientSecret(<redacted>)")
    }
}

/// One configured OIDC issuer (one confidential client of it).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct OidcIssuer {
    /// `ever_id` or `rauthy` (the `identity_issuer` enum value; also the callback path segment).
    pub id: String,
    /// The issuer URL as configured, without a trailing slash (discovery must name the same issuer).
    pub url: String,
    /// The OAuth client id.
    pub client_id: String,
    /// The client secret (never serialised).
    #[serde(skip)]
    pub client_secret: ClientSecret,
}

impl OidcIssuer {
    /// The `ever_ops_signins_total{issuer}` label (a closed set).
    #[must_use]
    pub fn metric_label(&self) -> &'static str {
        if self.id == "rauthy" {
            "rauthy"
        } else {
            "ever_id"
        }
    }
}

/// The sign-in methods an instance offers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SignInMethods {
    /// Always true: the magic link stays.
    pub magic_link: bool,
    /// The customer app's OIDC issuers, in button order (`EVER_OPS_OIDC_ISSUERS`).
    pub oidc: Vec<OidcIssuer>,
    /// The staff origin's OIDC issuers, in button order (`EVER_OPS_OIDC_ADMIN_ISSUERS`).
    pub admin_oidc: Vec<OidcIssuer>,
}

impl SignInMethods {
    /// Magic link only (no OIDC issuer anywhere).
    #[must_use]
    pub const fn magic_link_only() -> Self {
        Self {
            magic_link: true,
            oidc: Vec::new(),
            admin_oidc: Vec::new(),
        }
    }

    /// The issuers offered on `origin`, in button order.
    #[must_use]
    pub fn for_origin(&self, origin: Origin) -> &[OidcIssuer] {
        match origin {
            Origin::Web => &self.oidc,
            Origin::Admin => &self.admin_oidc,
        }
    }

    /// The issuer `id` on `origin`, when it is offered there.
    #[must_use]
    pub fn issuer(&self, origin: Origin, id: &str) -> Option<&OidcIssuer> {
        self.for_origin(origin).iter().find(|i| i.id == id)
    }
}

/// Reads both issuer lists and their secrets.
///
/// # Errors
/// A malformed list, an unknown or repeated id, a bad URL, an empty client id, or a listed issuer
/// whose client secret is not set.
pub fn from_env<S: Source>(env: &Env<S>) -> Result<SignInMethods, ConfigError> {
    let hosted = env.optional("EVER_OPS_MODE")?.as_deref() == Some("hosted");
    Ok(SignInMethods {
        magic_link: true,
        oidc: parse_list(env, "EVER_OPS_OIDC_ISSUERS", "EVER_OPS_OIDC_", hosted)?,
        admin_oidc: parse_list(
            env,
            "EVER_OPS_OIDC_ADMIN_ISSUERS",
            "EVER_OPS_OIDC_ADMIN_",
            hosted,
        )?,
    })
}

fn malformed(name: &str, reason: String) -> ConfigError {
    ConfigError::Malformed {
        name: name.to_owned(),
        reason,
    }
}

fn parse_list<S: Source>(
    env: &Env<S>,
    name: &str,
    secret_prefix: &str,
    hosted: bool,
) -> Result<Vec<OidcIssuer>, ConfigError> {
    let mut out: Vec<OidcIssuer> = Vec::new();
    let Some(raw) = env.optional(name)? else {
        return Ok(out);
    };
    for entry in raw.split(',').map(str::trim).filter(|e| !e.is_empty()) {
        let parts: Vec<&str> = entry.split('|').map(str::trim).collect();
        let [id, url, client_id] = parts.as_slice() else {
            return Err(malformed(
                name,
                format!("`{entry}` is not <id>|<issuer url>|<client id>"),
            ));
        };
        if !ISSUER_IDS.contains(id) {
            return Err(malformed(
                name,
                format!("issuer id `{id}` must be ever_id or rauthy"),
            ));
        }
        if out.iter().any(|i| i.id == *id) {
            return Err(malformed(name, format!("issuer id `{id}` is listed twice")));
        }
        let parsed = url::Url::parse(url)
            .map_err(|e| malformed(name, format!("issuer url `{url}`: {e}")))?;
        if !matches!(parsed.scheme(), "https" | "http")
            || parsed.host_str().is_none()
            || parsed.query().is_some()
            || parsed.fragment().is_some()
        {
            return Err(malformed(
                name,
                format!("issuer url `{url}` must be an http(s) URL without query or fragment"),
            ));
        }
        if hosted && parsed.scheme() != "https" {
            return Err(malformed(
                name,
                format!("issuer url `{url}`: hosted mode needs https"),
            ));
        }
        if client_id.is_empty() {
            return Err(malformed(name, format!("issuer `{id}` has no client id")));
        }
        let secret_var = format!("{secret_prefix}{}_CLIENT_SECRET", id.to_ascii_uppercase());
        let Some(secret) = env.optional(&secret_var)? else {
            return Err(ConfigError::Missing(secret_var));
        };
        out.push(OidcIssuer {
            id: (*id).to_owned(),
            url: url.trim_end_matches('/').to_owned(),
            client_id: (*client_id).to_owned(),
            client_secret: ClientSecret::new(secret),
        });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;

    fn env(pairs: &[(&str, &str)]) -> Env<HashMap<String, String>> {
        Env::from_source(
            pairs
                .iter()
                .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
                .collect(),
        )
    }

    fn parse(pairs: &[(&str, &str)]) -> SignInMethods {
        from_env(&env(pairs)).unwrap_or_else(|err| panic!("{err}"))
    }

    #[test]
    fn unset_means_magic_link_only_on_both_origins() {
        let methods = parse(&[]);
        assert_eq!(methods, SignInMethods::magic_link_only());
        assert!(methods.magic_link);
        assert!(methods.for_origin(Origin::Web).is_empty());
        assert!(methods.for_origin(Origin::Admin).is_empty());
        // an empty value is the same as unset
        let methods = parse(&[("EVER_OPS_OIDC_ISSUERS", " , ")]);
        assert!(methods.oidc.is_empty());
    }

    #[test]
    fn both_issuers_keep_the_listed_order_and_their_secrets() {
        let methods = parse(&[
            (
                "EVER_OPS_OIDC_ISSUERS",
                "ever_id|https://auth-stage.ever.co/|ever-ops-web-dev, rauthy|https://auth.ever.co|ops",
            ),
            ("EVER_OPS_OIDC_EVER_ID_CLIENT_SECRET", "s1"),
            ("EVER_OPS_OIDC_RAUTHY_CLIENT_SECRET", "s2"),
        ]);
        assert!(methods.magic_link);
        let ids: Vec<&str> = methods.oidc.iter().map(|i| i.id.as_str()).collect();
        assert_eq!(ids, ["ever_id", "rauthy"]);
        assert_eq!(methods.oidc[0].url, "https://auth-stage.ever.co");
        assert_eq!(methods.oidc[0].client_id, "ever-ops-web-dev");
        assert_eq!(methods.oidc[0].client_secret.expose(), "s1");
        assert_eq!(methods.oidc[1].url, "https://auth.ever.co");
        assert_eq!(methods.oidc[1].client_secret.expose(), "s2");
        assert!(methods.admin_oidc.is_empty(), "admin stays magic link only");
        assert_eq!(
            methods
                .issuer(Origin::Web, "rauthy")
                .map(|i| i.client_id.as_str()),
            Some("ops")
        );
        assert!(methods.issuer(Origin::Admin, "rauthy").is_none());
        // the secret never shows in Debug or JSON
        assert!(!format!("{methods:?}").contains("s1"));
        let json = serde_json::to_string(&methods).unwrap_or_default();
        assert!(!json.contains("s1") && !json.contains("s2"), "{json}");
    }

    #[test]
    fn one_issuer_only_either_way() {
        let ever_id_only = parse(&[
            (
                "EVER_OPS_OIDC_ISSUERS",
                "ever_id|https://auth.ever.co|ever-ops-web",
            ),
            ("EVER_OPS_OIDC_EVER_ID_CLIENT_SECRET", "s"),
        ]);
        assert_eq!(ever_id_only.oidc.len(), 1);
        assert_eq!(ever_id_only.oidc[0].metric_label(), "ever_id");
        let rauthy_only = parse(&[
            (
                "EVER_OPS_OIDC_ISSUERS",
                "rauthy|https://auth.ever.co|ever-ops",
            ),
            ("EVER_OPS_OIDC_RAUTHY_CLIENT_SECRET", "s"),
        ]);
        assert_eq!(rauthy_only.oidc.len(), 1);
        assert_eq!(rauthy_only.oidc[0].metric_label(), "rauthy");
    }

    #[test]
    fn the_admin_list_has_its_own_clients_and_secrets() {
        let methods = parse(&[
            (
                "EVER_OPS_OIDC_ADMIN_ISSUERS",
                "ever_id|https://auth.ever.co|ever-ops-admin",
            ),
            ("EVER_OPS_OIDC_ADMIN_EVER_ID_CLIENT_SECRET", "admin-secret"),
        ]);
        assert!(methods.oidc.is_empty());
        let admin = methods.issuer(Origin::Admin, "ever_id");
        assert_eq!(admin.map(|i| i.client_id.as_str()), Some("ever-ops-admin"));
        assert_eq!(
            admin.map(|i| i.client_secret.expose()),
            Some("admin-secret")
        );
        // the web secret does not serve the admin client
        let missing = from_env(&env(&[
            (
                "EVER_OPS_OIDC_ADMIN_ISSUERS",
                "ever_id|https://auth.ever.co|ever-ops-admin",
            ),
            ("EVER_OPS_OIDC_EVER_ID_CLIENT_SECRET", "web-secret"),
        ]));
        assert!(
            matches!(missing, Err(ConfigError::Missing(ref v)) if v == "EVER_OPS_OIDC_ADMIN_EVER_ID_CLIENT_SECRET"),
            "{missing:?}"
        );
    }

    #[test]
    fn a_listed_issuer_without_its_secret_fails_loudly() {
        let err = from_env(&env(&[(
            "EVER_OPS_OIDC_ISSUERS",
            "ever_id|https://auth.ever.co|ever-ops-web",
        )]));
        assert!(
            matches!(err, Err(ConfigError::Missing(ref v)) if v == "EVER_OPS_OIDC_EVER_ID_CLIENT_SECRET"),
            "{err:?}"
        );
    }

    #[test]
    fn garbage_is_refused() {
        for bad in [
            "google|https://accounts.google.com|x", // unknown id
            "magic_link|https://auth.ever.co|x",    // not an OIDC issuer
            "rauthy|https://auth.ever.co",          // no client id field
            "rauthy|https://auth.ever.co||",        // too many fields
            "rauthy|https://auth.ever.co|",         // empty client id
            "rauthy|ftp://auth.ever.co|x",          // not http(s)
            "rauthy|auth.ever.co|x",                // not a URL
            "rauthy|https://auth.ever.co?x=1|x",    // query
            "rauthy|https://a.example|x,rauthy|https://b.example|y", // twice
        ] {
            let result = from_env(&env(&[
                ("EVER_OPS_OIDC_ISSUERS", bad),
                ("EVER_OPS_OIDC_RAUTHY_CLIENT_SECRET", "s"),
            ]));
            assert!(
                matches!(result, Err(ConfigError::Malformed { .. })),
                "{bad}: {result:?}"
            );
        }
        // plain http: a self-host's lab IdP may use it, a hosted instance may not
        let lab = [
            ("EVER_OPS_OIDC_ISSUERS", "rauthy|http://id.lan|ops"),
            ("EVER_OPS_OIDC_RAUTHY_CLIENT_SECRET", "s"),
        ];
        assert!(from_env(&env(&lab)).is_ok());
        let mut hosted = lab.to_vec();
        hosted.push(("EVER_OPS_MODE", "hosted"));
        assert!(matches!(
            from_env(&env(&hosted)),
            Err(ConfigError::Malformed { .. })
        ));
    }
}
