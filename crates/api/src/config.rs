// SPDX-License-Identifier: Apache-2.0
//! The `api` / `instance` / `hooks` roles' configuration (deployment-spec §2.3, env only).

use base64::Engine as _;
use ever_ops_core::env::{ConfigError, Env, Source};
use ever_ops_core::roles::Mode;
use hmac::{Hmac, Mac};
use sha2::Sha256;

/// The key the presented and the configured token are both hashed under before the constant-time comparison.
const TOKEN_MAC_KEY: &[u8] = b"ever-ops:internal/platform-events";

/// A configured service token, kept only as its MAC.
#[derive(Clone)]
pub struct EventsToken([u8; 32]);

impl std::fmt::Debug for EventsToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("EventsToken(<redacted>)")
    }
}

fn mac() -> Hmac<Sha256> {
    // a fixed-size key always fits HMAC-SHA256
    <Hmac<Sha256> as Mac>::new_from_slice(TOKEN_MAC_KEY).unwrap_or_else(|_| unreachable!())
}

impl EventsToken {
    /// The least length of the token (it is a shared secret between two services).
    pub const MIN_LEN: usize = 32;

    /// From the variable's value.
    ///
    /// # Errors
    /// Shorter than [`Self::MIN_LEN`].
    pub fn parse(raw: &str) -> Result<Self, String> {
        let raw = raw.trim();
        if raw.len() < Self::MIN_LEN {
            return Err(format!("at least {} characters", Self::MIN_LEN));
        }
        let mut m = mac();
        m.update(raw.as_bytes());
        Ok(Self(m.finalize().into_bytes().into()))
    }

    /// Whether `presented` is the token (constant time over the MACs).
    pub(crate) fn matches(&self, presented: &str) -> bool {
        let mut m = mac();
        m.update(presented.as_bytes());
        m.verify_slice(&self.0).is_ok()
    }
}

/// How far a pushed event's `Ever-One-Timestamp` may be from now.
pub const EVENTS_TOLERANCE_SECS: i64 = 300;

/// Who may push Ever One's events (api-spec §8A, provisioning-spec §2A.4): the service token (current and, during a
/// rotation, previous) **and** an Ed25519 signature by one of Ever One's event keys over `"<timestamp>.<body>"` — a
/// leaked token alone cannot forge an event.
#[derive(Clone)]
pub struct EventsAuth {
    tokens: Vec<EventsToken>,
    keys: Vec<[u8; 32]>,
}

impl std::fmt::Debug for EventsAuth {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EventsAuth")
            .field("tokens", &self.tokens.len())
            .field("keys", &self.keys.len())
            .finish()
    }
}

