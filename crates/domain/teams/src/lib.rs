// SPDX-License-Identifier: Apache-2.0
//! Teams (tier T3; teams-spec §1, §3, §5; catalogue-spec §8; api-spec §4.1, §5A.2, §6.10): one
//! provider, mixed members — humans, operated agents each with its operator, automated agents
//! with the provider's acceptance — and a **billing mode mirrored from the Ever Now listing**
//! ("Billed per member" / "Billed as a team"), never set here; no price floor, no rate.
//!
//! Member changes never delete a row (D6): a member that leaves gets its `active_during` closed; the
//! composition guard (`teams_publishable()`) runs before a team is published.

#![allow(
    clippy::struct_excessive_bools,
    reason = "the DTOs carry the API's boolean flags (featured, listed, managed …)"
)]

use ever_ops_domain_catalog::public::{ProviderRef, TeamRef};
use ever_ops_domain_catalog::{CatalogError, EverNowLink, PersonRef, rev_of, valid_slug};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::postgres::PgRow;
use sqlx::{PgConnection, Row};
use utoipa::ToSchema;
use uuid::Uuid;

/// The label of a billing mode (teams-spec §3, verbatim on every surface).
#[must_use]
pub fn billing_mode_label(mode: &str) -> &'static str {
    if mode == "per_member" {
        "Billed per member"
    } else {
        "Billed as a team"
    }
}

/// The one-sentence explanation under the rate on every surface.
#[must_use]
pub fn billing_mode_explainer(mode: &str) -> &'static str {
    if mode == "per_member" {
        "You pay each member's own hourly rate, only for the minutes that member actually works. Idle members cost nothing."
    } else {
        "One team rate per hour. An hour counts whenever at least one team member is working."
    }
}

/// A member of a team.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct TeamMember {
    /// `team_members.id`.
    pub id: Uuid,
    /// `human` | `agent`.
    pub kind: String,
    /// The person's or agent's slug.
    pub slug: String,
    /// Display name.
    pub name: String,
    /// `lead` | `engineer` | `qa` | `pm` | `design` | `specialist`.
    pub role: String,
    /// Agent instances this seat holds.
    pub instances: i32,
    /// Agents: `true` = operated, `false` = automated.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub managed: Option<bool>,
    /// `human` | `operated` | `automated`.
    pub badge: String,
    /// The operator of an operated agent.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub operator: Option<PersonRef>,
    /// Not sold alone.
    pub team_only: bool,
}

/// A team (provider and staff DTO).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct TeamDef {
    /// Id.
    pub id: Uuid,
    /// The provider's slug.
    pub provider: String,
    /// Slug.
    pub slug: String,
    /// Name.
    pub name: String,
    /// Tagline.
    pub tagline: String,
    /// Description.
    pub description: String,
    /// What the team does.
    pub what_we_do: Vec<String>,
    /// The accountable lead.
    pub lead: PersonRef,
    /// `per_member` | `team_rate` — mirrored from the Ever Now listing, read-only here.
    pub billing_mode: String,
    /// "Billed per member" | "Billed as a team".
    pub billing_mode_label: String,
    /// The sentence under the rate.
    pub billing_mode_explainer: String,
    /// Customers at once (default 1).
    pub concurrency: i32,
    /// Trial pool size as mirrored (≤ 240 minutes).
    pub trial_minutes: i32,
    /// Listed.
    pub listed: bool,
    /// Featured.
    pub featured: bool,
    /// `team` + `operated` / `automated` when such members are in it.
    pub badges: Vec<String>,
    /// Current members.
    pub members: Vec<TeamMember>,
    /// Publication state.
    pub publication: String,
    /// Moderation state.
    pub moderation: String,
    /// Sort position.
    pub position_order: i32,
    /// The Ever Now team profile, once listed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ever_now: Option<EverNowLink>,
    /// The revision to send back as `If-Match`.
    pub rev: String,
}

const COLUMNS: &str = "t.id, p.slug::text AS provider, t.slug::text AS slug, t.name, t.tr, l.slug::text AS lead_slug, \
    l.display_name AS lead_display, t.billing_mode::text AS billing_mode, t.concurrency, t.trial_minutes, t.listed, \
    t.featured, t.publication::text AS publication, t.moderation::text AS moderation, t.position_order, t.updated_at";

const FROM: &str = "teams t JOIN providers p ON p.id = t.provider_id JOIN people l ON l.id = t.lead_operator_person_id";

fn tr_str(tr: &Value, field: &str) -> String {
    tr.get("en")
        .and_then(|en| en.get(field))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned()
}

