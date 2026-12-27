// SPDX-License-Identifier: Apache-2.0
//! A provider's own profile and team as its members see and change them (api-spec §5A.1), and the
//! staff view of every provider (§6.9). Provider reads run in a provider-scoped tenant transaction
//! (`app.provider_ids = {that provider}`); staff reads and onboarding run on the system pool.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::postgres::PgRow;
use sqlx::{PgConnection, Row};
use time::OffsetDateTime;
use utoipa::ToSchema;
use uuid::Uuid;

/// The revision of a row: its `updated_at` in microseconds (opaque to clients).
#[must_use]
pub fn rev_of(updated_at: OffsetDateTime) -> String {
    (updated_at.unix_timestamp_nanos() / 1_000).to_string()
}

/// A provider profile (provider and staff DTO).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct ProviderProfile {
    /// Id.
    pub id: Uuid,
    /// Slug (the `{provider}` path segment).
    pub slug: String,
    /// Shown as "operated by <display_name>".
    pub display_name: String,
    /// Legal name.
    pub legal_name: String,
    /// ISO country code.
    pub country: String,
    /// `agency` | `internal`.
    pub kind: String,
    /// `onboarding` | `active` | `suspended` | `offboarded`.
    pub status: String,
    /// Public website.
    pub website_url: String,
    /// Origins allowed for hand-off referrers and the portal preview frame.
    pub site_origins: Vec<String>,
    /// `ever_now_only` | `direct_only` | `ever_now_and_direct`.
    pub integrates_via: String,
    /// Support contact.
    pub support_email: String,
    /// Billing contact.
    pub billing_email: String,
    /// One-line tagline (English).
    pub tagline: String,
    /// About text (English).
    pub about: String,
    /// Whether operators must present a second factor (default true).
    pub operator_totp_required: bool,
    /// The revision to send back as `If-Match`.
    pub rev: String,
}

/// A provider member with all their roles.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct ProviderMember {
    /// The member's user id.
    pub user_id: Uuid,
    /// Display name.
    pub display_name: String,
    /// E-mail.
    pub email: String,
    /// The roles held (`provider_owner`, `provider_admin`, `operator`, `provider_billing`).
    pub roles: Vec<String>,
    /// An operator in training.
    pub supervised: bool,
}

const COLUMNS: &str = "id, slug::text AS slug, display_name, legal_name, country::text AS country, kind, \
    status::text AS status, website_url, site_origins, integrates_via, support_email::text AS support_email, \
    billing_email::text AS billing_email, tr, operator_totp_required, updated_at";

fn tr_text(tr: &Value, field: &str) -> String {
    tr.get("en")
        .and_then(|en| en.get(field))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned()
}

fn profile_from(r: &PgRow) -> Result<ProviderProfile, sqlx::Error> {
    let tr: Value = r.try_get("tr")?;
    Ok(ProviderProfile {
        id: r.try_get("id")?,
        slug: r.try_get("slug")?,
        display_name: r.try_get("display_name")?,
        legal_name: r.try_get("legal_name")?,
        country: r.try_get::<String, _>("country")?.trim().to_owned(),
        kind: r.try_get("kind")?,
        status: r.try_get("status")?,
        website_url: r.try_get("website_url")?,
        site_origins: r.try_get("site_origins")?,
        integrates_via: r.try_get("integrates_via")?,
        support_email: r.try_get("support_email")?,
        billing_email: r.try_get("billing_email")?,
        tagline: tr_text(&tr, "tagline"),
        about: tr_text(&tr, "about"),
        operator_totp_required: r.try_get("operator_totp_required")?,
        rev: rev_of(r.try_get("updated_at")?),
    })
}

/// The provider's own profile (provider-scoped transaction; `None` outside its scope).
pub async fn get(
    conn: &mut PgConnection,
    provider_id: Uuid,
) -> Result<Option<ProviderProfile>, sqlx::Error> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {COLUMNS} FROM providers WHERE id = $1 AND id = ANY (app_provider_ids()) AND archived_at IS NULL"
    )))
    .bind(provider_id)
    .fetch_optional(conn)
    .await?;
    row.as_ref().map(profile_from).transpose()
}