impl EventsAuth {
    /// `EVER_OPS_EVER_ONE_EVENTS_TOKEN` (+ `_TOKEN_PREVIOUS` during a rotation) and `EVER_OPS_EVER_ONE_EVENTS_KEYS` (Ever
    /// One's Ed25519 public keys, base64 of the 32 raw bytes, comma-separated). Both or neither: `None` = no push route.
    ///
    /// # Errors
    /// One without the other, a short token, a key that is not 32 bytes of base64.
    pub fn from_env<S: Source>(env: &Env<S>) -> Result<Option<Self>, ConfigError> {
        let malformed = |name: &str, reason: String| ConfigError::Malformed {
            name: name.to_owned(),
            reason,
        };
        let token = env.optional("EVER_OPS_EVER_ONE_EVENTS_TOKEN")?;
        let keys = env.optional("EVER_OPS_EVER_ONE_EVENTS_KEYS")?;
        let (token, keys) = match (token, keys) {
            (None, None) => return Ok(None),
            (Some(t), Some(k)) => (t, k),
            (Some(_), None) => {
                return Err(ConfigError::Missing(
                    "EVER_OPS_EVER_ONE_EVENTS_KEYS".to_owned(),
                ));
            }
            (None, Some(_)) => {
                return Err(ConfigError::Missing(
                    "EVER_OPS_EVER_ONE_EVENTS_TOKEN".to_owned(),
                ));
            }
        };
        let mut tokens = vec![
            EventsToken::parse(&token)
                .map_err(|r| malformed("EVER_OPS_EVER_ONE_EVENTS_TOKEN", r))?,
        ];
        if let Some(previous) = env.optional("EVER_OPS_EVER_ONE_EVENTS_TOKEN_PREVIOUS")? {
            tokens.push(
                EventsToken::parse(&previous)
                    .map_err(|r| malformed("EVER_OPS_EVER_ONE_EVENTS_TOKEN_PREVIOUS", r))?,
            );
        }
        let mut parsed = Vec::new();
        for k in keys.split(',').map(str::trim).filter(|k| !k.is_empty()) {
            let bytes = base64::engine::general_purpose::STANDARD
                .decode(k)
                .map_err(|e| {
                    malformed("EVER_OPS_EVER_ONE_EVENTS_KEYS", format!("not base64: {e}"))
                })?;
            let key: [u8; 32] = bytes.try_into().map_err(|_| {
                malformed(
                    "EVER_OPS_EVER_ONE_EVENTS_KEYS",
                    "an Ed25519 public key is 32 bytes".to_owned(),
                )
            })?;
            parsed.push(key);
        }
        if parsed.is_empty() {
            return Err(malformed(
                "EVER_OPS_EVER_ONE_EVENTS_KEYS",
                "no key".to_owned(),
            ));
        }
        Ok(Some(Self {
            tokens,
            keys: parsed,
        }))
    }

    /// Whether `presented` is one of the tokens.
    pub(crate) fn token_ok(&self, presented: &str) -> bool {
        // every token is checked, so the time does not tell which one matched
        self.tokens
            .iter()
            .fold(false, |ok, t| t.matches(presented) | ok)
    }

    /// Checks `Ever-One-Timestamp` (± [`EVENTS_TOLERANCE_SECS`]) and `Ever-One-Signature: ed25519=<base64> …` over
    /// `"<timestamp>.<body>"` against every configured key.
    ///
    /// # Errors
    /// What is missing or wrong.
    pub(crate) fn signature_ok(
        &self,
        timestamp: Option<&str>,
        signatures: Option<&str>,
        body: &[u8],
        now: i64,
    ) -> Result<(), &'static str> {
        let ts: i64 = timestamp
            .and_then(|t| t.trim().parse().ok())
            .ok_or("Ever-One-Timestamp missing")?;
        if (now - ts).abs() > EVENTS_TOLERANCE_SECS {
            return Err("Ever-One-Timestamp outside the window");
        }
        let signatures = signatures
            .filter(|s| s.len() <= 1024)
            .ok_or("Ever-One-Signature missing")?;
        let mut message = format!("{ts}.").into_bytes();
        message.extend_from_slice(body);
        for candidate in signatures.split_whitespace().take(4) {
            let Some(b64) = candidate.strip_prefix("ed25519=") else {
                continue;
            };
            let Ok(sig) = base64::engine::general_purpose::STANDARD.decode(b64) else {
                continue;
            };
            for key in &self.keys {
                if ring::signature::UnparsedPublicKey::new(&ring::signature::ED25519, key)
                    .verify(&message, &sig)
                    .is_ok()
                {
                    return Ok(());
                }
            }
        }
        Err("Ever-One-Signature does not verify")
    }
}

