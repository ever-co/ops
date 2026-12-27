// SPDX-License-Identifier: Apache-2.0
//! Who is calling, per surface (api-spec §1.3; security-spec §6.1–§6.2).
//!
//! | Extractor | Surface | Accepts | Tenant scope of the request |
//! |---|---|---|---|
//! | [`SignedIn`] | `/v1/me`, `/v1/provider/me`, `/v1/provider/2fa/*` | a `web` session | — |
//! | [`ClientCaller`] | `/v1/client/*` | a `web` session or a customer key (`ops_live_` / `ops_test_`) | the person's organizations (or the key's one), **no provider** |
//! | [`ProviderCaller`] | `/v1/provider/{provider}/*` | a `web` session of a member of `{provider}` with the second factor its roles need, or that provider's key (`ops_prov_`) | **exactly that provider**, no organization |
//! | [`StaffSession`] | `/v1/staff/me`, `/v1/staff/2fa/*` | an `admin` session holding ≥ 1 `platform.*` scope | system pool |
//! | [`StaffCaller`] | every other `/v1/staff/*` | as above, with a TOTP presented on this session | system pool, per-route scope |
//!
//! A staff (`admin`) session is refused on the customer and provider surfaces and a `web` session
//! on the staff surface; provider principals never reach `/v1/staff/*` (§6.2.4 item 3). Provider
//! scopes derive from roles by the fixed table of api-spec §1.3.2 — never granted one by one.

use std::collections::{BTreeSet, HashMap};

use axum::extract::{FromRequestParts, Path};
use axum::http::request::Parts;
use axum::http::{StatusCode, header};
use ever_ops_auth::keys::KeyContext;
use ever_ops_auth::{Origin, SessionContext};
use ever_ops_core::principal::{Principal, TenantScope};
use time::OffsetDateTime;
use uuid::Uuid;

use crate::ApiState;
use crate::middleware::RequestId;
use crate::problem::Problem;

/// How long a presented provider factor counts (api-spec §1.3.2: the 12 h provider window).
pub(crate) const PROVIDER_FACTOR_WINDOW: time::Duration = time::Duration::hours(12);

/// The bearer value of the request.
fn bearer(parts: &Parts) -> Result<String, Problem> {
    parts
        .headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .map(ToOwned::to_owned)
        .ok_or_else(Problem::unauthorized)
}

/// The request id (set by the response middleware before any handler runs).
pub(crate) fn request_id(parts: &Parts) -> Option<String> {
    parts.extensions.get::<RequestId>().map(|r| r.0.clone())
}

/// Any live credential.
pub(crate) enum Credential {
    /// A session (`ops_sess_…`) and its raw token.
    Session(Box<SessionContext>, String),
    /// An API key.
    Key(KeyContext),
}

async fn credential(parts: &Parts, state: &ApiState) -> Result<Credential, Problem> {
    let raw = bearer(parts)?;
    if ever_ops_auth::keys::is_api_key(&raw) {
        return Ok(Credential::Key(
            ever_ops_auth::keys::resolve(&state.inner.sys, &raw).await?,
        ));
    }
    let ctx = ever_ops_auth::resolve_session(&state.inner.sys, &raw).await?;
    Ok(Credential::Session(Box::new(ctx), raw))
}

/// An `web` session (customers, provider members, operators) — no surface scope of its own.
pub(crate) struct SignedIn {
    pub(crate) ctx: SessionContext,
    pub(crate) token: String,
    pub(crate) request_id: Option<String>,
}

impl FromRequestParts<ApiState> for SignedIn {
    type Rejection = Problem;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &ApiState,
    ) -> Result<Self, Self::Rejection> {
        match credential(parts, state).await? {
            Credential::Key(_) => Err(Problem::key_not_allowed()),
            Credential::Session(ctx, token) => Ok(Self {
                ctx: *ctx,
                token,
                request_id: request_id(parts),
            }),
        }
    }
}

/// Who is acting on the customer surface.
pub(crate) enum ClientCred {
    /// A person.
    Session(Box<SessionContext>),
    /// A customer API key.
    Key(KeyContext),
}

/// A caller of `/v1/client/*`.
pub(crate) struct ClientCaller {
    pub(crate) cred: ClientCred,
    /// Customer organizations only (never a provider).
    pub(crate) scope: TenantScope,
    pub(crate) request_id: Option<String>,
}

