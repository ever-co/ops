// SPDX-License-Identifier: Apache-2.0
//! Who is calling, and which tenants they may see.
//!
//! Two tenancy keys (data-model D5): customer organizations (`org_id`) and providers
//! (`provider_id`). The API sets them per transaction as `app.org_ids` / `app.provider_ids`, and
//! row-level security enforces them as the second line of defence.
//!
//! **One surface, one kind of tenant (security-spec §6.2.4).** A person may be a customer member
//! and a provider member at once, but a request acts on one surface: a `/v1/client/*` request
//! carries only customer organizations ([`TenantScope::customer`]); a `/v1/provider/{p}/*`
//! request carries exactly the one provider of its path ([`TenantScope::provider`]) — so a
//! provider's rows never leak into a customer view through the same person, and a person in two
//! providers sees one at a time.

use serde::Serialize;
use uuid::Uuid;

/// The tenants a request may touch.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct TenantScope {
    /// Customer organizations the caller is a member of.
    pub org_ids: Vec<Uuid>,
    /// Providers (agencies) the caller is a member of.
    pub provider_ids: Vec<Uuid>,
}

impl TenantScope {
    /// Renders a list as a Postgres array literal (`{a,b}`) for `set_config`.
    #[must_use]
    pub fn pg_array(ids: &[Uuid]) -> String {
        let inner: Vec<String> = ids.iter().map(Uuid::to_string).collect();
        format!("{{{}}}", inner.join(","))
    }

    /// A customer-surface scope: these organizations, no provider.
    #[must_use]
    pub fn customer(org_ids: Vec<Uuid>) -> Self {
        Self {
            org_ids,
            provider_ids: Vec::new(),
        }
    }

    /// A provider-surface scope: exactly one provider, no customer organization.
    #[must_use]
    pub fn provider(provider_id: Uuid) -> Self {
        Self {
            org_ids: Vec::new(),
            provider_ids: vec![provider_id],
        }
    }

    /// No tenant at all (public reads: only what row-level security shows everybody).
    #[must_use]
    pub fn public() -> Self {
        Self::default()
    }
}

/// A membership of a customer organization.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct OrgRole {
    /// The organization.
    pub org_id: Uuid,
    /// `owner` | `member` | `viewer` | `staff`.
    pub role: String,
}

/// One role of a provider membership (a member may hold several roles in one provider).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ProviderRole {
    /// The provider.
    pub provider_id: Uuid,
    /// `provider_owner` | `provider_admin` | `operator` | `provider_billing`.
    pub role: String,
    /// An operator in training (a flag, not a fifth role).
    pub supervised: bool,
}

/// A signed-in person.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Principal {
    /// `users.id`.
    pub user_id: Uuid,
    /// The verified e-mail.
    pub email: String,
    /// Display name.
    pub display_name: String,
    /// Every tenant this person belongs to (the union; a request narrows it to one surface).
    pub scope: TenantScope,
    /// Ever Ops staff scopes (never implied by provider membership).
    pub staff_scopes: Vec<String>,
    /// Customer memberships with their role.
    pub org_roles: Vec<OrgRole>,
    /// Provider memberships, one entry per role.
    pub provider_roles: Vec<ProviderRole>,
}

impl Principal {
    /// The person's role in `org_id`, if a member.
    #[must_use]
    pub fn org_role(&self, org_id: Uuid) -> Option<&str> {
        self.org_roles
            .iter()
            .find(|m| m.org_id == org_id)
            .map(|m| m.role.as_str())
    }

    /// The person's roles in `provider_id` (empty when not a member).
    #[must_use]
    pub fn provider_roles_in(&self, provider_id: Uuid) -> Vec<&str> {
        self.provider_roles
            .iter()
            .filter(|m| m.provider_id == provider_id)
            .map(|m| m.role.as_str())
            .collect()
    }

    /// Whether the person holds the staff scope.
    #[must_use]
    pub fn has_staff_scope(&self, scope: &str) -> bool {
        self.staff_scopes.iter().any(|s| s == scope)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pg_array_literal() {
        assert_eq!(TenantScope::pg_array(&[]), "{}");
        let id = Uuid::nil();
        assert_eq!(
            TenantScope::pg_array(&[id, id]),
            "{00000000-0000-0000-0000-000000000000,00000000-0000-0000-0000-000000000000}"
        );
    }

    #[test]
    fn surface_scopes_carry_one_kind_of_tenant() {
        let a = Uuid::now_v7();
        assert!(TenantScope::customer(vec![a]).provider_ids.is_empty());
        let p = TenantScope::provider(a);
        assert!(p.org_ids.is_empty());
        assert_eq!(p.provider_ids, vec![a]);
        assert_eq!(TenantScope::public(), TenantScope::default());
    }
}
