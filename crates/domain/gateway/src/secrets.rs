// SPDX-License-Identifier: Apache-2.0
//! Connector credentials at rest (connector-gateway-spec §3.3; one model: ciphertext in the database under the
//! connectors key, `EVER_OPS_CONNECTORS_KEK`, held in OpenBao and never written anywhere).
//!
//! - **A connection's credential** (`connection_secrets`): a random data key per row seals the credential
//!   (XChaCha20-Poly1305) bound to `connection id | tool | owning provider`; the data key is sealed under the connectors
//!   key (`wrapped_dek`) bound to the connection id. A ciphertext copied to another connection — or to another
//!   provider's branded connection — does not open.
//! - **An app's credentials** (`provider_apps.secrets_*`): its `AppSecrets` JSON sealed under the connectors key, bound
//!   to `tool | app_key`.
//!
//! Plaintext never reaches a log, a trace, a metric label, `gw_events`, an API answer or a machine.

use ever_ops_auth::sealed::{SealKey, Sealed};
use ever_ops_connector_api::plugin::{AppSecrets, Secret};
use rand::RngCore as _;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// The connectors key's version (`connection_secrets.kek_version`); rotation adds a version and a rewrap pass.
pub const KEK_VERSION: i32 = 1;

/// Failures to seal or open.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SecretError {
    /// The ciphertext does not open (wrong key, owner or purpose, or tampered).
    #[error("cannot open the credential")]
    Open,
    /// Sealing failed.
    #[error("cannot seal the credential")]
    Seal,
}

/// What `connection_secrets` stores (hex text in `ciphertext` / `nonce` / `wrapped_dek` as bytes of UTF-8).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SealedCredential {
    /// The credential under the data key.
    pub sealed: Sealed,
    /// The data key under the connectors key (`nonce:ct`).
    pub wrapped_dek: String,
}

/// A connection's credential bundle (the access token, a refresh token and its expiry).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Credential {
    /// The access credential.
    pub access: Secret,
    /// A refresh token.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refresh: Option<Secret>,
}

fn credential_aad(connection: Uuid, tool: &str, owner: Option<Uuid>) -> Vec<u8> {
    format!(
        "ever-ops:connection:{connection}|{tool}|{}",
        owner.map(|o| o.to_string()).unwrap_or_default()
    )
    .into_bytes()
}

fn dek_aad(connection: Uuid) -> Vec<u8> {
    format!("ever-ops:dek:{connection}").into_bytes()
}

/// Seals a connection's credential.
///
/// # Errors
/// [`SecretError::Seal`].
pub fn seal_credential(
    kek: &SealKey,
    connection: Uuid,
    tool: &str,
    owner: Option<Uuid>,
    credential: &Credential,
) -> Result<SealedCredential, SecretError> {
    let mut dek = [0u8; 32];
    rand::rng().fill_bytes(&mut dek);
    let dek_hex = hex::encode(dek);
    let data_key = SealKey::parse(&dek_hex).map_err(|_| SecretError::Seal)?;
    let plain = serde_json::to_vec(credential).map_err(|_| SecretError::Seal)?;
    let sealed = data_key
        .seal(&credential_aad(connection, tool, owner), &plain)
        .map_err(|_| SecretError::Seal)?;
    let wrapped = kek
        .seal(&dek_aad(connection), dek_hex.as_bytes())
        .map_err(|_| SecretError::Seal)?;
    Ok(SealedCredential {
        sealed,
        wrapped_dek: format!("{}:{}", wrapped.nonce, wrapped.ct),
    })
}

