// SPDX-License-Identifier: Apache-2.0
//! Connector secrets sealed in the database ("connector tokens = ciphertext in the
//! DB under a KEK from OpenBao — a single model"): XChaCha20-Poly1305 under `EVER_OPS_CONNECTORS_KEK`
//! (32 bytes, hex), a random 24-byte nonce per seal, and associated data that binds the ciphertext to
//! its owner and purpose (a sealed credential copied to another provider's row does not open).
//!
//! Used for the Ever Now seller-workspace credential and its webhook signing secret
//! (`provider_integrations`, kind `ever_now`). The KEK itself comes from the environment (hosted:
//! OpenBao through ESO); it is never stored.

use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use rand::RngCore as _;

/// Sealing failures.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SealError {
    /// The key is not 64 hex characters.
    #[error("the key must be 32 bytes as 64 hex characters")]
    Key,
    /// Encryption failed.
    #[error("cannot seal")]
    Seal,
    /// Wrong key, wrong owner / purpose, or a tampered ciphertext.
    #[error("cannot open the sealed value (wrong key, owner or purpose, or tampered)")]
    Open,
}

/// The key-encryption key.
#[derive(Clone)]
pub struct SealKey([u8; 32]);

impl std::fmt::Debug for SealKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SealKey(<redacted>)")
    }
}

/// A sealed value as stored (`ct` and `nonce` hex).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Sealed {
    /// Ciphertext + tag, hex.
    pub ct: String,
    /// The 24-byte nonce, hex.
    pub nonce: String,
}

impl SealKey {
    /// Parses 64 hex characters.
    ///
    /// # Errors
    /// [`SealError::Key`].
    pub fn parse(raw: &str) -> Result<Self, SealError> {
        let bytes = hex::decode(raw.trim()).map_err(|_| SealError::Key)?;
        let key: [u8; 32] = bytes.try_into().map_err(|_| SealError::Key)?;
        Ok(Self(key))
    }

    /// A key from 32 raw bytes (a derived key, e.g. the OIDC state key of [`crate::oidc`]).
    #[must_use]
    pub const fn from_bytes(key: [u8; 32]) -> Self {
        Self(key)
    }

    fn cipher(&self) -> XChaCha20Poly1305 {
        XChaCha20Poly1305::new((&self.0).into())
    }

    /// Seals `plain`, bound to `aad` (owner and purpose).
    ///
    /// # Errors
    /// [`SealError::Seal`].
    pub fn seal(&self, aad: &[u8], plain: &[u8]) -> Result<Sealed, SealError> {
        let mut nonce = [0u8; 24];
        rand::rng().fill_bytes(&mut nonce);
        let ct = self
            .cipher()
            .encrypt(&XNonce::from(nonce), Payload { msg: plain, aad })
            .map_err(|_| SealError::Seal)?;
        Ok(Sealed {
            ct: hex::encode(ct),
            nonce: hex::encode(nonce),
        })
    }

    /// Opens a sealed value bound to `aad`.
    ///
    /// # Errors
    /// [`SealError::Open`].
    pub fn open(&self, aad: &[u8], sealed: &Sealed) -> Result<Vec<u8>, SealError> {
        let ct = hex::decode(&sealed.ct).map_err(|_| SealError::Open)?;
        let nonce: [u8; 24] = hex::decode(&sealed.nonce)
            .ok()
            .and_then(|n| n.try_into().ok())
            .ok_or(SealError::Open)?;
        self.cipher()
            .decrypt(&XNonce::from(nonce), Payload { msg: &ct, aad })
            .map_err(|_| SealError::Open)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_and_controls() {
        let k = SealKey::parse(&"11".repeat(32)).unwrap_or_else(|_| unreachable!());
        let s = k
            .seal(b"provider:a|ever_now.credential", b"ever_now_ws_secret")
            .unwrap_or_else(|_| unreachable!());
        assert!(!s.ct.contains("ever_now_ws"));
        assert_eq!(
            k.open(b"provider:a|ever_now.credential", &s),
            Ok(b"ever_now_ws_secret".to_vec())
        );
        // another owner, another key, a tampered ciphertext: refused
        assert_eq!(
            k.open(b"provider:b|ever_now.credential", &s),
            Err(SealError::Open)
        );
        let other = SealKey::parse(&"22".repeat(32)).unwrap_or_else(|_| unreachable!());
        assert_eq!(
            other.open(b"provider:a|ever_now.credential", &s),
            Err(SealError::Open)
        );
        let mut bad = s.clone();
        bad.ct
            .replace_range(0..2, if s.ct.starts_with("00") { "01" } else { "00" });
        assert_eq!(
            k.open(b"provider:a|ever_now.credential", &bad),
            Err(SealError::Open)
        );
        assert_eq!(SealKey::parse("abc").err(), Some(SealError::Key));
    }
}