/// What `PATCH /v1/provider/{provider}/profile` may change (no price, ever: Now-vs-Ops).
#[derive(Debug, Clone, Default, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ProfilePatch {
    /// Display name (2–80 characters).
    pub display_name: Option<String>,
    /// Website (`https://…`).
    pub website_url: Option<String>,
    /// Allowed site origins (`https://…`, at most 10).
    pub site_origins: Option<Vec<String>>,
    /// `ever_now_only` | `direct_only` | `ever_now_and_direct`.
    pub integrates_via: Option<String>,
    /// Support e-mail.
    pub support_email: Option<String>,
    /// Billing e-mail.
    pub billing_email: Option<String>,
    /// Tagline (≤ 120 characters).
    pub tagline: Option<String>,
    /// About text (≤ 2 000 characters).
    pub about: Option<String>,
    /// Whether operators must present a second factor.
    pub operator_totp_required: Option<bool>,
}

/// Why an update did not happen.
#[derive(Debug, thiserror::Error)]
pub enum UpdateError {
    /// Not in the caller's scope.
    #[error("not found")]
    NotFound,
    /// `If-Match` is not the current revision.
    #[error("stale revision; current is {0}")]
    Stale(String),
    /// A field is invalid (`field`, `code`).
    #[error("invalid {0}: {1}")]
    Invalid(&'static str, &'static str),
    /// Database failure.
    #[error(transparent)]
    Db(#[from] sqlx::Error),
}

fn plausible_email(e: &str) -> bool {
    e.len() <= 254
        && e.split_once('@')
            .is_some_and(|(l, d)| !l.is_empty() && d.contains('.'))
}

fn https(u: &str) -> bool {
    u.starts_with("https://") || u.starts_with("http://localhost")
}

impl ProfilePatch {
    fn validate(&self) -> Result<(), UpdateError> {
        use UpdateError::Invalid;
        if self
            .display_name
            .as_ref()
            .is_some_and(|n| !(2..=80).contains(&n.trim().chars().count()))
        {
            return Err(Invalid("display_name", "out_of_range"));
        }
        if self.website_url.as_ref().is_some_and(|u| !https(u)) {
            return Err(Invalid("website_url", "url_invalid"));
        }
        if self
            .site_origins
            .as_ref()
            .is_some_and(|o| o.len() > 10 || o.iter().any(|u| !https(u)))
        {
            return Err(Invalid("site_origins", "url_invalid"));
        }
        if self.integrates_via.as_ref().is_some_and(|v| {
            !["ever_now_only", "direct_only", "ever_now_and_direct"].contains(&v.as_str())
        }) {
            return Err(Invalid("integrates_via", "enum_invalid"));
        }
        for (field, value) in [
            ("support_email", &self.support_email),
            ("billing_email", &self.billing_email),
        ] {
            if value.as_ref().is_some_and(|e| !plausible_email(e)) {
                return Err(Invalid(field, "email_invalid"));
            }
        }
        if self
            .tagline
            .as_ref()
            .is_some_and(|t| t.chars().count() > 120)
        {
            return Err(Invalid("tagline", "too_long"));
        }
        if self
            .about
            .as_ref()
            .is_some_and(|t| t.chars().count() > 2_000)
        {
            return Err(Invalid("about", "too_long"));
        }
        Ok(())
    }
}

/// Applies `patch` when `if_match` is current; returns (before, after).
pub async fn update(
    conn: &mut PgConnection,
    provider_id: Uuid,
    if_match: &str,
    patch: &ProfilePatch,
) -> Result<(ProviderProfile, ProviderProfile), UpdateError> {
    patch.validate()?;
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {COLUMNS} FROM providers WHERE id = $1 AND id = ANY (app_provider_ids()) AND archived_at IS NULL FOR UPDATE"
    )))
    .bind(provider_id)
    .fetch_optional(&mut *conn)
    .await?;
    let Some(before) = row.as_ref().map(profile_from).transpose()? else {
        return Err(UpdateError::NotFound);
    };
    if before.rev != if_match {
        return Err(UpdateError::Stale(before.rev));
    }
    let pick = |new: &Option<String>, old: &str| {
        new.as_deref()
            .map_or_else(|| old.to_owned(), |s| s.trim().to_owned())
    };
    let tr = serde_json::json!({ "en": {
        "tagline": pick(&patch.tagline, &before.tagline),
        "about": pick(&patch.about, &before.about),
    }});
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "UPDATE providers SET display_name = $2, website_url = $3, site_origins = $4, integrates_via = $5, \
           support_email = $6, billing_email = $7, tr = $8, operator_totp_required = $9 \
         WHERE id = $1 AND id = ANY (app_provider_ids()) RETURNING {COLUMNS}"
    )))
    .bind(provider_id)
    .bind(pick(&patch.display_name, &before.display_name))
    .bind(pick(&patch.website_url, &before.website_url))
    .bind(patch.site_origins.clone().unwrap_or_else(|| before.site_origins.clone()))
    .bind(pick(&patch.integrates_via, &before.integrates_via))
    .bind(pick(&patch.support_email, &before.support_email).to_lowercase())
    .bind(pick(&patch.billing_email, &before.billing_email).to_lowercase())
    .bind(tr)
    .bind(patch.operator_totp_required.unwrap_or(before.operator_totp_required))
    .fetch_one(conn)
    .await?;
    Ok((before, profile_from(&row)?))
}

