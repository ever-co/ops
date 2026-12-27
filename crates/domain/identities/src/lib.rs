// SPDX-License-Identifier: Apache-2.0
//! Users, customer organizations (the demand-side tenants) and memberships (tier T3).
//!
//! Reads take a tenant transaction on the app pool; organization creation and seeds run on the
//! system pool.

pub mod keys;
pub mod orgs;

use serde::Serialize;
use sqlx::{PgConnection, Row};
use uuid::Uuid;

/// Every staff scope of the closed vocabulary (api-spec §1.3.1; the CHECK on
/// `staff_scope_grants.scope`). The self-host owner is granted all of them.
pub const STAFF_SCOPES: [&str; 31] = [
    "platform.providers.read",
    "platform.providers.write",
    "platform.catalog.write",
    "platform.catalog.moderate",
    "platform.engagements.write",
    "platform.engagements.suspend",
    "platform.clients.read",
    "platform.clients.write",
    "platform.clients.support_view",
    "platform.billing.read",
    "platform.billing.adjust",
    "platform.billing.refund",
    "platform.payouts.run",
    "platform.operators.manage",
    "platform.provisioning.run",
    "platform.provisioning.destroy",
    "platform.console.operate",
    "platform.instances.attach",
    "platform.incidents.manage",
    "platform.sync.run",
    "platform.queue.manage",
    "platform.import.run",
    "platform.legal.publish",
    "platform.settings.write",
    "platform.flags.write",
    "platform.reports.read",
    "platform.audit.read",
    "platform.scope.grant",
    "platform.read_all",
    "platform.kill_switch",
    "platform.act_on_behalf",
];

/// An organization card as its members see it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, utoipa::ToSchema)]
pub struct OrgCard {
    /// Id.
    pub id: Uuid,
    /// Slug.
    pub slug: String,
    /// Name.
    pub name: String,
}

/// A member of an organization.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct OrgMember {
    /// The member's user id.
    pub user_id: Uuid,
    /// Display name.
    pub display_name: String,
    /// `owner` | `member` | `viewer` | `staff`.
    pub role: String,
}

/// The organizations visible to the caller (RLS: its own).
pub async fn my_orgs(conn: &mut PgConnection) -> Result<Vec<OrgCard>, sqlx::Error> {
    let rows = sqlx::query(
        "SELECT id, slug::text AS slug, name FROM organizations WHERE archived_at IS NULL AND id = ANY (app_org_ids()) ORDER BY slug",
    )
    .fetch_all(conn)
    .await?;
    rows.into_iter()
        .map(|r| {
            Ok(OrgCard {
                id: r.try_get("id")?,
                slug: r.try_get("slug")?,
                name: r.try_get("name")?,
            })
        })
        .collect()
}

/// The members of `org_id`, or `None` when the caller cannot see that organization (404, T6).
pub async fn org_members(
    conn: &mut PgConnection,
    org_id: Uuid,
) -> Result<Option<Vec<OrgMember>>, sqlx::Error> {
    let visible: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM organizations WHERE id = $1 AND id = ANY (app_org_ids()))",
    )
    .bind(org_id)
    .fetch_one(&mut *conn)
    .await?;
    if !visible {
        return Ok(None);
    }
    let rows = sqlx::query(
        "SELECT m.user_id, u.display_name, m.role::text AS role \
         FROM memberships m JOIN users u ON u.id = m.user_id \
         WHERE m.org_id = $1 AND m.archived_at IS NULL ORDER BY m.role, u.display_name",
    )
    .bind(org_id)
    .fetch_all(conn)
    .await?;
    rows.into_iter()
        .map(|r| {
            Ok(OrgMember {
                user_id: r.try_get("user_id")?,
                display_name: r.try_get("display_name")?,
                role: r.try_get("role")?,
            })
        })
        .collect::<Result<Vec<_>, sqlx::Error>>()
        .map(Some)
}

/// Finds or creates the user for a verified e-mail (system pool; seeds and invitations).
pub async fn ensure_user(
    conn: &mut PgConnection,
    email: &str,
    display_name: &str,
) -> Result<Uuid, sqlx::Error> {
    sqlx::query_scalar(
        "INSERT INTO users (email, display_name) VALUES (lower($1), $2) \
         ON CONFLICT (email) DO UPDATE SET email = EXCLUDED.email RETURNING id",
    )
    .bind(email)
    .bind(display_name)
    .fetch_one(conn)
    .await
}

/// Creates (or finds, by slug) a client organization owned by `owner_user_id` (system pool).
pub async fn upsert_org_with_owner(
    conn: &mut PgConnection,
    slug: &str,
    name: &str,
    owner_user_id: Uuid,
) -> Result<Uuid, sqlx::Error> {
    let id: Uuid = sqlx::query_scalar(
        "/* tenancy: creates the tenant (system pool) */ INSERT INTO organizations (slug, name, created_via) VALUES ($1, $2, 'staff') \
         ON CONFLICT (slug) DO UPDATE SET name = EXCLUDED.name RETURNING id",
    )
    .bind(slug)
    .bind(name)
    .fetch_one(&mut *conn)
    .await?;
    sqlx::query(
        "INSERT INTO memberships (org_id, user_id, role) VALUES ($1, $2, 'owner') \
         ON CONFLICT (org_id, user_id) DO UPDATE SET archived_at = NULL",
    )
    .bind(id)
    .bind(owner_user_id)
    .execute(conn)
    .await?;
    Ok(id)
}

/// Grants every live staff scope to `user_id` (the self-host owner; system pool). Idempotent.
pub async fn grant_all_staff_scopes(
    conn: &mut PgConnection,
    user_id: Uuid,
    reason: &str,
) -> Result<u64, sqlx::Error> {
    let mut granted = 0;
    for scope in STAFF_SCOPES {
        let done = sqlx::query(
            "INSERT INTO staff_scope_grants (user_id, scope, granted_by, reason) \
             SELECT $1, $2, $1, $3 WHERE NOT EXISTS \
               (SELECT 1 FROM staff_scope_grants WHERE user_id = $1 AND scope = $2 AND revoked_at IS NULL)",
        )
        .bind(user_id)
        .bind(scope)
        .bind(reason)
        .execute(&mut *conn)
        .await?;
        granted += done.rows_affected();
    }
    Ok(granted)
}
