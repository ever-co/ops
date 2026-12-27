// SPDX-License-Identifier: Apache-2.0
//! The humans of a provider (api-spec §5A.2 `/catalog/humans`; catalogue-spec §1): engineers,
//! operators, team leads. Humans keep their Upwork link **and** get an Ever Now human profile;
//! `sold_alone_in_ops` defaults to true. `is_operator` follows the operator membership (a database
//! check at commit) and is not set here.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::postgres::PgRow;
use sqlx::{PgConnection, Row};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::{CatalogError, EverNowLink, link_of, rev_of, tr_str, valid_slug};

/// A human of a provider (provider and staff DTO).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct PersonDef {
    /// Id.
    pub id: Uuid,
    /// The provider's slug.
    pub provider: String,
    /// Slug.
    pub slug: String,
    /// First name.
    pub first_name: String,
    /// Last name.
    pub last_name: String,
    /// "Rhea S.".
    pub display_name: String,
    /// `employee` | `contractor` | `alumni`.
    pub kind: String,
    /// The sellable role (`engineer`, `senior_engineer`, `lead_engineer`, `designer`, `project_manager`,
    /// `qa_engineer`), if sold.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub human_role: Option<String>,
    /// Title.
    pub title: String,
    /// Bio.
    pub bio: String,
    /// Country.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub country: Option<String>,
    /// "Hire Us on Upwork" link (kept).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub upwork_url: Option<String>,
    /// The person's Ever Now human profile (`https://now.ever.co/@<handle>`): the
    /// URL as Ever Now serves it. "List on Ever Now" uses its handle.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ever_now_url: Option<String>,
    /// Whether this person operates agents (live operator membership).
    pub is_operator: bool,
    /// Sold alone through Ever Now and operated in Ever Ops (default true).
    pub sold_alone_in_ops: bool,
    /// Publication state.
    pub publication: String,
    /// Moderation state.
    pub moderation: String,
    /// Sort position.
    pub position_order: i32,
    /// The Ever Now human profile link, once listed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ever_now: Option<EverNowLink>,
    /// The revision to send back as `If-Match`.
    pub rev: String,
}

const COLUMNS: &str = "h.id, p.slug::text AS provider, h.slug::text AS slug, h.first_name, h.last_name, h.display_name, \
    h.kind::text AS kind, h.human_role::text AS human_role, h.tr, h.country, h.upwork_url, h.ever_now_url, h.is_operator, h.sold_alone_in_ops, \
    h.publication::text AS publication, h.moderation::text AS moderation, h.position_order, h.updated_at";

fn def_from(r: &PgRow) -> Result<PersonDef, sqlx::Error> {
    let tr: Value = r.try_get("tr")?;
    Ok(PersonDef {
        id: r.try_get("id")?,
        provider: r.try_get("provider")?,
        slug: r.try_get("slug")?,
        first_name: r.try_get("first_name")?,
        last_name: r.try_get("last_name")?,
        display_name: r.try_get("display_name")?,
        kind: r.try_get("kind")?,
        human_role: r.try_get("human_role")?,
        title: tr_str(&tr, "title"),
        bio: tr_str(&tr, "bio"),
        country: r.try_get("country")?,
        upwork_url: r.try_get("upwork_url")?,
        ever_now_url: r.try_get("ever_now_url")?,
        is_operator: r.try_get("is_operator")?,
        sold_alone_in_ops: r.try_get("sold_alone_in_ops")?,
        publication: r.try_get("publication")?,
        moderation: r.try_get("moderation")?,
        position_order: r.try_get("position_order")?,
        ever_now: None,
        rev: rev_of(r.try_get("updated_at")?),
    })
}