/// The provider's members, one entry per person with every role (`None` outside its scope).
pub async fn members(
    conn: &mut PgConnection,
    provider_id: Uuid,
) -> Result<Option<Vec<ProviderMember>>, sqlx::Error> {
    if get(conn, provider_id).await?.is_none() {
        return Ok(None);
    }
    let rows = sqlx::query(
        "SELECT pm.user_id, u.display_name, u.email::text AS email, \
                array_agg(pm.role::text ORDER BY pm.role) AS roles, bool_or(pm.supervised) AS supervised \
         FROM provider_members pm JOIN users u ON u.id = pm.user_id \
         WHERE pm.provider_id = $1 AND pm.provider_id = ANY (app_provider_ids()) AND pm.archived_at IS NULL \
         GROUP BY pm.user_id, u.display_name, u.email ORDER BY u.display_name, pm.user_id",
    )
    .bind(provider_id)
    .fetch_all(conn)
    .await?;
    rows.into_iter()
        .map(|r| {
            Ok(ProviderMember {
                user_id: r.try_get("user_id")?,
                display_name: r.try_get("display_name")?,
                email: r.try_get("email")?,
                roles: r.try_get("roles")?,
                supervised: r.try_get("supervised")?,
            })
        })
        .collect::<Result<Vec<_>, sqlx::Error>>()
        .map(Some)
}

/// Resolves a provider slug (system pool; the API's `{provider}` path segment).
pub async fn resolve_slug(
    sys: &mut PgConnection,
    slug: &str,
) -> Result<Option<(Uuid, String, bool)>, sqlx::Error> {
    let row = sqlx::query(
        "/* tenancy: system pool, path resolution before the scope is known */ \
         SELECT id, status::text AS status, operator_totp_required FROM providers \
         WHERE slug = $1 AND archived_at IS NULL",
    )
    .bind(slug)
    .fetch_optional(sys)
    .await?;
    row.map(|r| {
        Ok((
            r.try_get("id")?,
            r.try_get("status")?,
            r.try_get("operator_totp_required")?,
        ))
    })
    .transpose()
}

/// Every provider (staff, system pool), by slug.
pub async fn staff_list(
    sys: &mut PgConnection,
    status: Option<&str>,
) -> Result<Vec<ProviderProfile>, sqlx::Error> {
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "/* tenancy: staff read through the system pool (security-spec §6.2.3) */ \
         SELECT {COLUMNS} FROM providers WHERE archived_at IS NULL AND ($1::text IS NULL OR status::text = $1) ORDER BY slug"
    )))
    .bind(status)
    .fetch_all(sys)
    .await?;
    rows.iter().map(profile_from).collect()
}

/// One provider by slug (staff, system pool).
pub async fn staff_get(
    sys: &mut PgConnection,
    slug: &str,
) -> Result<Option<ProviderProfile>, sqlx::Error> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "/* tenancy: staff read through the system pool (security-spec §6.2.3) */ \
         SELECT {COLUMNS} FROM providers WHERE slug = $1 AND archived_at IS NULL"
    )))
    .bind(slug)
    .fetch_optional(sys)
    .await?;
    row.as_ref().map(profile_from).transpose()
}

/// What staff onboarding needs (`POST /v1/staff/providers`, api-spec §6.9).
#[derive(Debug, Clone, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct NewProvider {
    /// Slug (`^[a-z0-9][a-z0-9-]{1,62}$`; `me` and `2fa` are reserved by the provider routes).
    pub slug: String,
    /// Display name.
    pub display_name: String,
    /// Legal name.
    pub legal_name: String,
    /// ISO country code (two letters).
    pub country: String,
    /// Public website.
    pub website_url: String,
    /// The first owner's e-mail (the account is created when missing; they sign in by magic link).
    pub owner_email: String,
    /// `agency` (default) | `internal`.
    #[serde(default)]
    pub kind: Option<String>,
    /// `ever_now_only` | `direct_only` | `ever_now_and_direct` (default).
    #[serde(default)]
    pub integrates_via: Option<String>,
    /// The application this onboarding answers, if any.
    #[serde(default)]
    pub application_id: Option<Uuid>,
}

