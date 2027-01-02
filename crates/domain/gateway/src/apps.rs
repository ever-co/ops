// SPDX-License-Identifier: Apache-2.0
//! Tool apps (`provider_apps`, connector-gateway-spec §0A.2, §3.1): the shared "· Ever" apps Ever Ops staff register
//! (one Slack app for every agent; one GitHub App, Linear app or Telegram bot per agent profile); registering a
//! provider's own branded app (`provider_branded`) is not built yet. App credentials are sealed under the connectors
//! key and never leave the gateway.

use ever_ops_auth::sealed::{SealKey, Sealed};
use ever_ops_connector_api::plugin::AppSecrets;
use ever_ops_connector_api::tool::Tool;
use serde::{Deserialize, Serialize};
use sqlx::{PgConnection, Row};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::secrets::{SecretError, open_app, seal_app};

/// Failures of an app operation.
#[derive(Debug, thiserror::Error)]
pub enum AppError {
    /// A field is invalid (`field`, why).
    #[error("{0}: {1}")]
    Invalid(&'static str, String),
    /// The credentials do not open (another key, tampering).
    #[error(transparent)]
    Secret(#[from] SecretError),
    /// Database failure.
    #[error(transparent)]
    Db(#[from] sqlx::Error),
}

/// What staff register (`POST /v1/staff/gateway/apps`; the credentials are write-only).
#[derive(Debug, Clone, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct AppRegistration {
    /// The tool (`linear`, `github`, `slack`, `telegram`).
    pub tool: String,
    /// The app key in the webhook path (`/v1/webhooks/<tool>/<app_key>`).
    pub app_key: String,
    /// The agent the app speaks for (per-agent apps: GitHub, Linear, Telegram); none for the shared Slack app.
    #[serde(default)]
    pub agent_slug: Option<String>,
    /// The agent's provider (with `agent_slug`).
    #[serde(default)]
    pub provider_slug: Option<String>,
    /// The name buyers see (`Jolt Crane · Ever`) — never "Ever Ops".
    pub display_name: String,
    /// The tool's id of the app (Slack app id, GitHub App id, Linear client id, Telegram bot id).
    #[serde(default)]
    pub external_app_id: Option<String>,
    /// The app's own user (its echoes are ignored).
    #[serde(default)]
    pub bot_user_ref: Option<String>,
    /// The credentials (write-only; replaced as a whole when given).
    #[serde(default)]
    #[schema(value_type = Option<Object>)]
    pub secrets: Option<AppSecrets>,
}

/// An app as staff read it (no credential, only whether one is held).
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct AppView {
    /// Id.
    pub id: Uuid,
    /// The tool.
    pub tool: String,
    /// The app key.
    pub app_key: String,
    /// The agent (slug), when per agent.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent_slug: Option<String>,
    /// `shared` | `provider_branded`.
    pub identity_mode: String,
    /// The name buyers see.
    pub display_name: String,
    /// The tool's id of the app.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub external_app_id: Option<String>,
    /// `active` | `disabled` | `permission_drift`.
    pub status: String,
    /// Credentials are held (never shown).
    pub has_secrets: bool,
}

/// An app with its opened credentials (gateway only).
#[derive(Debug, Clone)]
pub struct App {
    /// Id.
    pub id: Uuid,
    /// The tool.
    pub tool: Tool,
    /// The app key.
    pub app_key: String,
    /// The agent it speaks for.
    pub agent_profile_id: Option<Uuid>,
    /// The provider owning a branded app.
    pub owner_provider_id: Option<Uuid>,
    /// The app's own user.
    pub bot_user_ref: Option<String>,
    /// The credentials.
    pub secrets: AppSecrets,
}

fn valid_key(key: &str) -> bool {
    let b = key.as_bytes();
    (2..=63).contains(&b.len())
        && b[0].is_ascii_alphanumeric()
        && b.iter()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'-')
}

/// Registers or updates a shared app (staff). Returns its view. An app somebody connected keeps the agent it speaks for:
/// another agent would answer in every workspace that installed it.
///
/// # Errors
/// Invalid fields, an unknown agent, another agent for an app with connections, a database failure.
pub async fn register(
    conn: &mut PgConnection,
    kek: &SealKey,
    r: &AppRegistration,
) -> Result<AppView, AppError> {
    let tool =
        Tool::parse(&r.tool).ok_or_else(|| AppError::Invalid("tool", "not a tool".to_owned()))?;
    if !valid_key(&r.app_key) {
        return Err(AppError::Invalid(
            "app_key",
            "2–63 of a-z, 0-9, -".to_owned(),
        ));
    }
    let name = r.display_name.trim();
    if name.is_empty() || name.chars().count() > 120 || name.contains("Ever Ops") {
        return Err(AppError::Invalid(
            "display_name",
            "1–120 characters, and buyers see \"Ever\", never \"Ever Ops\"".to_owned(),
        ));
    }
    for (field, v) in [
        ("external_app_id", &r.external_app_id),
        ("bot_user_ref", &r.bot_user_ref),
    ] {
        if v.as_ref().is_some_and(|v| v.is_empty() || v.len() > 128) {
            return Err(AppError::Invalid(field, "1–128 characters".to_owned()));
        }
    }
    let agent: Option<Uuid> = match (&r.agent_slug, &r.provider_slug) {
        (None, None) => None,
        (Some(agent), Some(provider)) => Some(
            sqlx::query_scalar(
                "/* tenancy: staff register shared apps for any provider's agent */ \
                 SELECT a.id FROM agent_profiles a JOIN providers p ON p.id = a.provider_id \
                 WHERE a.slug = $1 AND p.slug = $2",
            )
            .bind(agent)
            .bind(provider)
            .fetch_optional(&mut *conn)
            .await?
            .ok_or_else(|| {
                AppError::Invalid("agent_slug", "no such agent of that provider".to_owned())
            })?,
        ),
        _ => {
            return Err(AppError::Invalid(
                "agent_slug",
                "an agent is named with its provider".to_owned(),
            ));
        }
    };
    let keeps: bool = sqlx::query_scalar(
        "/* tenancy: staff read every app; only whether it has a connection is returned */ \
         SELECT EXISTS (SELECT 1 FROM provider_apps a JOIN connections c ON c.provider_app_id = a.id \
           WHERE a.tool = $1 AND a.app_key = $2 AND a.agent_profile_id IS DISTINCT FROM $3)",
    )
    .bind(tool.as_str())
    .bind(&r.app_key)
    .bind(agent)
    .fetch_one(&mut *conn)
    .await?;
    if keeps {
        return Err(AppError::Invalid(
            "agent_slug",
            "the app has connections: it keeps the agent it speaks for".to_owned(),
        ));
    }
    let sealed: Option<Sealed> = match &r.secrets {
        Some(s) => Some(seal_app(kek, tool.as_str(), &r.app_key, s)?),
        None => None,
    };
    let id: Uuid = sqlx::query_scalar(
        "INSERT INTO provider_apps (tool, app_key, agent_profile_id, display_name, external_app_id, bot_user_ref, \
           secrets_ct, secrets_nonce) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8) \
         ON CONFLICT (tool, app_key) DO UPDATE SET agent_profile_id = EXCLUDED.agent_profile_id, \
           display_name = EXCLUDED.display_name, external_app_id = EXCLUDED.external_app_id, \
           bot_user_ref = EXCLUDED.bot_user_ref, \
           secrets_ct = coalesce(EXCLUDED.secrets_ct, provider_apps.secrets_ct), \
           secrets_nonce = coalesce(EXCLUDED.secrets_nonce, provider_apps.secrets_nonce) \
         RETURNING id",
    )
    .bind(tool.as_str())
    .bind(&r.app_key)
    .bind(agent)
    .bind(name)
    .bind(&r.external_app_id)
    .bind(&r.bot_user_ref)
    .bind(sealed.as_ref().map(|s| s.ct.clone()))
    .bind(sealed.as_ref().map(|s| s.nonce.clone()))
    .fetch_one(&mut *conn)
    .await?;
    let views = list(conn).await?;
    views
        .into_iter()
        .find(|v| v.id == id)
        .ok_or_else(|| AppError::Invalid("app_key", "vanished".to_owned()))
}

/// Every app (staff).
///
/// # Errors
/// Database failures.
pub async fn list(conn: &mut PgConnection) -> Result<Vec<AppView>, sqlx::Error> {
    let rows = sqlx::query(
        "/* tenancy: staff read every app */ \
         SELECT a.id, a.tool, a.app_key, p.slug AS agent_slug, a.identity_mode, a.display_name, a.external_app_id, \
           a.status, a.secrets_ct IS NOT NULL AS has_secrets \
         FROM provider_apps a LEFT JOIN agent_profiles p ON p.id = a.agent_profile_id ORDER BY a.tool, a.app_key",
    )
    .fetch_all(conn)
    .await?;
    rows.iter()
        .map(|r| {
            Ok(AppView {
                id: r.try_get("id")?,
                tool: r.try_get("tool")?,
                app_key: r.try_get("app_key")?,
                agent_slug: r.try_get("agent_slug")?,
                identity_mode: r.try_get("identity_mode")?,
                display_name: r.try_get("display_name")?,
                external_app_id: r.try_get("external_app_id")?,
                status: r.try_get("status")?,
                has_secrets: r.try_get("has_secrets")?,
            })
        })
        .collect()
}

/// An active app with its credentials opened.
///
/// # Errors
/// The credentials do not open, a database failure.
pub async fn active(
    conn: &mut PgConnection,
    kek: &SealKey,
    tool: Tool,
    app_key: &str,
) -> Result<Option<App>, AppError> {
    let row = sqlx::query(
        "SELECT id, agent_profile_id, owner_provider_id, bot_user_ref, secrets_ct, secrets_nonce \
         FROM provider_apps WHERE tool = $1 AND app_key = $2 AND status = 'active'",
    )
    .bind(tool.as_str())
    .bind(app_key)
    .fetch_optional(conn)
    .await?;
    let Some(r) = row else {
        return Ok(None);
    };
    let ct: Option<String> = r.try_get("secrets_ct")?;
    let nonce: Option<String> = r.try_get("secrets_nonce")?;
    let secrets = match (ct, nonce) {
        (Some(ct), Some(nonce)) => open_app(kek, tool.as_str(), app_key, &Sealed { ct, nonce })?,
        _ => AppSecrets::default(),
    };
    Ok(Some(App {
        id: r.try_get("id")?,
        tool,
        app_key: app_key.to_owned(),
        agent_profile_id: r.try_get("agent_profile_id")?,
        owner_provider_id: r.try_get("owner_provider_id")?,
        bot_user_ref: r.try_get("bot_user_ref")?,
        secrets,
    }))
}