/// Opens a connection's credential.
///
/// # Errors
/// [`SecretError::Open`] — another connection's or provider's ciphertext, a wrong key, tampering.
pub fn open_credential(
    kek: &SealKey,
    connection: Uuid,
    tool: &str,
    owner: Option<Uuid>,
    stored: &SealedCredential,
) -> Result<Credential, SecretError> {
    let (nonce, ct) = stored
        .wrapped_dek
        .split_once(':')
        .ok_or(SecretError::Open)?;
    let dek = kek
        .open(
            &dek_aad(connection),
            &Sealed {
                ct: ct.to_owned(),
                nonce: nonce.to_owned(),
            },
        )
        .map_err(|_| SecretError::Open)?;
    let data_key = SealKey::parse(std::str::from_utf8(&dek).map_err(|_| SecretError::Open)?)
        .map_err(|_| SecretError::Open)?;
    let plain = data_key
        .open(&credential_aad(connection, tool, owner), &stored.sealed)
        .map_err(|_| SecretError::Open)?;
    serde_json::from_slice(&plain).map_err(|_| SecretError::Open)
}

fn app_aad(tool: &str, app_key: &str) -> Vec<u8> {
    format!("ever-ops:app:{tool}|{app_key}").into_bytes()
}

/// Seals an app's credentials.
///
/// # Errors
/// [`SecretError::Seal`].
pub fn seal_app(
    kek: &SealKey,
    tool: &str,
    app_key: &str,
    secrets: &AppSecrets,
) -> Result<Sealed, SecretError> {
    let plain = serde_json::to_vec(secrets).map_err(|_| SecretError::Seal)?;
    kek.seal(&app_aad(tool, app_key), &plain)
        .map_err(|_| SecretError::Seal)
}

/// Opens an app's credentials.
///
/// # Errors
/// [`SecretError::Open`].
pub fn open_app(
    kek: &SealKey,
    tool: &str,
    app_key: &str,
    sealed: &Sealed,
) -> Result<AppSecrets, SecretError> {
    let plain = kek
        .open(&app_aad(tool, app_key), sealed)
        .map_err(|_| SecretError::Open)?;
    serde_json::from_slice(&plain).map_err(|_| SecretError::Open)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kek() -> SealKey {
        SealKey::parse(&"42".repeat(32)).unwrap_or_else(|_| unreachable!())
    }

    #[test]
    fn a_credential_opens_only_for_its_connection_tool_and_owner() {
        let (a, b) = (Uuid::now_v7(), Uuid::now_v7());
        let owner = Some(Uuid::now_v7());
        let cred = Credential {
            access: Secret::new("lin_oauth_secret_token"),
            refresh: None,
        };
        let s =
            seal_credential(&kek(), a, "linear", owner, &cred).unwrap_or_else(|e| panic!("{e}"));
        assert!(!s.sealed.ct.contains("lin_oauth") && !s.wrapped_dek.contains("lin_oauth"));
        assert_eq!(open_credential(&kek(), a, "linear", owner, &s), Ok(cred));
        // controls: another connection, another tool, another provider, another key
        assert!(open_credential(&kek(), b, "linear", owner, &s).is_err());
        assert!(open_credential(&kek(), a, "slack", owner, &s).is_err());
        assert!(open_credential(&kek(), a, "linear", Some(Uuid::now_v7()), &s).is_err());
        let other = SealKey::parse(&"43".repeat(32)).unwrap_or_else(|_| unreachable!());
        assert!(open_credential(&other, a, "linear", owner, &s).is_err());
    }

    #[test]
    fn app_secrets_round_trip_bound_to_their_app() {
        let secrets = AppSecrets {
            webhook_secret: Some(Secret::new("lin_wh_secret")),
            client_id: Some("client".into()),
            ..AppSecrets::default()
        };
        let s = seal_app(&kek(), "linear", "jolt-crane-ever", &secrets)
            .unwrap_or_else(|e| panic!("{e}"));
        assert!(!s.ct.contains("lin_wh"));
        assert_eq!(
            open_app(&kek(), "linear", "jolt-crane-ever", &s),
            Ok(secrets)
        );
        assert!(open_app(&kek(), "linear", "keel-ever", &s).is_err());
        assert!(open_app(&kek(), "github", "jolt-crane-ever", &s).is_err());
    }
}