/// The provider's people.
pub async fn list(
    conn: &mut PgConnection,
    provider_id: Uuid,
) -> Result<Vec<PersonDef>, CatalogError> {
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {COLUMNS} FROM people h JOIN providers p ON p.id = h.provider_id \
         WHERE h.provider_id = $1 AND h.provider_id = ANY (app_provider_ids()) AND h.archived_at IS NULL \
         ORDER BY h.position_order, h.slug"
    )))
    .bind(provider_id)
    .fetch_all(conn)
    .await?;
    Ok(rows.iter().map(def_from).collect::<Result<_, _>>()?)
}

/// One person of the provider.
pub async fn get(
    conn: &mut PgConnection,
    provider_id: Uuid,
    slug: &str,
) -> Result<Option<PersonDef>, CatalogError> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {COLUMNS} FROM people h JOIN providers p ON p.id = h.provider_id \
         WHERE h.slug = $2 AND h.provider_id = $1 AND h.provider_id = ANY (app_provider_ids()) AND h.archived_at IS NULL"
    )))
    .bind(provider_id)
    .bind(slug)
    .fetch_optional(&mut *conn)
    .await?;
    let Some(mut def) = row.as_ref().map(def_from).transpose()? else {
        return Ok(None);
    };
    def.ever_now = link_of(conn, "person", def.id).await?;
    Ok(Some(def))
}

const KINDS: [&str; 3] = ["employee", "contractor", "alumni"];
const ROLES: [&str; 6] = [
    "engineer",
    "senior_engineer",
    "lead_engineer",
    "designer",
    "project_manager",
    "qa_engineer",
];

/// `POST …/catalog/humans` (no rate: a human's price is the Ever Now human profile's).
#[derive(Debug, Clone, Deserialize, Serialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct PersonDraft {
    /// Slug (global: the Ever Now handle space).
    pub slug: String,
    /// First name.
    pub first_name: String,
    /// Last name.
    pub last_name: String,
    /// "Rhea S.".
    pub display_name: String,
    /// `employee` | `contractor` | `alumni`.
    pub kind: String,
    /// Title.
    pub title: String,
    /// Sellable role, if sold.
    #[serde(default)]
    pub human_role: Option<String>,
    /// Bio.
    #[serde(default)]
    pub bio: Option<String>,
    /// Country.
    #[serde(default)]
    pub country: Option<String>,
    /// Upwork link.
    #[serde(default)]
    pub upwork_url: Option<String>,
    /// The Ever Now human profile URL (`https://now.ever.co/@<handle>`).
    #[serde(default)]
    pub ever_now_url: Option<String>,
    /// Sold alone (default true).
    #[serde(default)]
    pub sold_alone_in_ops: Option<bool>,
    /// Sort position.
    #[serde(default)]
    pub position_order: Option<i32>,
}

/// `PATCH …/catalog/humans/{slug}`.
#[derive(Debug, Clone, Default, Deserialize, Serialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct PersonPatch {
    /// First name.
    pub first_name: Option<String>,
    /// Last name.
    pub last_name: Option<String>,
    /// Display name.
    pub display_name: Option<String>,
    /// Kind.
    pub kind: Option<String>,
    /// Title.
    pub title: Option<String>,
    /// Sellable role.
    pub human_role: Option<String>,
    /// Bio.
    pub bio: Option<String>,
    /// Country.
    pub country: Option<String>,
    /// Upwork link.
    pub upwork_url: Option<String>,
    /// The Ever Now human profile URL (`https://now.ever.co/@<handle>`).
    pub ever_now_url: Option<String>,
    /// Sold alone.
    pub sold_alone_in_ops: Option<bool>,
    /// Sort position.
    pub position_order: Option<i32>,
}

fn invalid(field: &'static str, code: &'static str, msg: &str) -> CatalogError {
    CatalogError::Invalid(field, code, msg.to_owned())
}

/// Whether `url` is an Ever Now profile URL as it is accepted on write: `https://now.ever.co/@<handle>`
/// (the canonical form) or the short `https://ever.co/@<handle>`; one trailing slash is tolerated. The
/// old `https://now.ever.co/<handle>`, without the `@`, is refused: Ever Now answers 404 there.
#[must_use]
pub fn ever_now_url_ok(url: &str) -> bool {
    at_handle_of(url).is_some()
}

