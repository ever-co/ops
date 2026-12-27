// SPDX-License-Identifier: Apache-2.0
//! Agent releases registered by their provider from `agent.lock.json` (api-spec §5A.3 `POST
//! /releases`; agent-repo-spec §9; the template's copy-in note), and operator certifications per agent
//! (§5A.3 `/operators/{person}/certifications`; certification is per agent, an operator and the
//! agent belong to the same provider).
//!
//! A release is immutable once registered (the database refuses any change but its status). The
//! manifest's listing proposal (`pricing.rate_cents` …) is dropped before storage: prices are Ever
//! Now's (Now-vs-Ops).

use serde::{Deserialize, Serialize};
use serde_json::json;
use sqlx::{PgConnection, Row};
use time::OffsetDateTime;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::CatalogError;
use crate::lock::{self, LockError};

/// A release as its provider sees it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct ReleaseDef {
    /// Id.
    pub id: Uuid,
    /// The agent.
    pub agent: String,
    /// `x.y.z` or `x.y.z-pre`.
    pub version: String,
    /// `dev` | `stage` | `stable`.
    pub channel: String,
    /// `available` | `deprecated` | `blocked`.
    pub status: String,
    /// The git tag.
    pub git_tag: String,
    /// The tagged commit.
    pub git_sha: String,
    /// SHA-256 of the imported lock, if any.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lock_sha256: Option<String>,
    /// `true` = operated, per the manifest.
    pub managed: Option<bool>,
    /// The agent's current release.
    pub current: bool,
    /// Registered.
    #[serde(with = "time::serde::rfc3339")]
    #[schema(value_type = String, format = DateTime)]
    pub released_at: OffsetDateTime,
}

const COLS: &str = "r.id, a.slug::text AS agent, r.version, r.channel, r.status, r.git_tag, r.git_sha::text AS git_sha, \
    r.lock_sha256, (r.manifest->'agent'->>'mode') AS mode, a.current_release_id = r.id AS current, r.released_at";

fn def_from(r: &sqlx::postgres::PgRow) -> Result<ReleaseDef, sqlx::Error> {
    let mode: Option<String> = r.try_get("mode")?;
    Ok(ReleaseDef {
        id: r.try_get("id")?,
        agent: r.try_get("agent")?,
        version: r.try_get("version")?,
        channel: r.try_get("channel")?,
        status: r.try_get("status")?,
        git_tag: r.try_get("git_tag")?,
        git_sha: r.try_get("git_sha")?,
        lock_sha256: r.try_get("lock_sha256")?,
        managed: mode.map(|m| m == "operated"),
        current: r.try_get::<Option<bool>, _>("current")?.unwrap_or(false),
        released_at: r.try_get("released_at")?,
    })
}

/// The releases of one of the provider's agents, newest first.
///
/// # Errors
/// [`CatalogError::NotFound`] for an agent outside the provider.
pub async fn list(
    conn: &mut PgConnection,
    provider: Uuid,
    slug: &str,
) -> Result<Vec<ReleaseDef>, CatalogError> {
    let agent: Option<Uuid> = sqlx::query_scalar(
        "SELECT id FROM agent_profiles WHERE slug = $2 AND provider_id = $1 AND provider_id = ANY (app_provider_ids()) \
           AND archived_at IS NULL",
    )
    .bind(provider)
    .bind(slug)
    .fetch_optional(&mut *conn)
    .await?;
    let agent = agent.ok_or(CatalogError::NotFound)?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {COLS} FROM agent_releases r JOIN agent_profiles a ON a.id = r.agent_profile_id \
         WHERE r.agent_profile_id = $1 AND r.provider_id = $2 ORDER BY r.released_at DESC, r.id"
    )))
    .bind(agent)
    .bind(provider)
    .fetch_all(conn)
    .await?;
    Ok(rows.iter().map(def_from).collect::<Result<_, _>>()?)
}

/// Every release of the provider's agents, newest first (the provider portal's `/releases`, admin-spec
/// §4A.3).
///
/// # Errors
/// Database failures.
pub async fn list_all(
    conn: &mut PgConnection,
    provider: Uuid,
) -> Result<Vec<ReleaseDef>, CatalogError> {
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {COLS} FROM agent_releases r JOIN agent_profiles a ON a.id = r.agent_profile_id \
         WHERE r.provider_id = $1 AND r.provider_id = ANY (app_provider_ids()) AND a.archived_at IS NULL \
         ORDER BY r.released_at DESC, a.slug, r.id"
    )))
    .bind(provider)
    .fetch_all(conn)
    .await?;
    Ok(rows.iter().map(def_from).collect::<Result<_, _>>()?)
}

