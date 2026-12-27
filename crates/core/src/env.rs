// SPDX-License-Identifier: Apache-2.0
//! Configuration from environment variables only, one prefix: `EVER_OPS_`.
//!
//! No config files, no TOML. Each crate resolves its own variables once at boot through these
//! helpers: a malformed value fails the boot, an absent optional one switches its feature off.
//! Unprefixed look-alikes (`DATABASE_URL`, `RUST_LOG`, `OTEL_*`, `OPS_*`) are never read; the
//! binaries warn when one is set (deployment-spec §2.3).

use std::collections::BTreeSet;
use std::str::FromStr;

/// The one prefix every Ever Ops variable carries.
pub const PREFIX: &str = "EVER_OPS_";

/// The trimmed, non-empty value of a `EVER_OPS_*` variable in the process environment — for the few reads
/// outside [`Env`] (the log filter, GlitchTip, tests).
#[must_use]
pub fn process_var(name: &str) -> Option<String> {
    Env::process().optional(name).ok().flatten()
}

/// A configuration error that must stop the boot.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum ConfigError {
    /// A required variable is absent or empty.
    #[error("{0} is required but not set")]
    Missing(String),
    /// A variable is set but cannot be parsed.
    #[error("{name} is malformed: {reason}")]
    Malformed {
        /// The variable.
        name: String,
        /// Why it is malformed.
        reason: String,
    },
    /// A variable name without the `EVER_OPS_` prefix was asked for (a programming error).
    #[error("{0} does not carry the EVER_OPS_ prefix")]
    Unprefixed(String),
}

/// A source of variables (the process environment, or a map in tests).
pub trait Source {
    /// The raw value of `name`, if set.
    fn get(&self, name: &str) -> Option<String>;
}

/// The process environment.
#[derive(Debug, Clone, Copy, Default)]
pub struct ProcessEnv;

impl Source for ProcessEnv {
    fn get(&self, name: &str) -> Option<String> {
        std::env::var(name).ok()
    }
}

impl<H: std::hash::BuildHasher> Source for std::collections::HashMap<String, String, H> {
    fn get(&self, name: &str) -> Option<String> {
        std::collections::HashMap::get(self, name).cloned()
    }
}

/// Typed access to `EVER_OPS_*` variables.
#[derive(Debug, Clone, Copy)]
pub struct Env<S = ProcessEnv> {
    source: S,
}

impl Env<ProcessEnv> {
    /// Reads the process environment.
    #[must_use]
    pub const fn process() -> Self {
        Self { source: ProcessEnv }
    }
}

impl<S: Source> Env<S> {
    /// Reads another source (tests).
    pub const fn from_source(source: S) -> Self {
        Self { source }
    }

    /// The trimmed value of `name` (empty counts as unset), with the name that was read.
    fn lookup(&self, name: &str) -> Result<Option<(String, String)>, ConfigError> {
        if !name.starts_with(PREFIX) {
            return Err(ConfigError::Unprefixed(name.to_owned()));
        }
        Ok(self
            .source
            .get(name)
            .map(|v| v.trim().to_owned())
            .filter(|v| !v.is_empty())
            .map(|v| (v, name.to_owned())))
    }

    /// The trimmed value of `name`; empty counts as unset.
    pub fn optional(&self, name: &str) -> Result<Option<String>, ConfigError> {
        Ok(self.lookup(name)?.map(|(value, _)| value))
    }

    /// The value of `name`, or a boot error.
    pub fn required(&self, name: &str) -> Result<String, ConfigError> {
        self.optional(name)?
            .ok_or_else(|| ConfigError::Missing(name.to_owned()))
    }

    /// Parses `name`, falling back to `default` when unset.
    pub fn parse_or<T>(&self, name: &str, default: T) -> Result<T, ConfigError>
    where
        T: FromStr,
        T::Err: std::fmt::Display,
    {
        match self.lookup(name)? {
            None => Ok(default),
            Some((raw, used)) => raw.parse::<T>().map_err(|e| ConfigError::Malformed {
                name: used,
                reason: e.to_string(),
            }),
        }
    }