fn tr_list(tr: &Value, field: &str) -> Vec<String> {
    tr.get("en")
        .and_then(|en| en.get(field))
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(ToOwned::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

fn def_from(r: &PgRow) -> Result<TeamDef, sqlx::Error> {
    let tr: Value = r.try_get("tr")?;
    let mode: String = r.try_get("billing_mode")?;
    Ok(TeamDef {
        id: r.try_get("id")?,
        provider: r.try_get("provider")?,
        slug: r.try_get("slug")?,
        name: r.try_get("name")?,
        tagline: tr_str(&tr, "tagline"),
        description: tr_str(&tr, "description"),
        what_we_do: tr_list(&tr, "what_we_do"),
        lead: PersonRef {
            slug: r.try_get("lead_slug")?,
            display: r.try_get("lead_display")?,
        },
        billing_mode_label: billing_mode_label(&mode).to_owned(),
        billing_mode_explainer: billing_mode_explainer(&mode).to_owned(),
        billing_mode: mode,
        concurrency: r.try_get("concurrency")?,
        trial_minutes: r.try_get("trial_minutes")?,
        listed: r.try_get("listed")?,
        featured: r.try_get("featured")?,
        badges: vec!["team".to_owned()],
        members: Vec::new(),
        publication: r.try_get("publication")?,
        moderation: r.try_get("moderation")?,
        position_order: r.try_get("position_order")?,
        ever_now: None,
        rev: rev_of(r.try_get("updated_at")?),
    })
}

/// The current members of a team. RLS decides visibility: on the public surface a member whose own
/// profile is not public (draft, pending, hidden) is left out instead of failing the whole read.
pub async fn members(conn: &mut PgConnection, team: Uuid) -> Result<Vec<TeamMember>, sqlx::Error> {
    let rows = sqlx::query(
        "SELECT tm.id, tm.member_kind::text AS kind, coalesce(h.slug, a.slug)::text AS slug, \
                coalesce(h.display_name, a.name) AS name, tm.role::text AS role, tm.instances, tm.managed, \
                o.slug::text AS operator_slug, o.display_name AS operator_display, tm.team_only \
         FROM team_members tm \
         LEFT JOIN people h ON h.id = tm.person_id \
         LEFT JOIN agent_profiles a ON a.id = tm.agent_profile_id \
         LEFT JOIN people o ON o.id = tm.operator_person_id \
         WHERE tm.team_id = $1 AND upper_inf(tm.active_during) \
           AND (tm.provider_id = ANY (app_provider_ids()) OR catalogue_subject_public('team', tm.team_id)) \
           AND (h.id IS NOT NULL OR a.id IS NOT NULL) \
         ORDER BY tm.position_order, tm.id",
    )
    .bind(team)
    .fetch_all(conn)
    .await?;
    rows.iter()
        .map(|r| {
            let kind: String = r.try_get("kind")?;
            let managed: Option<bool> = r.try_get("managed")?;
            let op: Option<String> = r.try_get("operator_slug")?;
            Ok(TeamMember {
                id: r.try_get("id")?,
                badge: match (kind.as_str(), managed) {
                    ("human", _) => "human",
                    (_, Some(true)) => "operated",
                    _ => "automated",
                }
                .to_owned(),
                kind,
                slug: r.try_get("slug")?,
                name: r.try_get("name")?,
                role: r.try_get("role")?,
                instances: r.try_get("instances")?,
                managed,
                operator: match op {
                    Some(slug) => Some(PersonRef {
                        slug,
                        display: r.try_get("operator_display")?,
                    }),
                    None => None,
                },
                team_only: r.try_get("team_only")?,
            })
        })
        .collect()
}

fn badges_of(members: &[TeamMember]) -> Vec<String> {
    let mut b = vec!["team".to_owned()];
    if members.iter().any(|m| m.managed == Some(true)) {
        b.push("operated".to_owned());
    }
    if members.iter().any(|m| m.managed == Some(false)) {
        b.push("automated".to_owned());
    }
    b
}

async fn complete(conn: &mut PgConnection, mut def: TeamDef) -> Result<TeamDef, CatalogError> {
    def.members = members(conn, def.id).await?;
    def.badges = badges_of(&def.members);
    let row = sqlx::query(
        "SELECT handle::text AS handle, profile_url, kind, badges, sync_state FROM ever_now_profile_links \
         WHERE subject_kind = 'team' AND subject_id = $1 AND archived_at IS NULL \
           AND (provider_id = ANY (app_provider_ids()) OR catalogue_subject_public('team', subject_id))",
    )
    .bind(def.id)
    .fetch_optional(&mut *conn)
    .await?;
    def.ever_now = row
        .map(|r| -> Result<EverNowLink, sqlx::Error> {
            Ok(EverNowLink {
                handle: r.try_get("handle")?,
                profile_url: r.try_get("profile_url")?,
                kind: r.try_get("kind")?,
                badges: r.try_get("badges")?,
                sync_state: r.try_get("sync_state")?,
            })
        })
        .transpose()?;
    Ok(def)
}

/// The provider's teams.
pub async fn list(
    conn: &mut PgConnection,
    provider_id: Uuid,
) -> Result<Vec<TeamDef>, CatalogError> {
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {COLUMNS} FROM {FROM} WHERE t.provider_id = $1 AND t.provider_id = ANY (app_provider_ids()) \
           AND t.archived_at IS NULL ORDER BY t.position_order, t.slug"
    )))
    .bind(provider_id)
    .fetch_all(&mut *conn)
    .await?;
    let mut out = Vec::with_capacity(rows.len());
    for r in &rows {
        out.push(complete(conn, def_from(r)?).await?);
    }
    Ok(out)
}

