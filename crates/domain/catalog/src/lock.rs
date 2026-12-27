// SPDX-License-Identifier: Apache-2.0
//! `agent.lock.json` — what Ever Ops imports from an agent repo (agent-repo-spec §9.2; the template's
//! `schema/README.md`, "copy-in note for Ever Ops"): the manifest with every default filled, plus
//! `managed` (the wire name of the operated / automated flag), features, the runtime digest,
//! skills, MCP pins and prompts. Raw `agent.toml` is never imported.
//!
//! [`parse`] checks the lock's own shape (lock and schema versions, release id = `<slug>@<version>`,
//! `managed` = `agent.mode == "operated"`) and validates its `manifest` against the vendored
//! `agent.v1.json` (`schema/SOURCE.md`, tag `kit-v0.3.0`). The registry-side V-rules that need Ever Ops's
//! own data (provider match, certified operators) are checked by the importer against the database.
//!
//! **No price enters Ever Ops (Now-vs-Ops):** the manifest's `pricing.rate_cents` is the provider's listing
//! *proposal* for Ever Now; [`ParsedLock::stored_manifest`] drops every price-like key of `pricing`
//! before the manifest is stored on `agent_releases`.

use std::sync::OnceLock;

use serde::Deserialize;
use serde_json::Value;
use sha2::{Digest, Sha256};

/// The vendored manifest schema (`ever-works/agent-template` `schema/agent.v1.json` at `kit-v0.3.0`).
pub const SCHEMA: &str = include_str!("../schema/agent.v1.json");

/// SHA-256 of [`SCHEMA`] as vendored (`schema/SOURCE.md`); a unit test keeps the copy byte-identical.
pub const SCHEMA_SHA256: &str = "13306bbe489e501e31c389ebe25d195d5d9681dd21ca9fe22f71c625aabe66e4";

/// Keys of the manifest's `pricing` table that name a price: dropped before storage.
const PRICE_KEYS: [&str; 4] = ["rate_cents", "currency", "ladder", "min_block_hours"];

/// Why a lock file is refused.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum LockError {
    /// Not JSON, or not the lock's shape.
    #[error("agent.lock.json is not a lock file: {0}")]
    Shape(String),
    /// A lock or schema version this Ever Ops does not read.
    #[error("unsupported {0} {1} (this Ever Ops reads lock_version 1, schema_version 1)")]
    Version(&'static str, i64),
    /// The manifest violates `agent.v1.json`.
    #[error("the manifest violates agent.v1.json: {}", .0.join("; "))]
    Schema(Vec<String>),
    /// The lock contradicts itself (release id, managed flag …).
    #[error("{0}")]
    Inconsistent(String),
}

#[derive(Debug, Deserialize)]
struct RawLock {
    lock_version: i64,
    schema_version: i64,
    #[serde(default)]
    kit_version: Option<String>,
    provider: String,
    managed: bool,
    #[serde(default)]
    features: Vec<String>,
    release: RawRelease,
    manifest: Value,
    #[serde(default)]
    manifest_sha256: Option<String>,
}

#[derive(Debug, Deserialize)]
struct RawRelease {
    id: String,
    channel: String,
    #[serde(default)]
    runtime_digest: Option<String>,
    #[serde(default)]
    min_image: Option<String>,
}

/// A lock that passed [`parse`].
#[derive(Debug, Clone, PartialEq)]
pub struct ParsedLock {
    /// The provider the manifest names (`agent.provider`).
    pub provider: String,
    /// The agent's slug.
    pub slug: String,
    /// The release version (`x.y.z` or `x.y.z-pre`).
    pub version: String,
    /// `dev` | `stage` | `stable`.
    pub channel: String,
    /// `true` = operated (`agent.mode = "operated"`), `false` = automated.
    pub managed: bool,
    /// The kit that wrote the lock.
    pub kit_version: Option<String>,
    /// Feature flags of the manifest (agent-repo-spec §10.2).
    pub features: Vec<String>,
    /// The runtime digest of the release.
    pub runtime_digest: Option<String>,
    /// The minimum base image (`2026.10`).
    pub min_image: Option<String>,
    /// `manifest_sha256` as the kit computed it.
    pub manifest_sha256: Option<String>,
    /// SHA-256 of the lock file's bytes.
    pub lock_sha256: String,
    /// The validated manifest (as in the lock).
    pub manifest: Value,
}

fn validator() -> Result<&'static jsonschema::Validator, LockError> {
    static VALIDATOR: OnceLock<Result<jsonschema::Validator, String>> = OnceLock::new();
    VALIDATOR
        .get_or_init(|| {
            let schema: Value = serde_json::from_str(SCHEMA).map_err(|e| e.to_string())?;
            jsonschema::draft202012::options()
                .should_validate_formats(true)
                .build(&schema)
                .map_err(|e| e.to_string())
        })
        .as_ref()
        .map_err(|e| LockError::Shape(format!("the vendored schema does not compile: {e}")))
}

fn str_at<'a>(v: &'a Value, path: &str) -> Option<&'a str> {
    v.pointer(path).and_then(Value::as_str)
}