/// Resolved once at boot.
#[derive(Debug, Clone)]
pub struct ApiConfig {
    /// `EVER_OPS_MODE`.
    pub mode: Mode,
    /// `EVER_OPS_PUBLIC_URL` — the one public origin of the customer app (sign-in links point here).
    pub public_url: String,
    /// `EVER_OPS_ADMIN_URL` — the staff origin (optional on self-host: then `<public>/admin`).
    pub admin_url: String,
    /// `EVER_OPS_HOOKS_URL`.
    pub hooks_url: String,
    /// `EVER_OPS_BRAND_NAME` (self-host) or "Ever Ops".
    pub brand_name: String,
    /// `EVER_OPS_TRUSTED_PROXY_HOPS`: how many `X-Forwarded-For` hops to trust (the web proxy = 1).
    pub trusted_proxy_hops: usize,
    /// `EVER_OPS_TOTP_KEY`: 32 bytes (hex or base64) sealing TOTP seeds. Required when hosted;
    /// optional on self-host (without it, second factors — and so the provider and staff
    /// surfaces — are unavailable).
    pub totp_key: Option<ever_ops_auth::totp::TotpKey>,
    /// `EVER_OPS_EVER_NOW_URL`: Ever Now's base URL for "List on Ever Now" (`https://now.ever.co`, a
    /// self-hosted Ever Now, or `ever-now-fake` on a local stack).
    pub ever_now_url: Option<String>,
    /// `EVER_OPS_CONNECTORS_KEK`: 32 bytes (64 hex) sealing connector credentials in the database — the
    /// Ever Now workspace credential and its webhook secret. Hosted: from OpenBao through ESO.
    pub connectors_kek: Option<ever_ops_auth::sealed::SealKey>,
    /// `EVER_OPS_WEBHOOKS_ALLOW_HOSTS`: host names (comma-separated) outbound webhooks may reach although they
    /// resolve to internal addresses — a self-hosted instance delivering into its own network. Refused when
    /// hosted (the SSRF guard has no exceptions there).
    pub webhooks_allow_hosts: Vec<String>,
    /// `EVER_OPS_RT_REAUTH_SECS`: how often an open `/rt/sse` stream checks its session and topics again (30).
    pub realtime_reauth_secs: u64,
    /// Who may push Ever One's events to `POST /internal/platform-events` (the service token and Ever One's event
    /// keys). Unset: the route does not exist and the worker's pull by cursor is the only way in.
    pub ever_one_events: Option<EventsAuth>,
}