impl FromRequestParts<ApiState> for ClientCaller {
    type Rejection = Problem;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &ApiState,
    ) -> Result<Self, Self::Rejection> {
        let request_id = request_id(parts);
        match credential(parts, state).await? {
            Credential::Session(ctx, _) => {
                if ctx.origin != Origin::Web {
                    return Err(Problem::forbidden(
                        "staff sessions are refused on the customer surface",
                    ));
                }
                // `staff` marks provider or Ever Ops staff shown in a customer org: it grants
                // nothing on the customer surface (api-spec §1.3.3), so those orgs are not in scope.
                let orgs = ctx
                    .principal
                    .org_roles
                    .iter()
                    .filter(|m| m.role != "staff")
                    .map(|m| m.org_id)
                    .collect();
                let scope = TenantScope::customer(orgs);
                Ok(Self {
                    cred: ClientCred::Session(ctx),
                    scope,
                    request_id,
                })
            }
            Credential::Key(key) => {
                let Some(org) = key.org_id else {
                    return Err(Problem::key_not_allowed()
                        .detail("a provider key cannot call the customer surface"));
                };
                Ok(Self {
                    cred: ClientCred::Key(key),
                    scope: TenantScope::customer(vec![org]),
                    request_id,
                })
            }
        }
    }
}

impl ClientCaller {
    /// `user:<id>` or `key:<id>` (idempotency and audit).
    pub(crate) fn principal_id(&self) -> String {
        match &self.cred {
            ClientCred::Session(ctx) => format!("user:{}", ctx.principal.user_id),
            ClientCred::Key(k) => format!("key:{}", k.id),
        }
    }

    /// The person, or `403 key_not_allowed` for a key (session-only routes).
    pub(crate) fn person(&self) -> Result<&Principal, Problem> {
        match &self.cred {
            ClientCred::Session(ctx) => Ok(&ctx.principal),
            ClientCred::Key(_) => Err(Problem::key_not_allowed()),
        }
    }

    /// The caller's role in `org`: a member's role, `key` for the org's own key, `None` otherwise.
    pub(crate) fn role_in(&self, org: Uuid) -> Option<&str> {
        match &self.cred {
            ClientCred::Session(ctx) => ctx.principal.org_role(org).filter(|r| *r != "staff"),
            ClientCred::Key(k) => (k.org_id == Some(org)).then_some("key"),
        }
    }

    /// A customer key must carry `scope` (`403 scope_missing`); a person's access is decided by the
    /// RLS scope of their memberships (any role reads).
    pub(crate) fn require_key_scope(&self, scope: &'static str) -> Result<(), Problem> {
        match &self.cred {
            ClientCred::Session(_) => Ok(()),
            ClientCred::Key(k) if k.has(scope) => Ok(()),
            ClientCred::Key(_) => Err(Problem::scope_missing(scope)),
        }
    }

    /// Whether the caller is a person who signed in within the step-up window (api-spec §1.3).
    pub(crate) fn stepped_up(&self) -> bool {
        match &self.cred {
            ClientCred::Session(ctx) => {
                OffsetDateTime::now_utc() - ctx.auth_time
                    <= ever_ops_domain_engagements::gate::STEP_UP_WINDOW
            }
            ClientCred::Key(_) => false,
        }
    }

    /// An owner of `org` in person with a recent sign-in — the customer step-up of api-spec §1.3
    /// (gate mode and waivers, deploy environments and consents, retention): as
    /// [`Self::require_owner`], then `403 reauth_required {reauth_url}` when `auth_time` is older
    /// than 15 minutes.
    pub(crate) fn require_owner_stepped_up(&self, org: Uuid) -> Result<&Principal, Problem> {
        let person = self.require_owner(org)?;
        if let ClientCred::Session(ctx) = &self.cred
            && OffsetDateTime::now_utc() - ctx.auth_time
                > ever_ops_domain_engagements::gate::STEP_UP_WINDOW
        {
            return Err(Problem::reauth_required());
        }
        Ok(person)
    }

    /// The org must be the caller's (`404` otherwise) and the caller its owner (`403`).
    pub(crate) fn require_owner(&self, org: Uuid) -> Result<&Principal, Problem> {
        match self.role_in(org) {
            None => Err(Problem::not_found()),
            Some("owner") => self.person(),
            Some("key") => Err(Problem::key_not_allowed()),
            Some(_) => Err(Problem::forbidden(
                "only an owner of the organization may do this",
            )),
        }
    }
}