/// `POST /v1/provider/{provider}/releases`: a release from its `agent.lock.json` (the agent repo's CI
/// may call it with a provider key). The lock is the file the kit writes (`ever-ops-agent lock`): its
/// manifest is validated against `agent.v1.json`; its `pricing` proposal is never stored.
#[derive(Debug, Clone, Deserialize, Serialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct NewRelease {
    /// The release tag (`v0.1.0-rc.1`).
    pub git_tag: String,
    /// The tagged commit (40 hex).
    pub git_sha: String,
    /// The `agent.lock.json` **file's text** as `ever-ops-agent lock` wrote it (its SHA-256 is the
    /// registry's `lock_sha256`).
    pub lock: String,
    /// Make it the agent's current release (the default for a `stable` release; a `stage` release only
    /// when asked — rc releases serve trials and internal clients; a `dev` release never).
    #[serde(default)]
    pub set_current: Option<bool>,
}

/// Registers a release for the lock's agent (provider-scoped transaction).
///
/// # Errors
/// [`CatalogError::Invalid`] for a lock that does not parse, names another provider or another mode
/// than the catalogue (`managed_mismatch`); [`CatalogError::NotFound`] for an agent outside the
/// provider; [`CatalogError::InvalidState`] for a version already registered (releases are immutable).
#[allow(
    clippy::too_many_lines,
    reason = "one checked sequence: lock, agent, mode, version, insert"
)]
pub async fn register(
    conn: &mut PgConnection,
    provider: Uuid,
    provider_slug: &str,
    r: &NewRelease,
) -> Result<ReleaseDef, CatalogError> {
    let invalid = |code: &'static str, msg: String| CatalogError::Invalid("lock", code, msg);
    if !(r.git_sha.len() == 40 && r.git_sha.bytes().all(|b| b.is_ascii_hexdigit())) {
        return Err(CatalogError::Invalid(
            "git_sha",
            "enum_invalid",
            "git_sha is a full 40-hex commit sha".to_owned(),
        ));
    }
    if r.git_tag.trim().is_empty() || r.git_tag.len() > 100 {
        return Err(CatalogError::Invalid(
            "git_tag",
            "out_of_range",
            "git_tag is 1–100 characters".to_owned(),
        ));
    }
    let parsed = lock::parse(r.lock.as_bytes()).map_err(|e| match e {
        LockError::Schema(errors) => invalid("schema_invalid", errors.join("; ")),
        other => invalid("enum_invalid", other.to_string()),
    })?;
    // V10 / V25 on the server: the platform floor holds whatever the agent repo's CI checked
    crate::policy::check(&parsed.manifest, parsed.managed)
        .map_err(|(code, msg)| invalid(code, msg))?;
    // V15 / V16 (agent-repo-spec §3.4, §8.1): the tag is `v<version>`; an rc version is a `stage` (or `dev`)
    // release, a plain version a `stable` (or `dev`) one
    if r.git_tag.trim() != format!("v{}", parsed.version) {
        return Err(invalid(
            "tag_mismatch",
            format!(
                "git_tag `{}` is not `v{}` (V15)",
                r.git_tag.trim(),
                parsed.version
            ),
        ));
    }
    let pre = parsed.version.contains('-');
    let channel_ok = matches!(
        (pre, parsed.channel.as_str()),
        (true, "stage" | "dev") | (false, "stable" | "dev")
    );
    if !channel_ok {
        return Err(invalid(
            "channel_mismatch",
            format!(
                "version {} cannot be a `{}` release (V16)",
                parsed.version, parsed.channel
            ),
        ));
    }
    let set_current = match (parsed.channel.as_str(), r.set_current) {
        ("dev", Some(true)) => {
            return Err(invalid(
                "channel_mismatch",
                "a dev release never becomes an agent's current release (internal instances only)"
                    .to_owned(),
            ));
        }
        ("stable", None) => true,
        (_, wanted) => wanted.unwrap_or(false),
    };
    if parsed.provider != provider_slug {
        return Err(CatalogError::ProviderMismatch(format!(
            "the lock names provider `{}`, not `{provider_slug}`",
            parsed.provider
        )));
    }
    let agent = sqlx::query(
        "SELECT id, managed FROM agent_profiles WHERE slug = $2 AND provider_id = $1 AND provider_id = ANY (app_provider_ids()) \
           AND archived_at IS NULL FOR UPDATE",
    )
    .bind(provider)
    .bind(&parsed.slug)
    .fetch_optional(&mut *conn)
    .await?
    .ok_or(CatalogError::NotFound)?;
    let agent_id: Uuid = agent.try_get("id")?;
    let managed: bool = agent.try_get("managed")?;
    if managed != parsed.managed {
        return Err(invalid(
            "managed_mismatch",
            format!(
                "the catalogue says {} but the manifest's agent.mode says {}: the catalogue is authoritative \
                 — switch one of them",
                if managed { "operated" } else { "automated" },
                if parsed.managed {
                    "operated"
                } else {
                    "automated"
                },
            ),
        ));
    }
    let exists: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM agent_releases WHERE agent_profile_id = $1 AND version = $2 AND provider_id = $3)",
    )
    .bind(agent_id)
    .bind(&parsed.version)
    .bind(provider)
    .fetch_one(&mut *conn)
    .await?;
    if exists {
        return Err(CatalogError::InvalidState(format!(
            "version {} is already registered; releases are immutable",
            parsed.version
        )));
    }
    let id: Uuid = sqlx::query_scalar(
        "INSERT INTO agent_releases (agent_profile_id, provider_id, version, git_tag, git_sha, manifest, eval_report, \
           changelog_md, base_image, status, channel, lock_sha256, manifest_sha256, runtime_digest) \
         VALUES ($1, $2, $3, $4, lower($5), $6, $7, '', $8, 'available', $9, $10, $11, $12) RETURNING id",
    )
    .bind(agent_id)
    .bind(provider)
    .bind(&parsed.version)
    .bind(r.git_tag.trim())
    .bind(&r.git_sha)
    .bind(parsed.stored_manifest())
    .bind(json!({ "source": "provider_api", "kit_version": parsed.kit_version, "features": parsed.features }))
    .bind(parsed.min_image.clone().unwrap_or_else(|| "unknown".to_owned()))
    .bind(&parsed.channel)
    .bind(&parsed.lock_sha256)
    .bind(&parsed.manifest_sha256)
    .bind(&parsed.runtime_digest)
    .fetch_one(&mut *conn)
    .await?;
    if set_current {
        sqlx::query(
            "UPDATE agent_profiles SET current_release_id = $2 WHERE id = $1 AND provider_id = $3 \
               AND provider_id = ANY (app_provider_ids())",
        )
        .bind(agent_id)
        .bind(id)
        .bind(provider)
        .execute(&mut *conn)
        .await?;
    }
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {COLS} FROM agent_releases r JOIN agent_profiles a ON a.id = r.agent_profile_id \
         WHERE r.id = $1 AND r.provider_id = $2"
    )))
    .bind(id)
    .bind(provider)
    .fetch_one(conn)
    .await?;
    Ok(def_from(&row)?)
}