impl ApiConfig {
    /// Reads the variables; hosted mode requires every public URL, self-host derives the optional
    /// ones from `EVER_OPS_PUBLIC_URL`.
    pub fn from_env<S: Source>(env: &Env<S>) -> Result<Self, ConfigError> {
        let mode: Mode = env.parse_required("EVER_OPS_MODE")?;
        let public_url = env
            .url("EVER_OPS_PUBLIC_URL")?
            .ok_or_else(|| ConfigError::Missing("EVER_OPS_PUBLIC_URL".to_owned()))?;
        let derived = |name: &str, fallback: String| -> Result<String, ConfigError> {
            match (env.url(name)?, mode) {
                (Some(url), _) => Ok(url),
                (None, Mode::Selfhost) => Ok(fallback),
                (None, Mode::Hosted) => Err(ConfigError::Missing(name.to_owned())),
            }
        };
        let admin_url = derived("EVER_OPS_ADMIN_URL", format!("{public_url}/admin"))?;
        let hooks_url = derived("EVER_OPS_HOOKS_URL", public_url.clone())?;
        if mode == Mode::Hosted && !public_url.starts_with("https://") {
            return Err(ConfigError::Malformed {
                name: "EVER_OPS_PUBLIC_URL".to_owned(),
                reason: "hosted mode needs https".to_owned(),
            });
        }
        let brand_name = env
            .optional("EVER_OPS_BRAND_NAME")?
            .unwrap_or_else(|| "Ever Ops".to_owned());
        let trusted_proxy_hops = env.parse_or("EVER_OPS_TRUSTED_PROXY_HOPS", 1_usize)?;
        let totp_key = match (env.optional("EVER_OPS_TOTP_KEY")?, mode) {
            (Some(raw), _) => {
                Some(ever_ops_auth::totp::TotpKey::parse(&raw).map_err(|reason| {
                    ConfigError::Malformed {
                        name: "EVER_OPS_TOTP_KEY".to_owned(),
                        reason,
                    }
                })?)
            }
            (None, Mode::Hosted) => {
                return Err(ConfigError::Missing("EVER_OPS_TOTP_KEY".to_owned()));
            }
            (None, Mode::Selfhost) => None,
        };
        let ever_now_url = env.url("EVER_OPS_EVER_NOW_URL")?;
        // the workspace credential travels as a bearer token: never in clear on a hosted instance
        if mode == Mode::Hosted
            && ever_now_url
                .as_deref()
                .is_some_and(|u| !u.starts_with("https://"))
        {
            return Err(ConfigError::Malformed {
                name: "EVER_OPS_EVER_NOW_URL".to_owned(),
                reason: "hosted mode needs https".to_owned(),
            });
        }
        let connectors_kek = match env.optional("EVER_OPS_CONNECTORS_KEK")? {
            Some(raw) => Some(ever_ops_auth::sealed::SealKey::parse(&raw).map_err(|e| {
                ConfigError::Malformed {
                    name: "EVER_OPS_CONNECTORS_KEK".to_owned(),
                    reason: e.to_string(),
                }
            })?),
            None => None,
        };
        let webhooks_allow_hosts = ever_ops_plugin_webhooks::allow_hosts(
            env.optional("EVER_OPS_WEBHOOKS_ALLOW_HOSTS")?.as_deref(),
        );
        if mode == Mode::Hosted && !webhooks_allow_hosts.is_empty() {
            return Err(ConfigError::Malformed {
                name: "EVER_OPS_WEBHOOKS_ALLOW_HOSTS".to_owned(),
                reason: "a hosted instance makes no exception to the webhook SSRF guard".to_owned(),
            });
        }
        let realtime_reauth_secs = env
            .parse_or(
                "EVER_OPS_RT_REAUTH_SECS",
                ever_ops_realtime::REAUTHORIZE_SECS,
            )?
            .clamp(1, 300);
        let ever_one_events = EventsAuth::from_env(env)?;
        Ok(Self {
            mode,
            public_url,
            admin_url,
            hooks_url,
            brand_name,
            trusted_proxy_hops,
            totp_key,
            ever_now_url,
            connectors_kek,
            webhooks_allow_hosts,
            realtime_reauth_secs,
            ever_one_events,
        })
    }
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
    fn the_events_token_is_kept_as_its_mac_and_compared_whole() {
        assert!(EventsToken::parse("short").is_err());
        let t = EventsToken::parse(&"x".repeat(40)).unwrap_or_else(|e| panic!("{e}"));
        assert!(t.matches(&"x".repeat(40)));
        assert!(!t.matches(&"x".repeat(39)));
        assert!(!t.matches(""));
        assert!(!format!("{t:?}").contains("xxxx"));
    }

