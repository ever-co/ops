// SPDX-License-Identifier: Apache-2.0
//! Identifiers: UUIDv7 everywhere, bare on the wire (no prefixes; data-model D3).

use uuid::Uuid;

/// A new time-ordered id (UUIDv7).
#[must_use]
pub fn new_id() -> Uuid {
    Uuid::now_v7()
}

#[cfg(test)]
mod tests {
    #[test]
    fn ids_are_v7_and_ordered() {
        let a = super::new_id();
        let b = super::new_id();
        assert_eq!(a.get_version_num(), 7);
        assert!(a <= b);
    }
}