/// The closed provider scope vocabulary (api-spec §1.3.2) and the fixed role → scope table.
pub(crate) const PROVIDER_SCOPES: [(&str, &[&str]); 13] = [
    (
        "provider.catalog.write",
        &["provider_owner", "provider_admin"],
    ),
    (
        "provider.catalog.publish",
        &["provider_owner", "provider_admin"],
    ),
    (
        "provider.releases.manage",
        &["provider_owner", "provider_admin"],
    ),
    (
        "provider.operators.manage",
        &["provider_owner", "provider_admin"],
    ),
    (
        "provider.console.operate",
        &["provider_owner", "provider_admin", "operator"],
    ),
    ("provider.instances.attach", &["provider_owner", "operator"]),
    (
        "provider.engagements.read",
        &[
            "provider_owner",
            "provider_admin",
            "operator",
            "provider_billing",
        ],
    ),
    (
        "provider.engagements.write",
        &["provider_owner", "provider_admin"],
    ),
    (
        "provider.payouts.read",
        &["provider_owner", "provider_admin", "provider_billing"],
    ),
    (
        "provider.payouts.manage",
        &["provider_owner", "provider_billing"],
    ),
    (
        "provider.members.manage",
        &["provider_owner", "provider_admin"],
    ),
    (
        "provider.settings.write",
        &["provider_owner", "provider_admin"],
    ),
    (
        "provider.audit.read",
        &["provider_owner", "provider_admin", "provider_billing"],
    ),
];

/// The scopes a set of roles derives.
pub(crate) fn scopes_of_roles(roles: &[&str]) -> BTreeSet<&'static str> {
    PROVIDER_SCOPES
        .iter()
        .filter(|(_, holders)| roles.iter().any(|r| holders.contains(r)))
        .map(|(scope, _)| *scope)
        .collect()
}

/// Whether a role needs a presented second factor: owners, admins and billing always,
/// operators when the provider says so.
pub(crate) fn role_needs_factor(role: &str, operator_totp_required: bool) -> bool {
    matches!(
        role,
        "provider_owner" | "provider_admin" | "provider_billing"
    ) || (role == "operator" && operator_totp_required)
}

/// Who is acting on the provider surface.
pub(crate) enum ProviderCred {
    /// A provider member.
    Session(Box<SessionContext>),
    /// The provider's API key.
    Key(KeyContext),
}

/// A caller of `/v1/provider/{provider}/*`.
pub(crate) struct ProviderCaller {
    pub(crate) provider_id: Uuid,
    /// `onboarding` | `active` | `suspended` | `offboarded`.
    pub(crate) status: String,
    pub(crate) cred: ProviderCred,
    pub(crate) scopes: BTreeSet<&'static str>,
    /// Exactly this provider.
    pub(crate) scope: TenantScope,
    pub(crate) request_id: Option<String>,
}