// ── operator certifications ──────────────────────────────────────────────────────────────────

/// `POST …/operators/{person}/certifications`.
#[derive(Debug, Clone, Deserialize, Serialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct NewCertification {
    /// The agent (slug, this provider's).
    pub agent_slug: String,
    /// Evidence (an eval run, a supervised engagement).
    #[serde(default)]
    pub evidence_url: Option<String>,
}

/// A live certification.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct Certification {
    /// The operator (person slug).
    pub person: String,
    /// The agent.
    pub agent: String,
    /// Since.
    #[serde(with = "time::serde::rfc3339")]
    #[schema(value_type = String, format = DateTime)]
    pub certified_at: OffsetDateTime,
    /// Revoked at (never deleted).
    #[serde(
        with = "time::serde::rfc3339::option",
        skip_serializing_if = "Option::is_none"
    )]
    #[schema(value_type = Option<String>, format = DateTime)]
    pub revoked_at: Option<OffsetDateTime>,
}

async fn ids(
    conn: &mut PgConnection,
    provider: Uuid,
    person: &str,
    agent: &str,
) -> Result<(Uuid, Uuid), CatalogError> {
    let row = sqlx::query(
        "SELECT (SELECT id FROM people WHERE slug = $2 AND provider_id = $1 AND archived_at IS NULL) AS person, \
                (SELECT id FROM agent_profiles WHERE slug = $3 AND provider_id = $1 AND archived_at IS NULL) AS agent \
         WHERE $1 = ANY (app_provider_ids())",
    )
    .bind(provider)
    .bind(person)
    .bind(agent)
    .fetch_optional(conn)
    .await?;
    let Some(row) = row else {
        return Err(CatalogError::NotFound);
    };
    match (
        row.try_get::<Option<Uuid>, _>("person")?,
        row.try_get::<Option<Uuid>, _>("agent")?,
    ) {
        (Some(p), Some(a)) => Ok((p, a)),
        _ => Err(CatalogError::NotFound),
    }
}