/// One team of the provider.
pub async fn get(
    conn: &mut PgConnection,
    provider_id: Uuid,
    slug: &str,
) -> Result<Option<TeamDef>, CatalogError> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {COLUMNS} FROM {FROM} WHERE t.slug = $2 AND t.provider_id = $1 AND t.provider_id = ANY (app_provider_ids()) \
           AND t.archived_at IS NULL"
    )))
    .bind(provider_id)
    .bind(slug)
    .fetch_optional(&mut *conn)
    .await?;
    match row {
        Some(r) => Ok(Some(complete(conn, def_from(&r)?).await?)),
        None => Ok(None),
    }
}

/// `POST …/catalog/teams` (no billing mode, no rate: both are the Ever Now listing's).
#[derive(Debug, Clone, Deserialize, Serialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct TeamDraft {
    /// Slug (global: the Ever Now handle space).
    pub slug: String,
    /// Name (3–40 characters).
    pub name: String,
    /// The lead: a person of this provider.
    pub lead: String,
    /// Tagline (≤ 80 characters).
    #[serde(default)]
    pub tagline: Option<String>,
    /// Description (≤ 1 200 characters).
    #[serde(default)]
    pub description: Option<String>,
    /// What the team does.
    #[serde(default)]
    pub what_we_do: Option<Vec<String>>,
    /// Customers at once (default 1).
    #[serde(default)]
    pub concurrency: Option<i32>,
    /// Category facet.
    #[serde(default)]
    pub category: Option<String>,
    /// Featured.
    #[serde(default)]
    pub featured: Option<bool>,
    /// Sort position.
    #[serde(default)]
    pub position_order: Option<i32>,
}

/// `PATCH …/catalog/teams/{slug}` (`billing_mode` is refused: it is mirrored from Ever Now).
#[derive(Debug, Clone, Default, Deserialize, Serialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct TeamPatch {
    /// Name.
    pub name: Option<String>,
    /// Lead (person slug).
    pub lead: Option<String>,
    /// Tagline.
    pub tagline: Option<String>,
    /// Description.
    pub description: Option<String>,
    /// What the team does.
    pub what_we_do: Option<Vec<String>>,
    /// Customers at once.
    pub concurrency: Option<i32>,
    /// Featured.
    pub featured: Option<bool>,
    /// Listed.
    pub listed: Option<bool>,
    /// Sort position.
    pub position_order: Option<i32>,
}

fn invalid(field: &'static str, code: &'static str, msg: &str) -> CatalogError {
    CatalogError::Invalid(field, code, msg.to_owned())
}

fn check(
    name: Option<&str>,
    tagline: Option<&str>,
    description: Option<&str>,
    concurrency: Option<i32>,
) -> Result<(), CatalogError> {
    if name.is_some_and(|n| !(3..=40).contains(&n.trim().chars().count())) {
        return Err(invalid(
            "name",
            "out_of_range",
            "a team name is 3–40 characters",
        ));
    }
    if tagline.is_some_and(|t| t.chars().count() > 80) {
        return Err(invalid(
            "tagline",
            "too_long",
            "a tagline is at most 80 characters",
        ));
    }
    if description.is_some_and(|d| d.chars().count() > 1_200) {
        return Err(invalid(
            "description",
            "too_long",
            "a description is at most 1 200 characters",
        ));
    }
    if concurrency.is_some_and(|c| !(1..=100).contains(&c)) {
        return Err(invalid(
            "concurrency",
            "out_of_range",
            "concurrency is 1–100",
        ));
    }
    Ok(())
}