/// Slugs the provider surface reserves for its own routes.
pub const RESERVED_SLUGS: [&str; 2] = ["me", "2fa"];

/// Creates a provider in `onboarding` with its owner (system pool); `Invalid("slug", "taken")` on
/// a collision.
pub async fn staff_create(
    sys: &mut PgConnection,
    p: &NewProvider,
    owner: Uuid,
) -> Result<ProviderProfile, UpdateError> {
    use UpdateError::Invalid;
    let slug = p.slug.trim();
    let b = slug.as_bytes();
    let slug_ok = (2..=63).contains(&b.len())
        && (b[0].is_ascii_lowercase() || b[0].is_ascii_digit())
        && b.iter()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'-');
    if !slug_ok || RESERVED_SLUGS.contains(&slug) {
        return Err(Invalid("slug", "enum_invalid"));
    }
    if !(2..=80).contains(&p.display_name.trim().chars().count()) {
        return Err(Invalid("display_name", "out_of_range"));
    }
    if p.legal_name.trim().is_empty() {
        return Err(Invalid("legal_name", "required"));
    }
    if p.country.len() != 2 || !p.country.chars().all(|c| c.is_ascii_alphabetic()) {
        return Err(Invalid("country", "enum_invalid"));
    }
    if !https(&p.website_url) {
        return Err(Invalid("website_url", "url_invalid"));
    }
    let kind = p.kind.as_deref().unwrap_or("agency");
    if !["agency", "internal"].contains(&kind) {
        return Err(Invalid("kind", "enum_invalid"));
    }
    let via = p.integrates_via.as_deref().unwrap_or("ever_now_and_direct");
    if !["ever_now_only", "direct_only", "ever_now_and_direct"].contains(&via) {
        return Err(Invalid("integrates_via", "enum_invalid"));
    }
    let contact = p.owner_email.trim().to_lowercase();
    let tr = serde_json::json!({ "en": { "tagline": p.display_name.trim(), "about": "" } });
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "/* tenancy: creates the tenant (system pool) */ \
         INSERT INTO providers (slug, display_name, legal_name, country, kind, status, website_url, support_email, \
                                billing_email, onboarding_source, integrates_via, application_id, tr) \
         VALUES ($1, $2, $3, upper($4), $5, 'onboarding', $6, $7, $7, $8, $9, $10, $11) \
         ON CONFLICT (slug) DO NOTHING RETURNING {COLUMNS}"
    )))
    .bind(slug)
    .bind(p.display_name.trim())
    .bind(p.legal_name.trim())
    .bind(&p.country)
    .bind(kind)
    .bind(&p.website_url)
    .bind(&contact)
    .bind(if p.application_id.is_some() { "application" } else { "staff_invite" })
    .bind(via)
    .bind(p.application_id)
    .bind(tr)
    .fetch_optional(&mut *sys)
    .await?;
    let Some(row) = row else {
        return Err(Invalid("slug", "taken"));
    };
    let created = profile_from(&row)?;
    sqlx::query(
        "INSERT INTO provider_members (provider_id, user_id, role) VALUES ($1, $2, 'provider_owner') \
         ON CONFLICT (provider_id, user_id, role) DO UPDATE SET archived_at = NULL",
    )
    .bind(created.id)
    .bind(owner)
    .execute(sys)
    .await?;
    Ok(created)
}

/// Every member of a provider (staff, system pool).
pub async fn staff_members(
    sys: &mut PgConnection,
    provider_id: Uuid,
) -> Result<Vec<ProviderMember>, sqlx::Error> {
    let rows = sqlx::query(
        "SELECT pm.user_id, u.display_name, u.email::text AS email, \
                array_agg(pm.role::text ORDER BY pm.role) AS roles, bool_or(pm.supervised) AS supervised \
         FROM provider_members pm JOIN users u ON u.id = pm.user_id \
         WHERE pm.provider_id = $1 AND pm.archived_at IS NULL \
         GROUP BY pm.user_id, u.display_name, u.email ORDER BY u.display_name, pm.user_id",
    )
    .bind(provider_id)
    .fetch_all(sys)
    .await?;
    rows.into_iter()
        .map(|r| {
            Ok(ProviderMember {
                user_id: r.try_get("user_id")?,
                display_name: r.try_get("display_name")?,
                email: r.try_get("email")?,
                roles: r.try_get("roles")?,
                supervised: r.try_get("supervised")?,
            })
        })
        .collect()
}