async fn cert_view(
    conn: &mut PgConnection,
    person: Uuid,
    agent: Uuid,
) -> Result<Certification, CatalogError> {
    let row = sqlx::query(
        "SELECT h.slug::text AS person, a.slug::text AS agent, c.certified_at, c.revoked_at FROM operator_certifications c \
         JOIN people h ON h.id = c.person_id JOIN agent_profiles a ON a.id = c.agent_profile_id \
         WHERE c.person_id = $1 AND c.agent_profile_id = $2 AND c.provider_id = ANY (app_provider_ids())",
    )
    .bind(person)
    .bind(agent)
    .fetch_one(conn)
    .await?;
    Ok(Certification {
        person: row.try_get("person")?,
        agent: row.try_get("agent")?,
        certified_at: row.try_get("certified_at")?,
        revoked_at: row.try_get("revoked_at")?,
    })
}

/// One operator of a provider as its portal shows it (admin-spec §4A.3 `/operators`; api-spec §5A.3
/// `GET /operators`): the live certifications and what the person drives. Load figures (open
/// queue, review latency) are not built yet.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct OperatorView {
    /// The person's slug.
    pub slug: String,
    /// "Rhea S.".
    pub display_name: String,
    /// Title.
    pub title: String,
    /// Live certifications (agent slugs), oldest first.
    pub certified_for: Vec<Certification>,
    /// Agents whose default operator this person is.
    pub default_for: Vec<String>,
    /// Live team seats this person drives (operated agents in teams).
    pub team_seats: i64,
    /// Whether the person holds a live operator membership (signs in, works in the console). A catalogue
    /// operator certified by the roster import is listed before their first sign-in.
    pub member: bool,
}

/// The provider's operators — people with a live operator membership (`people.is_operator`) or a live
/// certification — with their live certifications.
///
/// # Errors
/// Database failures.
pub async fn operators(
    conn: &mut PgConnection,
    provider: Uuid,
) -> Result<Vec<OperatorView>, CatalogError> {
    let rows = sqlx::query(
        "SELECT h.id, h.slug::text AS slug, h.display_name, COALESCE(h.tr->'en'->>'title', '') AS title, h.is_operator, \
           COALESCE((SELECT array_agg(a.slug::text ORDER BY a.slug) FROM agent_profiles a \
                      WHERE a.default_operator_person_id = h.id AND a.provider_id = h.provider_id \
                        AND a.archived_at IS NULL), '{}') AS default_for, \
           (SELECT count(*) FROM team_members m WHERE m.operator_person_id = h.id AND m.provider_id = h.provider_id \
              AND upper_inf(m.active_during)) AS team_seats \
         FROM people h WHERE h.provider_id = $1 AND h.provider_id = ANY (app_provider_ids()) AND h.archived_at IS NULL \
           AND (h.is_operator OR EXISTS (SELECT 1 FROM operator_certifications c WHERE c.person_id = h.id \
                                           AND c.provider_id = h.provider_id AND c.revoked_at IS NULL)) \
         ORDER BY h.position_order, h.slug",
    )
    .bind(provider)
    .fetch_all(&mut *conn)
    .await?;
    let certs = sqlx::query(
        "SELECT h.slug::text AS person, a.slug::text AS agent, c.certified_at, c.revoked_at FROM operator_certifications c \
         JOIN people h ON h.id = c.person_id JOIN agent_profiles a ON a.id = c.agent_profile_id \
         WHERE c.provider_id = $1 AND c.provider_id = ANY (app_provider_ids()) AND c.revoked_at IS NULL \
           AND a.archived_at IS NULL ORDER BY c.certified_at, a.slug",
    )
    .bind(provider)
    .fetch_all(&mut *conn)
    .await?;
    let mut out = Vec::with_capacity(rows.len());
    for r in &rows {
        let slug: String = r.try_get("slug")?;
        let certified_for = certs
            .iter()
            .filter(|c| c.try_get::<String, _>("person").is_ok_and(|p| p == slug))
            .map(|c| {
                Ok::<_, sqlx::Error>(Certification {
                    person: c.try_get("person")?,
                    agent: c.try_get("agent")?,
                    certified_at: c.try_get("certified_at")?,
                    revoked_at: c.try_get("revoked_at")?,
                })
            })
            .collect::<Result<Vec<_>, _>>()?;
        out.push(OperatorView {
            display_name: r.try_get("display_name")?,
            title: r.try_get("title")?,
            default_for: r.try_get("default_for")?,
            member: r.try_get("is_operator")?,
            team_seats: r.try_get("team_seats")?,
            certified_for,
            slug,
        });
    }
    Ok(out)
}