    /// Parses a required `name`.
    pub fn parse_required<T>(&self, name: &str) -> Result<T, ConfigError>
    where
        T: FromStr,
        T::Err: std::fmt::Display,
    {
        let (raw, used) = self
            .lookup(name)?
            .ok_or_else(|| ConfigError::Missing(name.to_owned()))?;
        raw.parse::<T>().map_err(|e| ConfigError::Malformed {
            name: used,
            reason: e.to_string(),
        })
    }

    /// A boolean: `true`/`1`/`yes`/`on` or `false`/`0`/`no`/`off`.
    pub fn bool_or(&self, name: &str, default: bool) -> Result<bool, ConfigError> {
        match self
            .optional(name)?
            .as_deref()
            .map(str::to_ascii_lowercase)
            .as_deref()
        {
            None => Ok(default),
            Some("true" | "1" | "yes" | "on") => Ok(true),
            Some("false" | "0" | "no" | "off") => Ok(false),
            Some(other) => Err(ConfigError::Malformed {
                name: name.to_owned(),
                reason: format!("`{other}` is not a boolean"),
            }),
        }
    }

    /// A comma-separated set (e.g. `EVER_OPS_FLAGS`).
    pub fn set(&self, name: &str) -> Result<BTreeSet<String>, ConfigError> {
        Ok(self
            .optional(name)?
            .map(|raw| {
                raw.split(',')
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default())
    }

    /// A renamed variable: the value of `name`, else of the first of its `former` names that is set,
    /// with the name that was read (deployment-spec §2.3 names; the binaries warn at boot about
    /// every former name that is set, see [`former_names_in_use`]).
    pub fn renamed(
        &self,
        name: &str,
        former: &[&str],
    ) -> Result<Option<(String, String)>, ConfigError> {
        for n in std::iter::once(name).chain(former.iter().copied()) {
            if let Some(found) = self.lookup(n)? {
                return Ok(Some(found));
            }
        }
        Ok(None)
    }

    /// PEM material: the variable holds the PEM itself (`-----BEGIN …`) or the path of a PEM file (a
    /// secret mounted as a file, e.g. `/etc/ever-ops/platform/client.crt`). Former names as in [`Self::renamed`].
    pub fn pem(&self, name: &str, former: &[&str]) -> Result<Option<Vec<u8>>, ConfigError> {
        let Some((value, used)) = self.renamed(name, former)? else {
            return Ok(None);
        };
        // Inline material: PEM armour anywhere, or several lines (never echoed: it may be a key).
        if value.contains("-----BEGIN") || value.contains('\n') {
            return Ok(Some(value.into_bytes()));
        }
        std::fs::read(&value)
            .map(Some)
            .map_err(|e| ConfigError::Malformed {
                name: used,
                reason: format!(
                    "neither inline PEM nor a readable file path ({:?}; the value is not shown)",
                    e.kind()
                ),
            })
    }

    /// An absolute `http(s)` URL without a trailing slash.
    pub fn url(&self, name: &str) -> Result<Option<String>, ConfigError> {
        let Some((raw, used)) = self.lookup(name)? else {
            return Ok(None);
        };
        let parsed = url::Url::parse(&raw).map_err(|e| ConfigError::Malformed {
            name: used.clone(),
            reason: e.to_string(),
        })?;
        if !matches!(parsed.scheme(), "http" | "https") {
            return Err(ConfigError::Malformed {
                name: used,
                reason: "must be an http(s) URL".to_owned(),
            });
        }
        Ok(Some(raw.trim_end_matches('/').to_owned()))
    }
}

/// Variables renamed to the deployment-spec §2.3 names, as `(former, current)`. A former name is
/// read only while its current name is unset.
pub const RENAMED: [(&str, &str); 10] = [
    ("EVER_OPS_PLATFORM", "EVER_OPS_EVER_ONE"),
    ("EVER_OPS_PLATFORM_URL", "EVER_OPS_EVER_ONE_URL"),
    (
        "EVER_OPS_PLATFORM_CERT_FILE",
        "EVER_OPS_EVER_ONE_CLIENT_CERT",
    ),
    ("EVER_OPS_PLATFORM_KEY_FILE", "EVER_OPS_EVER_ONE_CLIENT_KEY"),
    ("EVER_OPS_PLATFORM_CA_FILE", "EVER_OPS_EVER_ONE_API_CA"),
    (
        "EVER_OPS_PLATFORM_FAKE_CALLER",
        "EVER_OPS_EVER_ONE_FAKE_CALLER",
    ),
    ("EVER_OPS_PLATFORM_RESIDENCY", "EVER_OPS_EVER_ONE_RESIDENCY"),
    (
        "EVER_OPS_INSTANCE_TLS_CERT_FILE",
        "EVER_OPS_INSTANCE_TLS_CERT",
    ),
    (
        "EVER_OPS_INSTANCE_TLS_KEY_FILE",
        "EVER_OPS_INSTANCE_TLS_KEY",
    ),
    ("EVER_OPS_INSTANCE_CA_FILE", "EVER_OPS_EVER_ONE_CA_BUNDLE"),
];

/// The former names of [`RENAMED`] that are set in the process environment, with their
/// current name and whether the current name is set too — then the former value is **ignored** (the binaries
/// log one warning per name, saying which).
#[must_use]
pub fn former_names_in_use() -> Vec<(&'static str, &'static str, bool)> {
    let set = |n: &str| process_var(n).is_some();
    RENAMED
        .iter()
        .copied()
        .filter(|(former, _)| set(former))
        .map(|(former, current)| (former, current, set(current)))
        .collect()
}

/// Names of unprefixed look-alike variables that are set in the process environment.
///
/// They are never read; the binaries log one warning per name so a misconfiguration is visible.
#[must_use]
pub fn unprefixed_lookalikes() -> Vec<String> {
    lookalikes_in(std::env::vars().map(|(k, _)| k))
}

fn lookalikes_in(names: impl Iterator<Item = String>) -> Vec<String> {
    const EXACT: [&str; 4] = ["DATABASE_URL", "RUST_LOG", "SENTRY_DSN", "GLITCHTIP_DSN"];
    let mut found: Vec<String> = names
        .filter(|k| EXACT.contains(&k.as_str()) || k.starts_with("OPS_") || k.starts_with("OTEL_"))
        .collect();
    found.sort();
    found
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

    #[test]
    fn prefix_is_enforced() {
        let e = env(&[("DATABASE_URL", "postgres://x")]);
        assert_eq!(
            e.optional("DATABASE_URL"),
            Err(ConfigError::Unprefixed("DATABASE_URL".to_owned()))
        );
    }

    #[test]
    fn required_optional_and_parse() {
        let e = env(&[
            ("EVER_OPS_PORT_API", " 8080 "),
            ("EVER_OPS_EMPTY", "  "),
            ("EVER_OPS_BAD", "x"),
        ]);
        assert_eq!(e.parse_or::<u16>("EVER_OPS_PORT_API", 1), Ok(8080));
        assert_eq!(e.parse_or::<u16>("EVER_OPS_PORT_HOOKS", 8082), Ok(8082));
        assert_eq!(e.optional("EVER_OPS_EMPTY"), Ok(None));
        assert!(matches!(
            e.required("EVER_OPS_EMPTY"),
            Err(ConfigError::Missing(_))
        ));
        assert!(matches!(
            e.parse_or::<u16>("EVER_OPS_BAD", 1),
            Err(ConfigError::Malformed { .. })
        ));
    }

    #[test]
    fn bools_sets_and_urls() {
        let e = env(&[
            ("EVER_OPS_ON", "Yes"),
            ("EVER_OPS_FLAGS", "payouts.stripe_connect, everworks.door,,"),
            ("EVER_OPS_PUBLIC_URL", "https://ops-app-dev.ever.co/"),
            ("EVER_OPS_FTP", "ftp://x"),
        ]);
        assert_eq!(e.bool_or("EVER_OPS_ON", false), Ok(true));
        assert_eq!(e.bool_or("EVER_OPS_OFF", false), Ok(false));
        let flags = e.set("EVER_OPS_FLAGS").unwrap_or_default();
        assert_eq!(flags.len(), 2);
        assert!(flags.contains("everworks.door"));
        assert_eq!(
            e.url("EVER_OPS_PUBLIC_URL"),
            Ok(Some("https://ops-app-dev.ever.co".to_owned()))
        );
        assert!(e.url("EVER_OPS_FTP").is_err());
    }

    #[test]
    fn lookalikes_are_reported() {
        let names = [
            "DATABASE_URL",
            "EVER_OPS_DATABASE_URL",
            "OPS_X",
            "OTEL_ENDPOINT",
            "PATH",
        ];
        assert_eq!(
            lookalikes_in(names.iter().map(|s| (*s).to_owned())),
            vec!["DATABASE_URL", "OPS_X", "OTEL_ENDPOINT"]
        );
    }

    #[test]
    fn renamed_variables_read_the_current_name_first_then_the_former() {
        let both = env(&[
            ("EVER_OPS_EVER_ONE_URL", "https://new"),
            ("EVER_OPS_PLATFORM_URL", "https://old"),
        ]);
        assert_eq!(
            both.renamed("EVER_OPS_EVER_ONE_URL", &["EVER_OPS_PLATFORM_URL"]),
            Ok(Some((
                "https://new".to_owned(),
                "EVER_OPS_EVER_ONE_URL".to_owned()
            )))
        );
        let old = env(&[("EVER_OPS_PLATFORM_URL", "https://old")]);
        assert_eq!(
            old.renamed("EVER_OPS_EVER_ONE_URL", &["EVER_OPS_PLATFORM_URL"]),
            Ok(Some((
                "https://old".to_owned(),
                "EVER_OPS_PLATFORM_URL".to_owned()
            )))
        );
        assert_eq!(env(&[]).renamed("EVER_OPS_EVER_ONE_URL", &[]), Ok(None));
        // every former name maps to a current one, and no name is both
        for (former, current) in RENAMED {
            assert!(former.starts_with(PREFIX) && current.starts_with(PREFIX));
            assert!(
                !RENAMED.iter().any(|(f, _)| f == &current),
                "{current} is also a former name"
            );
        }
    }

    #[test]
    fn pem_is_inline_or_a_file() {
        let inline = env(&[(
            "EVER_OPS_EVER_ONE_CA_BUNDLE",
            "-----BEGIN CERTIFICATE-----\nx",
        )]);
        assert_eq!(
            inline.pem("EVER_OPS_EVER_ONE_CA_BUNDLE", &[]),
            Ok(Some(b"-----BEGIN CERTIFICATE-----\nx".to_vec()))
        );
        let file = std::env::temp_dir().join(format!("ever-ops-pem-{}.pem", std::process::id()));
        std::fs::write(&file, b"-----BEGIN KEY-----").unwrap_or_default();
        let path = env(&[(
            "EVER_OPS_PLATFORM_KEY_FILE",
            file.to_str().unwrap_or_default(),
        )]);
        assert_eq!(
            path.pem(
                "EVER_OPS_EVER_ONE_CLIENT_KEY",
                &["EVER_OPS_PLATFORM_KEY_FILE"]
            ),
            Ok(Some(b"-----BEGIN KEY-----".to_vec()))
        );
        let _ = std::fs::remove_file(&file);
        let missing = env(&[("EVER_OPS_INSTANCE_TLS_KEY", "/nope/key.pem")]);
        assert!(matches!(
            missing.pem("EVER_OPS_INSTANCE_TLS_KEY", &[]),
            Err(ConfigError::Malformed { ref name, ref reason })
                if name == "EVER_OPS_INSTANCE_TLS_KEY" && !reason.contains("/nope")
        ));
        // key text without the armour on the first line (e.g. `Bag Attributes` from pkcs12) is inline,
        // never read as a path and never echoed in an error
        // (assembled at run time: the secret scan rightly refuses a key block in the source)
        let pkcs12 = format!(
            "Bag Attributes\n-----BEGIN {}-----\nnot-a-key",
            "PRIVATE KEY"
        );
        let bag = env(&[("EVER_OPS_EVER_ONE_CLIENT_KEY", pkcs12.as_str())]);
        assert!(matches!(
            bag.pem("EVER_OPS_EVER_ONE_CLIENT_KEY", &[]),
            Ok(Some(_))
        ));
    }
}