/// Creates a team (draft).
pub async fn create(
    conn: &mut PgConnection,
    provider_id: Uuid,
    d: &TeamDraft,
) -> Result<TeamDef, CatalogError> {
    if !valid_slug(&d.slug) {
        return Err(invalid(
            "slug",
            "enum_invalid",
            "slug must match ^[a-z0-9][a-z0-9-]{1,62}$",
        ));
    }
    check(
        Some(&d.name),
        d.tagline.as_deref(),
        d.description.as_deref(),
        d.concurrency,
    )?;
    let lead = ever_ops_domain_catalog::agents::person_id(conn, provider_id, &d.lead).await?;
    let tr = json!({ "en": {
        "tagline": d.tagline.clone().unwrap_or_default(), "description": d.description.clone().unwrap_or_default(),
        "what_we_do": d.what_we_do.clone().unwrap_or_default(),
    }});
    sqlx::query(
        "INSERT INTO teams (provider_id, slug, name, category_slug, lead_operator_person_id, concurrency, featured, \
           position_order, tr) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)",
    )
    .bind(provider_id)
    .bind(&d.slug)
    .bind(d.name.trim())
    .bind(&d.category)
    .bind(lead)
    .bind(d.concurrency.unwrap_or(1))
    .bind(d.featured.unwrap_or(false))
    .bind(d.position_order.unwrap_or(0))
    .bind(tr)
    .execute(&mut *conn)
    .await?;
    get(conn, provider_id, &d.slug)
        .await?
        .ok_or(CatalogError::NotFound)
}

async fn locked_rev(
    conn: &mut PgConnection,
    provider_id: Uuid,
    slug: &str,
) -> Result<(Uuid, String), CatalogError> {
    let row = sqlx::query(
        "SELECT id, updated_at FROM teams WHERE slug = $2 AND provider_id = $1 AND provider_id = ANY (app_provider_ids()) \
           AND archived_at IS NULL FOR UPDATE",
    )
    .bind(provider_id)
    .bind(slug)
    .fetch_optional(conn)
    .await?;
    let Some(r) = row else {
        return Err(CatalogError::NotFound);
    };
    Ok((r.try_get("id")?, rev_of(r.try_get("updated_at")?)))
}

/// Applies `patch` when `if_match` is current.
pub async fn update(
    conn: &mut PgConnection,
    provider_id: Uuid,
    slug: &str,
    if_match: &str,
    p: &TeamPatch,
) -> Result<(TeamDef, TeamDef), CatalogError> {
    let (_, rev) = locked_rev(conn, provider_id, slug).await?;
    if rev != if_match {
        return Err(CatalogError::Stale(rev));
    }
    check(
        p.name.as_deref(),
        p.tagline.as_deref(),
        p.description.as_deref(),
        p.concurrency,
    )?;
    let before = get(conn, provider_id, slug)
        .await?
        .ok_or(CatalogError::NotFound)?;
    let lead = match &p.lead {
        Some(l) => Some(ever_ops_domain_catalog::agents::person_id(conn, provider_id, l).await?),
        None => None,
    };
    let pick = |new: &Option<String>, old: &str| new.clone().unwrap_or_else(|| old.to_owned());
    let tr = json!({ "en": {
        "tagline": pick(&p.tagline, &before.tagline), "description": pick(&p.description, &before.description),
        "what_we_do": p.what_we_do.clone().unwrap_or_else(|| before.what_we_do.clone()),
    }});
    // Everything the public card shows is material: an approved team of a non-internal provider goes
    // back to moderation on any such edit, published or not (an unpublish → edit → publish round trip
    // must not skip moderation, catalogue-spec §9.3).
    let material = p.name.is_some()
        || p.lead.is_some()
        || p.tagline.is_some()
        || p.description.is_some()
        || p.what_we_do.is_some();
    sqlx::query(
        "UPDATE teams SET name = $3, lead_operator_person_id = coalesce($4, lead_operator_person_id), concurrency = $5, \
           featured = $6, listed = $7, position_order = $8, tr = $9, \
           moderation = CASE WHEN $10 AND moderation = 'approved' \
                              AND (SELECT kind FROM providers WHERE id = $1) <> 'internal' \
                             THEN 'pending'::moderation_state ELSE moderation END \
         WHERE slug = $2 AND provider_id = $1 AND provider_id = ANY (app_provider_ids())",
    )
    .bind(provider_id)
    .bind(slug)
    .bind(p.name.as_deref().map_or(before.name.as_str(), str::trim))
    .bind(lead)
    .bind(p.concurrency.unwrap_or(before.concurrency))
    .bind(p.featured.unwrap_or(before.featured))
    .bind(p.listed.unwrap_or(before.listed))
    .bind(p.position_order.unwrap_or(before.position_order))
    .bind(tr)
    .bind(material)
    .execute(&mut *conn)
    .await?;
    if before.publication == "published" && lead.is_some() {
        refuse_if_incomplete(conn, before.id, false).await?;
    }
    let after = get(conn, provider_id, slug)
        .await?
        .ok_or(CatalogError::NotFound)?;
    Ok((before, after))
}

