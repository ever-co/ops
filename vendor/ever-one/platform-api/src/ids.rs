//! Identifiers and labels (spec 014 decision 14; provisioning spec §1).
//!
//! The caller's ids (`tenant_id`, `client_id`, `instance_id`, `group_id`) are opaque to Ever One:
//! `[A-Za-z0-9._-]{1,64}`, so Ever Ops's `UUIDv7` and the `ins_<ULID>` form both pass. Ever One mints its
//! own (`mch_`, `pjob_`, `bat_`, `exp_`, `hnd_`, `kill_`, `cap_` + a lowercase ULID).

use std::collections::BTreeMap;

/// The longest caller id.
pub const MAX_ID_LEN: usize = 64;
/// At most this many labels on a machine (PS §1).
pub const MAX_LABELS: usize = 8;

/// Whether `id` is a valid caller id: `[A-Za-z0-9._-]{1,64}`.
#[must_use]
pub fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= MAX_ID_LEN
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

/// Whether `key` is a valid label key: `[a-z0-9_-]{1,40}` starting with a letter.
#[must_use]
pub fn valid_label_key(key: &str) -> bool {
    let bytes = key.as_bytes();
    !bytes.is_empty()
        && bytes.len() <= 40
        && bytes[0].is_ascii_lowercase()
        && bytes
            .iter()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'-'))
}

/// Whether `value` is a valid label value: `[A-Za-z0-9._-]{0,63}`.
#[must_use]
pub fn valid_label_value(value: &str) -> bool {
    value.len() <= 63
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

/// Checks a label map (at most [`MAX_LABELS`], valid keys and values; `null` values allowed).
///
/// # Errors
/// What is wrong, for a `422 invalid_request`.
pub fn check_labels(labels: &BTreeMap<String, Option<String>>) -> Result<(), String> {
    if labels.len() > MAX_LABELS {
        return Err(format!("at most {MAX_LABELS} labels"));
    }
    for (key, value) in labels {
        if !valid_label_key(key) {
            return Err(format!(
                "label key `{key}` must match [a-z][a-z0-9_-]{{0,39}}"
            ));
        }
        if let Some(value) = value
            && !valid_label_value(value)
        {
            return Err(format!("label `{key}` must match [A-Za-z0-9._-]{{0,63}}"));
        }
    }
    Ok(())
}

/// Whether `name` is a slug (`[a-z0-9-]{1,64}` starting with a letter): target slugs, regions,
/// residency codes, backend names.
#[must_use]
pub fn valid_slug(name: &str) -> bool {
    let bytes = name.as_bytes();
    !bytes.is_empty()
        && bytes.len() <= 64
        && bytes[0].is_ascii_lowercase()
        && bytes
            .iter()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'-')
}

/// A fresh Ever One id: `<prefix>_<lowercase ULID>`.
#[must_use]
pub fn mint(prefix: &str) -> String {
    format!("{prefix}_{}", ulid::Ulid::new().to_string().to_lowercase())
}

/// The idempotency key rule (PS §2A.2): 1–64 printable ASCII characters.
#[must_use]
pub fn valid_idempotency_key(key: &str) -> bool {
    !key.is_empty() && key.len() <= 64 && key.bytes().all(|b| (0x21..=0x7e).contains(&b))
}

/// The request hash idempotency compares: `sha256(method \n path \n body)`, hex.
#[must_use]
pub fn request_hash(method: &str, path: &str, body: &[u8]) -> String {
    use sha2::Digest as _;
    let mut hasher = sha2::Sha256::new();
    hasher.update(method.as_bytes());
    hasher.update(b"\n");
    hasher.update(path.as_bytes());
    hasher.update(b"\n");
    hasher.update(body);
    hex::encode(hasher.finalize())
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::{
        check_labels, mint, request_hash, valid_id, valid_idempotency_key, valid_label_key,
        valid_slug,
    };

    #[test]
    fn caller_ids_are_opaque_but_bounded() {
        assert!(valid_id("0192f4a0-7c3e-7d2a-9b1e-3c5d8e2f4a61"), "UUIDv7");
        assert!(valid_id("ins_01JBX9W3R8Q2V6T4M1N0P5K7AZ"), "ins_ + ULID");
        assert!(!valid_id(""));
        assert!(!valid_id(&"a".repeat(65)));
        assert!(!valid_id("a/b"), "no path separators");
        assert!(!valid_id("a b"));
    }

    #[test]
    fn labels_follow_ps_1() {
        let mut labels = BTreeMap::new();
        labels.insert("engagement".to_owned(), Some("01jd".to_owned()));
        labels.insert("team_engagement".to_owned(), None);
        assert!(check_labels(&labels).is_ok());
        labels.insert("Bad".to_owned(), None);
        assert!(check_labels(&labels).is_err());
        assert!(!valid_label_key("1abc"));
        let many: BTreeMap<String, Option<String>> =
            (0..9).map(|i| (format!("k{i}"), None)).collect();
        assert!(check_labels(&many).is_err(), "at most 8");
    }

    #[test]
    fn minted_ids_carry_their_prefix_and_slugs_are_strict() {
        let id = mint("mch");
        assert!(id.starts_with("mch_") && id.len() == 30, "{id}");
        assert!(valid_slug("hetzner-eu"));
        assert!(!valid_slug("Hetzner"));
        assert!(valid_idempotency_key("job_1.step-2"));
        assert!(!valid_idempotency_key("has space"));
        assert!(!valid_idempotency_key(&"k".repeat(65)));
        assert_ne!(
            request_hash("PUT", "/a", b"{}"),
            request_hash("PUT", "/b", b"{}")
        );
    }
}