/// The handle of an Ever Now profile URL in an accepted form (see [`ever_now_url_ok`]).
fn at_handle_of(url: &str) -> Option<&str> {
    let url = url.strip_suffix('/').unwrap_or(url);
    url.strip_prefix("https://now.ever.co/@")
        .or_else(|| url.strip_prefix("https://ever.co/@"))
        .filter(|h| valid_slug(h))
}

/// The handle of a stored Ever Now profile URL: either accepted form, or the old
/// `https://now.ever.co/<handle>` (the older address form, from before Ever Now's public pages moved to
/// `/@<handle>`), which is still read so a row stored before the change resolves.
#[must_use]
pub fn handle_of(url: &str) -> Option<&str> {
    at_handle_of(url).or_else(|| {
        url.strip_suffix('/')
            .unwrap_or(url)
            .strip_prefix("https://now.ever.co/")
            .filter(|h| valid_slug(h))
    })
}

fn check(
    kind: Option<&str>,
    role: Option<&str>,
    names: &[Option<&str>],
    upwork: Option<&str>,
    ever_now: Option<&str>,
) -> Result<(), CatalogError> {
    if ever_now.is_some_and(|u| !ever_now_url_ok(u)) {
        return Err(invalid(
            "ever_now_url",
            "url_invalid",
            "ever_now_url is an Ever Now profile URL: https://now.ever.co/@<handle> or https://ever.co/@<handle>",
        ));
    }
    if kind.is_some_and(|k| !KINDS.contains(&k)) {
        return Err(invalid(
            "kind",
            "enum_invalid",
            "kind is employee, contractor or alumni",
        ));
    }
    if role.is_some_and(|r| !ROLES.contains(&r)) {
        return Err(invalid("human_role", "enum_invalid", "not a human role"));
    }
    if names
        .iter()
        .flatten()
        .any(|n| n.trim().is_empty() || n.chars().count() > 80)
    {
        return Err(invalid(
            "display_name",
            "out_of_range",
            "names are 1–80 characters",
        ));
    }
    if upwork.is_some_and(|u| !u.starts_with("https://")) {
        return Err(invalid(
            "upwork_url",
            "url_invalid",
            "upwork_url must be https",
        ));
    }
    Ok(())
}

/// Creates a person (draft).
pub async fn create(
    conn: &mut PgConnection,
    provider_id: Uuid,
    d: &PersonDraft,
) -> Result<PersonDef, CatalogError> {
    if !valid_slug(&d.slug) {
        return Err(invalid(
            "slug",
            "enum_invalid",
            "slug must match ^[a-z0-9][a-z0-9-]{1,62}$",
        ));
    }
    check(
        Some(&d.kind),
        d.human_role.as_deref(),
        &[
            Some(&d.first_name),
            Some(&d.last_name),
            Some(&d.display_name),
        ],
        d.upwork_url.as_deref(),
        d.ever_now_url.as_deref(),
    )?;
    let tr = json!({ "en": { "title": d.title, "bio": d.bio.clone().unwrap_or_default() } });
    sqlx::query(
        "INSERT INTO people (provider_id, slug, first_name, last_name, display_name, kind, human_role, country, upwork_url, \
           sold_alone_in_ops, position_order, tr, ever_now_url) \
         VALUES ($1, $2, $3, $4, $5, $6::person_kind, $7::human_role, $8, $9, $10, $11, $12, $13)",
    )
    .bind(provider_id)
    .bind(&d.slug)
    .bind(d.first_name.trim())
    .bind(d.last_name.trim())
    .bind(d.display_name.trim())
    .bind(&d.kind)
    .bind(&d.human_role)
    .bind(&d.country)
    .bind(&d.upwork_url)
    .bind(d.sold_alone_in_ops.unwrap_or(true))
    .bind(d.position_order.unwrap_or(0))
    .bind(tr)
    .bind(&d.ever_now_url)
    .execute(&mut *conn)
    .await?;
    get(conn, provider_id, &d.slug)
        .await?
        .ok_or(CatalogError::NotFound)
}