/// One member of `PUT …/catalog/teams/{slug}/members` (no rate: member rates are Ever Now's).
#[derive(Debug, Clone, Deserialize, Serialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct MemberInput {
    /// `human` | `agent`.
    pub member_kind: String,
    /// The person's or agent's slug (of this provider).
    #[serde(rename = "ref")]
    pub reference: String,
    /// `lead` | `engineer` | `qa` | `pm` | `design` | `specialist`.
    pub role: String,
    /// Instances this agent seat holds (default 1).
    #[serde(default)]
    pub instances: Option<i32>,
    /// The operator of an operated agent (person slug, certified for the agent).
    #[serde(default)]
    pub operator: Option<String>,
    /// Required (`true`) for an automated agent: the provider accepts responsibility.
    #[serde(default)]
    pub accept_responsibility: Option<bool>,
    /// Humans: share of hours (0–100). Absent on a member who stays: the stored share is kept (an
    /// editor that does not show the share never wipes it).
    #[serde(default)]
    pub hours_share_pct: Option<i32>,
    /// Not sold alone.
    #[serde(default)]
    pub team_only: Option<bool>,
}

/// `PUT …/catalog/teams/{slug}/members` body.
#[derive(Debug, Clone, Deserialize, Serialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct MembersInput {
    /// The complete new member list (members not in it leave; their history is kept).
    pub members: Vec<MemberInput>,
}

const ROLES: [&str; 6] = ["lead", "engineer", "qa", "pm", "design", "specialist"];