/// Certifies a person of the provider for one of its agents (re-certifies a revoked one). Only an
/// operated agent has operators (catalogue-spec §4).
///
/// # Errors
/// [`CatalogError::NotFound`] outside the provider; [`CatalogError::InvalidState`] for an automated agent.
pub async fn certify(
    conn: &mut PgConnection,
    provider: Uuid,
    by: Uuid,
    person: &str,
    c: &NewCertification,
) -> Result<Certification, CatalogError> {
    if c.evidence_url
        .as_ref()
        .is_some_and(|u| !u.starts_with("https://") || u.len() > 500)
    {
        return Err(CatalogError::Invalid(
            "evidence_url",
            "url_invalid",
            "evidence_url is an https URL".to_owned(),
        ));
    }
    let (person_id, agent_id) = ids(conn, provider, person, &c.agent_slug).await?;
    let operator: bool =
        sqlx::query_scalar("SELECT is_operator FROM people WHERE id = $1 AND provider_id = $2")
            .bind(person_id)
            .bind(provider)
            .fetch_one(&mut *conn)
            .await?;
    if !operator {
        return Err(CatalogError::Invalid(
            "person",
            "not_an_operator",
            "only an operator member is certified: invite the person as an operator first"
                .to_owned(),
        ));
    }
    let managed: bool =
        sqlx::query_scalar("SELECT managed FROM agent_profiles WHERE id = $1 AND provider_id = $2")
            .bind(agent_id)
            .bind(provider)
            .fetch_one(&mut *conn)
            .await?;
    if !managed {
        return Err(CatalogError::InvalidState(
            "an automated agent has no operators; switch it to Operated first".to_owned(),
        ));
    }
    sqlx::query(
        "INSERT INTO operator_certifications (provider_id, person_id, agent_profile_id, certified_at, certified_by, evidence) \
         VALUES ($1, $2, $3, now(), $4, $5) \
         ON CONFLICT (person_id, agent_profile_id) DO UPDATE SET revoked_at = NULL, certified_at = now(), \
           certified_by = EXCLUDED.certified_by, evidence = EXCLUDED.evidence \
           WHERE operator_certifications.revoked_at IS NOT NULL",
    )
    .bind(provider)
    .bind(person_id)
    .bind(agent_id)
    .bind(by)
    .bind(json!({ "evidence_url": c.evidence_url, "by": "provider" }))
    .execute(&mut *conn)
    .await?;
    cert_view(conn, person_id, agent_id).await
}

/// Revokes a certification (kept, `revoked_at` set). Refused while the person is an agent's default
/// operator or drives one of its live team seats.
///
/// # Errors
/// [`CatalogError::NotFound`]; [`CatalogError::InvalidState`] while in use.
pub async fn revoke(
    conn: &mut PgConnection,
    provider: Uuid,
    person: &str,
    agent: &str,
) -> Result<Certification, CatalogError> {
    let (person_id, agent_id) = ids(conn, provider, person, agent).await?;
    let in_use: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM agent_profiles WHERE id = $2 AND provider_id = $3 AND default_operator_person_id = $1) \
             OR EXISTS (SELECT 1 FROM team_members WHERE agent_profile_id = $2 AND provider_id = $3 AND operator_person_id = $1 \
                          AND upper_inf(active_during))",
    )
    .bind(person_id)
    .bind(agent_id)
    .bind(provider)
    .fetch_one(&mut *conn)
    .await?;
    if in_use {
        return Err(CatalogError::InvalidState(
            "the person is the agent's default operator or drives it in a team: assign another certified operator first"
                .to_owned(),
        ));
    }
    let n = sqlx::query(
        "UPDATE operator_certifications SET revoked_at = now() WHERE person_id = $1 AND agent_profile_id = $2 \
           AND provider_id = $3 AND revoked_at IS NULL",
    )
    .bind(person_id)
    .bind(agent_id)
    .bind(provider)
    .execute(&mut *conn)
    .await?
    .rows_affected();
    if n == 0 {
        return Err(CatalogError::NotFound);
    }
    cert_view(conn, person_id, agent_id).await
}