impl FromRequestParts<ApiState> for ProviderCaller {
    type Rejection = Problem;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &ApiState,
    ) -> Result<Self, Self::Rejection> {
        let request_id = request_id(parts);
        let Path(params) = Path::<HashMap<String, String>>::from_request_parts(parts, state)
            .await
            .map_err(|_| Problem::not_found())?;
        let slug = params
            .get("provider")
            .cloned()
            .ok_or_else(Problem::not_found)?;
        let cred = credential(parts, state).await?;
        let mut sys = state.inner.sys.acquire().await?;
        let resolved = ever_ops_domain_providers::profile::resolve_slug(&mut sys, &slug).await?;
        drop(sys);
        let not_member = || {
            Problem::new(
                StatusCode::FORBIDDEN,
                "not_provider_member",
                "You are not a member of this provider",
            )
        };
        // Unknown slugs answer like foreign ones: nothing about other providers leaks.
        let Some((provider_id, status, operator_totp_required)) = resolved else {
            return Err(not_member());
        };
        let (cred, scopes) = match cred {
            Credential::Session(ctx, _) => {
                if ctx.origin != Origin::Web {
                    return Err(Problem::forbidden(
                        "staff sessions are refused on the provider surface",
                    ));
                }
                let roles = ctx.principal.provider_roles_in(provider_id);
                if roles.is_empty() {
                    return Err(not_member());
                }
                if roles
                    .iter()
                    .any(|r| role_needs_factor(r, operator_totp_required))
                {
                    if !ctx.factor_enrolled {
                        return Err(Problem::new(
                            StatusCode::FORBIDDEN,
                            "factor_not_enrolled",
                            "Enrol a second factor first (/v1/provider/2fa/enrol)",
                        ));
                    }
                    let fresh = ctx
                        .factor_presented_at
                        .is_some_and(|t| OffsetDateTime::now_utc() - t <= PROVIDER_FACTOR_WINDOW);
                    if !fresh {
                        return Err(Problem::new(
                            StatusCode::FORBIDDEN,
                            "factor_not_presented",
                            "Present your second factor on this session (/v1/provider/2fa/present)",
                        ));
                    }
                }
                let scopes = scopes_of_roles(&roles);
                (ProviderCred::Session(ctx), scopes)
            }
            Credential::Key(key) => {
                if key.provider_id != Some(provider_id) {
                    return Err(not_member());
                }
                let scopes = PROVIDER_SCOPES
                    .iter()
                    .map(|(s, _)| *s)
                    .filter(|s| {
                        key.has(s)
                            && !ever_ops_auth::keys::PROVIDER_SCOPES_NEVER_ON_KEYS.contains(s)
                    })
                    .collect();
                (ProviderCred::Key(key), scopes)
            }
        };
        Ok(Self {
            provider_id,
            status,
            cred,
            scopes,
            scope: TenantScope::provider(provider_id),
            request_id,
        })
    }
}

impl ProviderCaller {
    /// `user:<id>` or `key:<id>`.
    pub(crate) fn principal_id(&self) -> String {
        match &self.cred {
            ProviderCred::Session(ctx) => format!("user:{}", ctx.principal.user_id),
            ProviderCred::Key(k) => format!("key:{}", k.id),
        }
    }

    /// `403 scope_missing` unless the caller holds `scope`.
    pub(crate) fn require(&self, scope: &'static str) -> Result<(), Problem> {
        if self.scopes.contains(scope) {
            Ok(())
        } else {
            Err(Problem::scope_missing(scope))
        }
    }

    /// Writes on a suspended (or offboarded) provider answer `403 provider_suspended`.
    pub(crate) fn require_writable(&self) -> Result<(), Problem> {
        if matches!(self.status.as_str(), "suspended" | "offboarded") {
            Err(Problem::new(
                StatusCode::FORBIDDEN,
                "provider_suspended",
                "This provider is suspended: the portal is read-only",
            ))
        } else {
            Ok(())
        }
    }

    /// The person, or `403 key_not_allowed`.
    pub(crate) fn person(&self) -> Result<&Principal, Problem> {
        match &self.cred {
            ProviderCred::Session(ctx) => Ok(&ctx.principal),
            ProviderCred::Key(_) => Err(Problem::key_not_allowed()),
        }
    }

    /// A `provider_owner` in person (legal acceptances, api-spec §5A.1): `403 key_not_allowed` for a key,
    /// `403 owner_required` for another role.
    pub(crate) fn require_owner(&self) -> Result<&Principal, Problem> {
        let person = self.person()?;
        if person
            .provider_roles_in(self.provider_id)
            .contains(&"provider_owner")
        {
            Ok(person)
        } else {
            Err(Problem::new(
                StatusCode::FORBIDDEN,
                "owner_required",
                "Only an owner of this provider may do this",
            ))
        }
    }

    /// The acting user id for rows that name a person (`created_by`, acceptances): the key's
    /// creator for a key.
    pub(crate) fn acting_user(&self) -> Uuid {
        match &self.cred {
            ProviderCred::Session(ctx) => ctx.principal.user_id,
            ProviderCred::Key(k) => k.created_by,
        }
    }

    /// A person who presented the second factor in the last 5 minutes (dangerous provider actions,
    /// api-spec §1.3 step-up): `403 key_not_allowed` for a key, `403 factor_stale` otherwise.
    pub(crate) fn require_fresh_factor(&self) -> Result<(), Problem> {
        match &self.cred {
            ProviderCred::Key(_) => Err(Problem::key_not_allowed()),
            ProviderCred::Session(ctx) => {
                let fresh = ctx
                    .factor_presented_at
                    .is_some_and(|t| OffsetDateTime::now_utc() - t <= time::Duration::minutes(5));
                if fresh {
                    Ok(())
                } else {
                    Err(Problem::new(
                        StatusCode::FORBIDDEN,
                        "factor_stale",
                        "Present your second factor again (within 5 minutes) for this change",
                    ))
                }
            }
        }
    }
}