/// Replaces the current member list (validated: same provider, operated ⇒ operator, automated ⇒
/// accepted). Members that stay keep their row; members that leave get `active_during` closed.
#[allow(
    clippy::too_many_lines,
    reason = "one member list, two kinds, insert or keep each — kept in one place"
)]
pub async fn set_members(
    conn: &mut PgConnection,
    provider_id: Uuid,
    actor: Uuid,
    slug: &str,
    if_match: &str,
    input: &MembersInput,
) -> Result<TeamDef, CatalogError> {
    let (team, rev) = locked_rev(conn, provider_id, slug).await?;
    if rev != if_match {
        return Err(CatalogError::Stale(rev));
    }
    if input.members.len() > 30 {
        return Err(invalid("members", "out_of_range", "at most 30 members"));
    }
    // The live rows by what they point at (ids, not slugs: slugs are citext, and a member that stays
    // must keep its row — `member_rates` and `agent_instances.team_member_ref` point at it).
    let current: Vec<(Uuid, Option<Uuid>, Option<Uuid>)> = sqlx::query_as(
        "SELECT id, person_id, agent_profile_id FROM team_members \
         WHERE team_id = $2 AND provider_id = $1 AND provider_id = ANY (app_provider_ids()) AND upper_inf(active_during)",
    )
    .bind(provider_id)
    .bind(team)
    .fetch_all(&mut *conn)
    .await?;
    let mut keep: Vec<Uuid> = Vec::new();
    let mut seen: Vec<Uuid> = Vec::new();
    let mut once = |id: Uuid| {
        if seen.contains(&id) {
            return Err(invalid(
                "members.ref",
                "duplicate",
                "a member is listed twice",
            ));
        }
        seen.push(id);
        Ok(())
    };
    for (pos, m) in input.members.iter().enumerate() {
        if !ROLES.contains(&m.role.as_str()) {
            return Err(invalid(
                "members.role",
                "enum_invalid",
                "role is lead, engineer, qa, pm, design or specialist",
            ));
        }
        let position = i32::try_from(pos).unwrap_or(i32::MAX);
        match m.member_kind.as_str() {
            "human" => {
                let person =
                    ever_ops_domain_catalog::agents::person_id(conn, provider_id, &m.reference)
                        .await?;
                once(person)?;
                if let Some((existing, _, _)) = current.iter().find(|c| c.1 == Some(person)) {
                    sqlx::query(
                        "UPDATE team_members SET role = $3::team_member_role, hours_share_pct = COALESCE($4, hours_share_pct), team_only = $5, \
                           position_order = $6 WHERE id = $2 AND provider_id = $1 AND provider_id = ANY (app_provider_ids())",
                    )
                    .bind(provider_id)
                    .bind(existing)
                    .bind(&m.role)
                    .bind(m.hours_share_pct)
                    .bind(m.team_only.unwrap_or(false))
                    .bind(position)
                    .execute(&mut *conn)
                    .await?;
                    keep.push(*existing);
                } else {
                    let id: Uuid = sqlx::query_scalar(
                        "INSERT INTO team_members (team_id, provider_id, member_kind, person_id, role, instances, \
                           hours_share_pct, team_only, position_order) \
                         VALUES ($1, $2, 'human', $3, $4::team_member_role, 0, $5, $6, $7) RETURNING id",
                    )
                    .bind(team)
                    .bind(provider_id)
                    .bind(person)
                    .bind(&m.role)
                    .bind(m.hours_share_pct)
                    .bind(m.team_only.unwrap_or(false))
                    .bind(position)
                    .fetch_one(&mut *conn)
                    .await?;
                    keep.push(id);
                }
            }
            "agent" => {
                let agent: Option<(Uuid, bool)> = sqlx::query_as(
                    "SELECT id, managed FROM agent_profiles WHERE slug = $2 AND provider_id = $1 \
                       AND provider_id = ANY (app_provider_ids()) AND archived_at IS NULL",
                )
                .bind(provider_id)
                .bind(&m.reference)
                .fetch_optional(&mut *conn)
                .await?;
                let Some((agent, managed)) = agent else {
                    return Err(CatalogError::ProviderMismatch(format!(
                        "agent `{}` is not an agent of this provider",
                        m.reference
                    )));
                };
                once(agent)?;
                let operator = if managed {
                    let Some(op) = &m.operator else {
                        return Err(invalid(
                            "members.operator",
                            "required",
                            "an operated agent member needs its operator",
                        ));
                    };
                    let person =
                        ever_ops_domain_catalog::agents::person_id(conn, provider_id, op).await?;
                    let certified: bool = sqlx::query_scalar(
                        "SELECT EXISTS (SELECT 1 FROM operator_certifications WHERE provider_id = $1 \
                           AND person_id = $2 AND agent_profile_id = $3 AND revoked_at IS NULL)",
                    )
                    .bind(provider_id)
                    .bind(person)
                    .bind(agent)
                    .fetch_one(&mut *conn)
                    .await?;
                    if !certified {
                        return Err(invalid(
                            "members.operator",
                            "not_certified",
                            "the operator holds no live certification for this agent",
                        ));
                    }
                    Some(person)
                } else {
                    if m.operator.is_some() {
                        return Err(invalid(
                            "members.operator",
                            "enum_invalid",
                            "an automated agent has no operator",
                        ));
                    }
                    if m.accept_responsibility != Some(true) {
                        return Err(CatalogError::UnmanagedNotAccepted);
                    }
                    None
                };
                if let Some((existing, _, _)) = current.iter().find(|c| c.2 == Some(agent)) {
                    // `managed` follows the profile (it may have switched since the member was added).
                    sqlx::query(
                        "UPDATE team_members SET role = $3::team_member_role, instances = $4, operator_person_id = $5, \
                           team_only = $6, position_order = $7, managed = $9, \
                           unmanaged_accepted_by = CASE WHEN $9 THEN NULL ELSE coalesce(unmanaged_accepted_by, $8) END, \
                           unmanaged_accepted_at = CASE WHEN $9 THEN NULL ELSE coalesce(unmanaged_accepted_at, now()) END \
                         WHERE id = $2 AND provider_id = $1 AND provider_id = ANY (app_provider_ids())",
                    )
                    .bind(provider_id)
                    .bind(existing)
                    .bind(&m.role)
                    .bind(m.instances.unwrap_or(1))
                    .bind(operator)
                    .bind(m.team_only.unwrap_or(false))
                    .bind(position)
                    .bind(actor)
                    .bind(managed)
                    .execute(&mut *conn)
                    .await?;
                    keep.push(*existing);
                } else {
                    let id: Uuid = sqlx::query_scalar(
                        "INSERT INTO team_members (team_id, provider_id, member_kind, agent_profile_id, role, instances, \
                           managed, operator_person_id, unmanaged_accepted_by, unmanaged_accepted_at, team_only, position_order) \
                         VALUES ($1, $2, 'agent', $3, $4::team_member_role, $5, $6, $7, \
                                 CASE WHEN $6 THEN NULL ELSE $8::uuid END, CASE WHEN $6 THEN NULL ELSE now() END, $9, $10) \
                         RETURNING id",
                    )
                    .bind(team)
                    .bind(provider_id)
                    .bind(agent)
                    .bind(&m.role)
                    .bind(m.instances.unwrap_or(1))
                    .bind(managed)
                    .bind(operator)
                    .bind(actor)
                    .bind(m.team_only.unwrap_or(false))
                    .bind(position)
                    .fetch_one(&mut *conn)
                    .await?;
                    keep.push(id);
                }
            }
            _ => {
                return Err(invalid(
                    "members.member_kind",
                    "enum_invalid",
                    "member_kind is human or agent",
                ));
            }
        }
    }
    for (gone, _, _) in current.iter().filter(|c| !keep.contains(&c.0)) {
        sqlx::query(
            "UPDATE team_members SET active_during = tstzrange(lower(active_during), now()) \
             WHERE id = $2 AND provider_id = $1 AND provider_id = ANY (app_provider_ids()) AND upper_inf(active_during)",
        )
        .bind(provider_id)
        .bind(gone)
        .execute(&mut *conn)
        .await?;
    }
    // A member change is a new team version: bump the revision (and send an approved team of a
    // non-internal provider back to moderation, catalogue-spec §8.4).
    let published: bool = sqlx::query_scalar(
        "UPDATE teams SET updated_at = now(), \
           moderation = CASE WHEN moderation = 'approved' \
                              AND (SELECT kind FROM providers WHERE id = $1) <> 'internal' \
                             THEN 'pending'::moderation_state ELSE moderation END \
         WHERE id = $2 AND provider_id = $1 AND provider_id = ANY (app_provider_ids()) \
         RETURNING publication = 'published'",
    )
    .bind(provider_id)
    .bind(team)
    .fetch_one(&mut *conn)
    .await?;
    // A published team stays structurally sound: a change that breaks the guard (no lead member, an
    // uncertified operator …) is refused and the caller's transaction rolls back, so an internal
    // provider's auto-approved team never goes public broken.
    if published {
        refuse_if_incomplete(conn, team, false).await?;
    }
    get(conn, provider_id, slug)
        .await?
        .ok_or(CatalogError::NotFound)
}