/// Applies `patch` when `if_match` is current.
pub async fn update(
    conn: &mut PgConnection,
    provider_id: Uuid,
    slug: &str,
    if_match: &str,
    p: &PersonPatch,
) -> Result<(PersonDef, PersonDef), CatalogError> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {COLUMNS} FROM people h JOIN providers p ON p.id = h.provider_id \
         WHERE h.slug = $2 AND h.provider_id = $1 AND h.provider_id = ANY (app_provider_ids()) AND h.archived_at IS NULL \
         FOR UPDATE OF h"
    )))
    .bind(provider_id)
    .bind(slug)
    .fetch_optional(&mut *conn)
    .await?;
    let Some(before) = row.as_ref().map(def_from).transpose()? else {
        return Err(CatalogError::NotFound);
    };
    if before.rev != if_match {
        return Err(CatalogError::Stale(before.rev));
    }
    // The portal sends the stored address back with every save: only a changed one is checked. An unchanged one
    // is kept as it is, even in a form no longer accepted on write (the old `https://now.ever.co/<handle>`, which
    // a server of an older release still writes during a rollout), so it never blocks an edit of anything else.
    let ever_now_url = p
        .ever_now_url
        .as_deref()
        .filter(|_| p.ever_now_url != before.ever_now_url);
    check(
        p.kind.as_deref(),
        p.human_role.as_deref(),
        &[
            p.first_name.as_deref(),
            p.last_name.as_deref(),
            p.display_name.as_deref(),
        ],
        p.upwork_url.as_deref(),
        ever_now_url,
    )?;
    let pick = |new: &Option<String>, old: &str| new.clone().unwrap_or_else(|| old.to_owned());
    let tr = json!({ "en": { "title": pick(&p.title, &before.title), "bio": pick(&p.bio, &before.bio) } });
    // Names, title, bio and links are what the public profile shows: an approved person of a
    // non-internal provider goes back to moderation on any such edit (catalogue-spec §9.3).
    let material = p.first_name.is_some()
        || p.last_name.is_some()
        || p.display_name.is_some()
        || p.title.is_some()
        || p.bio.is_some()
        || p.upwork_url.is_some()
        || p.ever_now_url.is_some();
    sqlx::query(
        "UPDATE people SET first_name = $3, last_name = $4, display_name = $5, kind = $6::person_kind, \
           human_role = $7::human_role, country = $8, upwork_url = $9, sold_alone_in_ops = $10, position_order = $11, tr = $12, \
           ever_now_url = $14, \
           moderation = CASE WHEN $13 AND moderation = 'approved' \
                              AND (SELECT kind FROM providers WHERE id = $1) <> 'internal' \
                             THEN 'pending'::moderation_state ELSE moderation END \
         WHERE slug = $2 AND provider_id = $1 AND provider_id = ANY (app_provider_ids())",
    )
    .bind(provider_id)
    .bind(slug)
    .bind(pick(&p.first_name, &before.first_name))
    .bind(pick(&p.last_name, &before.last_name))
    .bind(pick(&p.display_name, &before.display_name))
    .bind(pick(&p.kind, &before.kind))
    .bind(p.human_role.clone().or_else(|| before.human_role.clone()))
    .bind(p.country.clone().or_else(|| before.country.clone()))
    .bind(p.upwork_url.clone().or_else(|| before.upwork_url.clone()))
    .bind(p.sold_alone_in_ops.unwrap_or(before.sold_alone_in_ops))
    .bind(p.position_order.unwrap_or(before.position_order))
    .bind(tr)
    .bind(material)
    .bind(p.ever_now_url.clone().or_else(|| before.ever_now_url.clone()))
    .execute(&mut *conn)
    .await?;
    let after = get(conn, provider_id, slug)
        .await?
        .ok_or(CatalogError::NotFound)?;
    Ok((before, after))
}