/// An `admin` session holding at least one staff scope (no factor needed: `me`, `2fa`).
pub(crate) struct StaffSession {
    pub(crate) ctx: SessionContext,
    pub(crate) request_id: Option<String>,
}

impl FromRequestParts<ApiState> for StaffSession {
    type Rejection = Problem;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &ApiState,
    ) -> Result<Self, Self::Rejection> {
        let request_id = request_id(parts);
        match credential(parts, state).await? {
            Credential::Key(_) => Err(Problem::key_not_allowed()),
            Credential::Session(ctx, _) => {
                if ctx.origin != Origin::Admin {
                    return Err(Problem::new(
                        StatusCode::FORBIDDEN,
                        "not_staff",
                        "Sign in on the staff origin",
                    ));
                }
                if ctx.principal.staff_scopes.is_empty() {
                    return Err(Problem::new(
                        StatusCode::FORBIDDEN,
                        "not_staff",
                        "No Ever Ops staff access",
                    ));
                }
                Ok(Self {
                    ctx: *ctx,
                    request_id,
                })
            }
        }
    }
}

/// A staff caller with a factor presented on this session (every staff action).
pub(crate) struct StaffCaller {
    pub(crate) ctx: SessionContext,
    pub(crate) request_id: Option<String>,
}

impl FromRequestParts<ApiState> for StaffCaller {
    type Rejection = Problem;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &ApiState,
    ) -> Result<Self, Self::Rejection> {
        let StaffSession { ctx, request_id } =
            StaffSession::from_request_parts(parts, state).await?;
        if !ctx.factor_enrolled {
            return Err(Problem::new(
                StatusCode::FORBIDDEN,
                "factor_not_enrolled",
                "Enrol a second factor first (/v1/staff/2fa/enrol)",
            ));
        }
        if ctx.factor_presented_at.is_none() {
            return Err(Problem::new(
                StatusCode::FORBIDDEN,
                "factor_not_presented",
                "Present your second factor on this session (/v1/staff/2fa/present)",
            ));
        }
        Ok(Self { ctx, request_id })
    }
}

impl StaffCaller {
    /// `403 scope_missing` unless the staff member holds `scope`.
    pub(crate) fn require(&self, scope: &str) -> Result<(), Problem> {
        if self.ctx.principal.has_staff_scope(scope) {
            Ok(())
        } else {
            Err(Problem::scope_missing(scope))
        }
    }

    /// `user:<id>`.
    pub(crate) fn principal_id(&self) -> String {
        format!("user:{}", self.ctx.principal.user_id)
    }

    /// A factor presented in the last 5 minutes (staff dangerous actions, api-spec §1.3 step-up):
    /// `403 factor_stale` otherwise.
    pub(crate) fn require_fresh_factor(&self) -> Result<(), Problem> {
        let fresh = self
            .ctx
            .factor_presented_at
            .is_some_and(|t| OffsetDateTime::now_utc() - t <= time::Duration::minutes(5));
        if fresh {
            Ok(())
        } else {
            Err(Problem::new(
                StatusCode::FORBIDDEN,
                "factor_stale",
                "Present your second factor again (within 5 minutes) for this action",
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn provider_scopes_follow_the_role_table() {
        let owner = scopes_of_roles(&["provider_owner"]);
        assert_eq!(owner.len(), 13, "the owner holds every provider scope");
        let operator = scopes_of_roles(&["operator"]);
        assert_eq!(
            operator.into_iter().collect::<Vec<_>>(),
            vec![
                "provider.console.operate",
                "provider.engagements.read",
                "provider.instances.attach"
            ]
        );
        let billing = scopes_of_roles(&["provider_billing"]);
        assert!(
            billing.contains("provider.payouts.manage")
                && !billing.contains("provider.catalog.write")
        );
        let admin = scopes_of_roles(&["provider_admin"]);
        assert!(
            !admin.contains("provider.instances.attach")
                && !admin.contains("provider.payouts.manage")
        );
        assert!(role_needs_factor("provider_billing", false));
        assert!(!role_needs_factor("operator", false));
        assert!(role_needs_factor("operator", true));
    }
}