/// The composition guard result (`teams_publishable()`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct Composition {
    /// Publishable.
    pub ok: bool,
    /// What keeps it from being publishable (empty when ok). No price floor.
    pub checks: Vec<String>,
}

/// Runs the composition guard for a team of the provider.
pub async fn check_composition(
    conn: &mut PgConnection,
    provider_id: Uuid,
    slug: &str,
) -> Result<Composition, CatalogError> {
    let team: Option<Uuid> = sqlx::query_scalar(
        "SELECT id FROM teams WHERE slug = $2 AND provider_id = $1 AND provider_id = ANY (app_provider_ids()) AND archived_at IS NULL",
    )
    .bind(provider_id)
    .bind(slug)
    .fetch_optional(&mut *conn)
    .await?;
    let Some(team) = team else {
        return Err(CatalogError::NotFound);
    };
    let checks = problems(conn, team, true).await?;
    Ok(Composition {
        ok: checks.is_empty(),
        checks,
    })
}

/// What keeps a team from being public: the database guard (`teams_publishable()`: members, lead
/// member, releases, certifications, acceptances) and, with `moderated`, the publication rule that
/// every name and photo on the card went through moderation — the lead and every current member
/// must be published and approved themselves (a `team_only` member is published but not sold
/// alone). Later changes keep the structural guard only: a member that is not public is left off
/// the public card (see [`members`]), and a member change sends the team back to moderation.
async fn problems(
    conn: &mut PgConnection,
    team: Uuid,
    moderated: bool,
) -> Result<Vec<String>, CatalogError> {
    let mut checks: Vec<String> = sqlx::query_scalar("SELECT teams_publishable($1)")
        .bind(team)
        .fetch_one(&mut *conn)
        .await?;
    if !moderated {
        return Ok(checks);
    }
    let hidden: Vec<(String, String)> = sqlx::query_as(
        "SELECT tm.member_kind::text, coalesce(h.slug, a.slug)::text \
         FROM team_members tm LEFT JOIN people h ON h.id = tm.person_id \
         LEFT JOIN agent_profiles a ON a.id = tm.agent_profile_id \
         WHERE tm.team_id = $1 AND upper_inf(tm.active_during) AND tm.provider_id = ANY (app_provider_ids()) \
           AND NOT catalogue_subject_public(tm.member_kind::text, coalesce(tm.person_id, tm.agent_profile_id)) \
         ORDER BY 2",
    )
    .bind(team)
    .fetch_all(&mut *conn)
    .await?;
    for (kind, slug) in hidden {
        checks.push(format!(
            "{kind} {slug} is not published and approved: its name and photo would appear on the team card"
        ));
    }
    let lead: Option<String> = sqlx::query_scalar(
        "SELECT l.slug::text FROM teams t JOIN people l ON l.id = t.lead_operator_person_id \
         WHERE t.id = $1 AND t.provider_id = ANY (app_provider_ids()) AND NOT catalogue_subject_public('person', l.id)",
    )
    .bind(team)
    .fetch_optional(&mut *conn)
    .await?;
    if let Some(slug) = lead {
        checks.push(format!("the lead {slug} is not published and approved"));
    }
    Ok(checks)
}

async fn refuse_if_incomplete(
    conn: &mut PgConnection,
    team: Uuid,
    moderated: bool,
) -> Result<(), CatalogError> {
    let checks = problems(conn, team, moderated).await?;
    if checks.is_empty() {
        Ok(())
    } else {
        Err(CatalogError::TeamIncomplete(checks))
    }
}

