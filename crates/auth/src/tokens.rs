// SPDX-License-Identifier: Apache-2.0
//! Opaque bearer tokens: 256 random bits, base64url, a readable prefix; stored as SHA-256 only.

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use rand::RngCore as _;
use sha2::{Digest, Sha256};

/// Prefix of magic-link tokens.
pub const MAGIC_LINK_PREFIX: &str = "ops_ml_";
/// Prefix of session tokens.
pub const SESSION_PREFIX: &str = "ops_sess_";

/// A freshly minted token: the raw value (shown once) and its hash (stored).
#[derive(Debug, Clone)]
pub struct Token {
    /// The raw token.
    pub raw: String,
    /// SHA-256 of the raw token.
    pub sha256: [u8; 32],
}

impl Token {
    /// Mints a token with `prefix`.
    #[must_use]
    pub fn new(prefix: &str) -> Self {
        let mut bytes = [0_u8; 32];
        rand::rng().fill_bytes(&mut bytes);
        let raw = format!("{prefix}{}", URL_SAFE_NO_PAD.encode(bytes));
        let sha256 = sha256(&raw);
        Self { raw, sha256 }
    }
}

/// SHA-256 of a raw token.
#[must_use]
pub fn sha256(raw: &str) -> [u8; 32] {
    Sha256::digest(raw.as_bytes()).into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_are_unique_prefixed_and_hashed() {
        let a = Token::new(SESSION_PREFIX);
        let b = Token::new(SESSION_PREFIX);
        assert_ne!(a.raw, b.raw);
        assert!(a.raw.starts_with(SESSION_PREFIX));
        assert_eq!(a.raw.len(), SESSION_PREFIX.len() + 43);
        assert_eq!(sha256(&a.raw), a.sha256);
    }
}
