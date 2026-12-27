// SPDX-License-Identifier: Apache-2.0
//! Known-bad fixture: a query on a tenant table that names no tenant key.
pub const LEAK: &str = "SELECT user_id FROM memberships WHERE user_id = $1";