/// Locks the team row, then runs the guard: no member change can commit between the check and the
/// publication that follows in the same transaction.
pub async fn guard_publishable(
    conn: &mut PgConnection,
    provider_id: Uuid,
    slug: &str,
) -> Result<(), CatalogError> {
    let (team, _) = locked_rev(conn, provider_id, slug).await?;
    refuse_if_incomplete(conn, team, true).await
}

/// A team's public card (no price, no availability).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct TeamCard {
    /// Slug.
    pub slug: String,
    /// Name.
    pub name: String,
    /// Tagline.
    pub tagline: String,
    /// "operated by …".
    pub provider: ProviderRef,
    /// `team` (+ `operated` / `automated`).
    pub badges: Vec<String>,
    /// `per_member` | `team_rate` (mirrored from Ever Now).
    pub billing_mode: String,
    /// "Billed per member" | "Billed as a team".
    pub billing_mode_label: String,
    /// The sentence under the rate.
    pub billing_mode_explainer: String,
    /// The lead.
    pub lead: PersonRef,
    /// Members (human / operated / automated badges; operators named).
    pub members: Vec<TeamMember>,
    /// Customers at once.
    pub concurrency: i32,
    /// Featured.
    pub featured: bool,
    /// The Ever Now team profile.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ever_now: Option<EverNowLink>,
    /// Description (detail only).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// What the team does (detail only).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub what_we_do: Option<Vec<String>>,
}

const PUBLIC: &str = "t.publication = 'published' AND t.moderation = 'approved' AND t.archived_at IS NULL AND t.listed \
    AND p.status = 'active' AND p.archived_at IS NULL";

async fn public_rows(
    conn: &mut PgConnection,
    filter: &str,
    bind: Option<&str>,
    detail: bool,
) -> Result<Vec<TeamCard>, CatalogError> {
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "/* tenancy: public read — published + approved */ SELECT {COLUMNS}, p.display_name AS provider_name, \
           p.website_url AS provider_site FROM {FROM} WHERE {PUBLIC} AND {filter} ORDER BY p.slug, t.position_order, t.slug"
    )))
    .bind(bind)
    .fetch_all(&mut *conn)
    .await?;
    let mut out = Vec::with_capacity(rows.len());
    for r in &rows {
        let provider = ProviderRef {
            slug: r.try_get("provider")?,
            name: r.try_get("provider_name")?,
            website_url: r.try_get("provider_site")?,
        };
        let d = complete(conn, def_from(r)?).await?;
        out.push(TeamCard {
            slug: d.slug,
            name: d.name,
            tagline: d.tagline,
            provider,
            badges: d.badges,
            billing_mode: d.billing_mode,
            billing_mode_label: d.billing_mode_label,
            billing_mode_explainer: d.billing_mode_explainer,
            lead: d.lead,
            members: d.members,
            concurrency: d.concurrency,
            featured: d.featured,
            ever_now: d.ever_now.filter(|l| l.sync_state == "active"),
            description: detail.then_some(d.description),
            what_we_do: detail.then_some(d.what_we_do),
        });
    }
    Ok(out)
}

/// Published teams, optionally of one provider.
pub async fn public_list(
    conn: &mut PgConnection,
    provider: Option<&str>,
) -> Result<Vec<TeamCard>, CatalogError> {
    public_rows(conn, "($1::text IS NULL OR p.slug = $1)", provider, false).await
}

/// One published team.
pub async fn public_get(
    conn: &mut PgConnection,
    slug: &str,
) -> Result<Option<TeamCard>, CatalogError> {
    Ok(public_rows(conn, "t.slug = $1", Some(slug), true)
        .await?
        .into_iter()
        .next())
}

/// Published teams of one provider, with details (feed).
pub async fn public_of(
    conn: &mut PgConnection,
    provider_slug: &str,
) -> Result<Vec<TeamCard>, CatalogError> {
    public_rows(conn, "p.slug = $1", Some(provider_slug), true).await
}

/// The teams of an agent or person, as public references (unused fields stay private).
#[must_use]
pub fn refs(cards: &[TeamCard]) -> Vec<TeamRef> {
    cards
        .iter()
        .map(|c| TeamRef {
            slug: c.slug.clone(),
            name: c.name.clone(),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn billing_mode_copy_is_verbatim() {
        assert_eq!(billing_mode_label("per_member"), "Billed per member");
        assert_eq!(billing_mode_label("team_rate"), "Billed as a team");
        assert!(billing_mode_explainer("team_rate").starts_with("One team rate per hour."));
        assert!(billing_mode_explainer("per_member").ends_with("Idle members cost nothing."));
    }
}
