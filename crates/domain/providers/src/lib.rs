// SPDX-License-Identifier: Apache-2.0
//! Providers — the supply-side tenants (agencies) — and their members (tier T3).
//!
//! Reads take a tenant transaction on the app pool (`ever_ops_db::tenant_tx`): row-level security
//! decides what is visible, so a provider that is not the caller's simply does not exist here.
//! Writes that create tenants (onboarding, seeds) run on the system pool.

pub mod onboarding;
pub mod profile;

use serde::Serialize;
use sqlx::{PgConnection, Row};
use uuid::Uuid;

/// The public card of a provider ("operated by …").
#[derive(Debug, Clone, PartialEq, Eq, Serialize, utoipa::ToSchema)]
pub struct ProviderCard {
    /// Id.
    pub id: Uuid,
    /// Slug (`sample-agency`).
    pub slug: String,
    /// Display name.
    pub display_name: String,
    /// `onboarding` | `active` | `suspended` | `offboarded`.
    pub status: String,
}

/// A provider member as its own provider sees it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Member {
    /// The member's user id.
    pub user_id: Uuid,
    /// Display name.
    pub display_name: String,
    /// `provider_owner` | `provider_admin` | `operator` | `provider_billing`.
    pub role: String,
}

/// Providers visible to the caller: active ones (public cards) and the caller's own.
pub async fn visible(conn: &mut PgConnection) -> Result<Vec<ProviderCard>, sqlx::Error> {
    let rows = sqlx::query(
        "SELECT id, slug::text AS slug, display_name, status::text AS status \
         FROM providers WHERE archived_at IS NULL AND (status = 'active' OR id = ANY (app_provider_ids())) ORDER BY slug",
    )
    .fetch_all(conn)
    .await?;
    rows.into_iter()
        .map(|r| {
            Ok(ProviderCard {
                id: r.try_get("id")?,
                slug: r.try_get("slug")?,
                display_name: r.try_get("display_name")?,
                status: r.try_get("status")?,
            })
        })
        .collect()
}

/// The live members of `provider_id`, or `None` when the caller is not one of its members (the
/// API answers 404 then — another provider's staff list does not exist for the caller, T10).
pub async fn members(
    conn: &mut PgConnection,
    provider_id: Uuid,
) -> Result<Option<Vec<Member>>, sqlx::Error> {
    // provider_members is RLS-scoped to app.provider_ids: rows of other providers are invisible.
    let rows = sqlx::query(
        "SELECT pm.user_id, u.display_name, pm.role::text AS role \
         FROM provider_members pm JOIN users u ON u.id = pm.user_id \
         WHERE pm.provider_id = $1 AND pm.archived_at IS NULL ORDER BY pm.role, u.display_name",
    )
    .bind(provider_id)
    .fetch_all(conn)
    .await?;
    if rows.is_empty() {
        return Ok(None);
    }
    rows.into_iter()
        .map(|r| {
            Ok(Member {
                user_id: r.try_get("user_id")?,
                display_name: r.try_get("display_name")?,
                role: r.try_get("role")?,
            })
        })
        .collect::<Result<Vec<_>, sqlx::Error>>()
        .map(Some)
}

/// Input for creating a provider with its first owner (onboarding, seeds; system pool).
#[derive(Debug, Clone)]
pub struct NewProvider<'a> {
    /// Slug.
    pub slug: &'a str,
    /// Display name.
    pub display_name: &'a str,
    /// Legal name.
    pub legal_name: &'a str,
    /// ISO country code.
    pub country: &'a str,
    /// Public website.
    pub website_url: &'a str,
    /// Support and billing contact.
    pub contact_email: &'a str,
    /// `application` | `staff_invite` | `seed` | `self_host`.
    pub onboarding_source: &'a str,
    /// `ever_now_only` | `direct_only` | `ever_now_and_direct`.
    pub integrates_via: &'a str,
    /// The first `provider_owner`.
    pub owner_user_id: Uuid,
}

/// Creates (or finds, by slug) an active provider and makes `owner_user_id` its owner.
/// Idempotent: re-running with the same slug returns the same provider.
pub async fn upsert_with_owner(
    conn: &mut PgConnection,
    p: &NewProvider<'_>,
) -> Result<Uuid, sqlx::Error> {
    let tr = serde_json::json!({ "en": { "tagline": p.display_name, "about": "" } });
    let id: Uuid = sqlx::query_scalar(
        "/* tenancy: creates the tenant (system pool) */ INSERT INTO providers (slug, display_name, legal_name, country, status, website_url, \
                                support_email, billing_email, onboarding_source, integrates_via, \
                                ever_now_payee, tr, onboarded_at) \
         VALUES ($1, $2, $3, $4, 'active', $5, $6, $6, $7, $8, \
                 CASE WHEN $7 = 'self_host' THEN 'workspace_owner' ELSE 'ever_ops' END, $9, now()) \
         ON CONFLICT (slug) DO UPDATE SET display_name = EXCLUDED.display_name \
         RETURNING id",
    )
    .bind(p.slug)
    .bind(p.display_name)
    .bind(p.legal_name)
    .bind(p.country)
    .bind(p.website_url)
    .bind(p.contact_email)
    .bind(p.onboarding_source)
    .bind(p.integrates_via)
    .bind(tr)
    .fetch_one(&mut *conn)
    .await?;
    sqlx::query(
        "INSERT INTO provider_members (provider_id, user_id, role) VALUES ($1, $2, 'provider_owner') \
         ON CONFLICT (provider_id, user_id, role) DO UPDATE SET archived_at = NULL",
    )
    .bind(id)
    .bind(p.owner_user_id)
    .execute(conn)
    .await?;
    Ok(id)
}