/// Parses and validates the bytes of an `agent.lock.json`.
///
/// # Errors
/// [`LockError`] naming the first problem class found (every schema violation is listed).
pub fn parse(bytes: &[u8]) -> Result<ParsedLock, LockError> {
    let raw: RawLock =
        serde_json::from_slice(bytes).map_err(|e| LockError::Shape(e.to_string()))?;
    if raw.lock_version != 1 {
        return Err(LockError::Version("lock_version", raw.lock_version));
    }
    if raw.schema_version != 1 {
        return Err(LockError::Version("schema_version", raw.schema_version));
    }
    let mut errors: Vec<String> = validator()?
        .iter_errors(&raw.manifest)
        .map(|e| {
            let at = e.instance_path().to_string();
            format!("{} at {}", e, if at.is_empty() { "/" } else { at.as_str() })
        })
        .collect();
    if !errors.is_empty() {
        errors.sort();
        errors.dedup();
        return Err(LockError::Schema(errors));
    }
    let m = &raw.manifest;
    let slug = str_at(m, "/agent/slug").unwrap_or_default().to_owned();
    let version = str_at(m, "/release/version").unwrap_or_default().to_owned();
    let mode = str_at(m, "/agent/mode").unwrap_or("operated");
    let manifest_provider = str_at(m, "/agent/provider").unwrap_or_default();
    if raw.provider != manifest_provider {
        return Err(LockError::Inconsistent(format!(
            "lock provider `{}` differs from the manifest's agent.provider `{manifest_provider}`",
            raw.provider
        )));
    }
    if raw.release.id != format!("{slug}@{version}") {
        return Err(LockError::Inconsistent(format!(
            "release.id `{}` is not `{slug}@{version}`",
            raw.release.id
        )));
    }
    let manifest_channel = str_at(m, "/release/channel").unwrap_or("stable");
    if raw.release.channel != manifest_channel {
        return Err(LockError::Inconsistent(format!(
            "release.channel `{}` differs from the manifest's `{manifest_channel}`",
            raw.release.channel
        )));
    }
    if raw.managed != (mode == "operated") {
        return Err(LockError::Inconsistent(format!(
            "managed = {} contradicts agent.mode = `{mode}` (managed is the wire name of operated)",
            raw.managed
        )));
    }
    Ok(ParsedLock {
        provider: raw.provider,
        slug,
        version,
        channel: raw.release.channel,
        managed: raw.managed,
        kit_version: raw.kit_version,
        features: raw.features,
        runtime_digest: raw.release.runtime_digest,
        min_image: raw.release.min_image,
        manifest_sha256: raw.manifest_sha256,
        lock_sha256: hex::encode(Sha256::digest(bytes)),
        manifest: raw.manifest,
    })
}

impl ParsedLock {
    /// The manifest as Ever Ops stores it on `agent_releases.manifest`: the lock's manifest without the
    /// listing *proposal* (`pricing.rate_cents` and its currency / ladder / block size) — prices are
    /// Ever Now's and enter Ever Ops only through the mirror, with `read_at` (Now-vs-Ops, M9).
    #[must_use]
    pub fn stored_manifest(&self) -> Value {
        let mut m = self.manifest.clone();
        if let Some(pricing) = m.get_mut("pricing").and_then(Value::as_object_mut) {
            for key in PRICE_KEYS {
                pricing.remove(key);
            }
        }
        m
    }

    /// The agent's operator handles in the manifest (`rhea.s`), as catalogue person slugs
    /// (`rhea-s`): the manifest's handle syntax allows dots, catalogue slugs do not.
    #[must_use]
    pub fn operator_slugs(&self) -> Vec<String> {
        let mut out: Vec<String> = self
            .manifest
            .pointer("/operators/certified")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(|h| h.replace(['.', '_'], "-"))
            .collect();
        out.sort();
        out.dedup();
        out
    }

    /// The manifest's runtimes (`runtime.supported`) and default runtime.
    #[must_use]
    pub fn runtimes(&self) -> (Vec<String>, Option<String>) {
        let supported = self
            .manifest
            .pointer("/runtime/supported")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(ToOwned::to_owned)
            .collect();
        let default = str_at(&self.manifest, "/runtime/default").map(ToOwned::to_owned);
        (supported, default)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vendored_schema_is_byte_identical() {
        assert_eq!(
            hex::encode(Sha256::digest(SCHEMA.as_bytes())),
            SCHEMA_SHA256
        );
        assert!(validator().is_ok(), "the vendored schema compiles");
    }

    #[test]
    fn garbage_and_versions_are_refused() {
        assert!(matches!(parse(b"{}"), Err(LockError::Shape(_))));
        let lock = serde_json::json!({
            "lock_version": 2, "schema_version": 1, "provider": "p", "managed": true,
            "release": {"id": "a-b@1.0.0", "channel": "stable"}, "manifest": {}
        });
        assert_eq!(
            parse(lock.to_string().as_bytes()),
            Err(LockError::Version("lock_version", 2))
        );
    }

    #[test]
    fn a_manifest_off_the_schema_is_refused() {
        let lock = serde_json::json!({
            "lock_version": 1, "schema_version": 1, "provider": "p", "managed": true,
            "release": {"id": "a-b@1.0.0", "channel": "stable"}, "manifest": {"schema_version": 1}
        });
        assert!(matches!(
            parse(lock.to_string().as_bytes()),
            Err(LockError::Schema(_))
        ));
    }
}