    #[test]
    fn events_need_the_token_and_a_signature_by_a_configured_key() {
        use ring::signature::KeyPair as _;
        let rng = ring::rand::SystemRandom::new();
        let pair = |rng: &ring::rand::SystemRandom| {
            let pkcs8 = ring::signature::Ed25519KeyPair::generate_pkcs8(rng)
                .unwrap_or_else(|_| unreachable!());
            ring::signature::Ed25519KeyPair::from_pkcs8(pkcs8.as_ref())
                .unwrap_or_else(|_| unreachable!())
        };
        let key = pair(&rng);
        let public = base64::engine::general_purpose::STANDARD.encode(key.public_key().as_ref());
        let token = "t".repeat(40);
        let previous = "p".repeat(40);
        let auth = EventsAuth::from_env(&env(&[
            ("EVER_OPS_EVER_ONE_EVENTS_TOKEN", &token),
            ("EVER_OPS_EVER_ONE_EVENTS_TOKEN_PREVIOUS", &previous),
            ("EVER_OPS_EVER_ONE_EVENTS_KEYS", &public),
        ]))
        .unwrap_or_else(|e| panic!("{e}"))
        .unwrap_or_else(|| panic!("configured"));
        assert!(auth.token_ok(&token) && auth.token_ok(&previous) && !auth.token_ok("nope"));
        let body = br#"{"id":"evt"}"#;
        let now = 1_800_000_000;
        let mut msg = format!("{now}.").into_bytes();
        msg.extend_from_slice(body);
        let sig = format!(
            "ed25519={}",
            base64::engine::general_purpose::STANDARD.encode(key.sign(&msg).as_ref())
        );
        let ts = now.to_string();
        assert_eq!(auth.signature_ok(Some(&ts), Some(&sig), body, now), Ok(()));
        // controls: another body, a stale timestamp, no signature, another key
        assert!(
            auth.signature_ok(Some(&ts), Some(&sig), br#"{"id":"evu"}"#, now)
                .is_err()
        );
        assert!(
            auth.signature_ok(Some(&ts), Some(&sig), body, now + 301)
                .is_err()
        );
        assert!(auth.signature_ok(Some(&ts), None, body, now).is_err());
        let forged = format!(
            "ed25519={}",
            base64::engine::general_purpose::STANDARD.encode(pair(&rng).sign(&msg).as_ref())
        );
        assert!(
            auth.signature_ok(Some(&ts), Some(&forged), body, now)
                .is_err()
        );
        // one without the other is a boot error; neither is "no push route"
        assert!(EventsAuth::from_env(&env(&[("EVER_OPS_EVER_ONE_EVENTS_TOKEN", &token)])).is_err());
        assert!(EventsAuth::from_env(&env(&[("EVER_OPS_EVER_ONE_EVENTS_KEYS", &public)])).is_err());
        assert!(matches!(EventsAuth::from_env(&env(&[])), Ok(None)));
        assert!(
            EventsAuth::from_env(&env(&[
                ("EVER_OPS_EVER_ONE_EVENTS_TOKEN", &token),
                ("EVER_OPS_EVER_ONE_EVENTS_KEYS", "c2hvcnQ="),
            ]))
            .is_err()
        );
    }

    #[test]
    fn selfhost_derives_urls_hosted_requires_them() {
        let selfhost = ApiConfig::from_env(&env(&[
            ("EVER_OPS_MODE", "selfhost"),
            ("EVER_OPS_PUBLIC_URL", "http://localhost:3000/"),
        ]));
        let cfg = selfhost.unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(cfg.admin_url, "http://localhost:3000/admin");
        assert_eq!(cfg.brand_name, "Ever Ops");
        assert!(
            cfg.totp_key.is_none(),
            "self-host may run without second factors"
        );
        let hosted = ApiConfig::from_env(&env(&[
            ("EVER_OPS_MODE", "hosted"),
            ("EVER_OPS_PUBLIC_URL", "https://ops-app-dev.ever.co"),
        ]));
        assert!(matches!(hosted, Err(ConfigError::Missing(_))));
        let no_totp = ApiConfig::from_env(&env(&[
            ("EVER_OPS_MODE", "hosted"),
            ("EVER_OPS_PUBLIC_URL", "https://ops-app-dev.ever.co"),
            ("EVER_OPS_ADMIN_URL", "https://ops-admin-dev.ever.co"),
            ("EVER_OPS_HOOKS_URL", "https://ops-hooks-dev.ever.co"),
        ]));
        assert!(matches!(no_totp, Err(ConfigError::Missing(ref v)) if v == "EVER_OPS_TOTP_KEY"));
        let bad_totp = ApiConfig::from_env(&env(&[
            ("EVER_OPS_MODE", "selfhost"),
            ("EVER_OPS_PUBLIC_URL", "http://localhost:3000"),
            ("EVER_OPS_TOTP_KEY", "too-short"),
        ]));
        assert!(matches!(bad_totp, Err(ConfigError::Malformed { .. })));
        let insecure = ApiConfig::from_env(&env(&[
            ("EVER_OPS_MODE", "hosted"),
            ("EVER_OPS_PUBLIC_URL", "http://ops-app-dev.ever.co"),
            ("EVER_OPS_ADMIN_URL", "https://ops-admin-dev.ever.co"),
            ("EVER_OPS_HOOKS_URL", "https://ops-hooks-dev.ever.co"),
        ]));
        assert!(matches!(insecure, Err(ConfigError::Malformed { .. })));
    }
}
