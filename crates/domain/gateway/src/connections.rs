// SPDX-License-Identifier: Apache-2.0
//! A customer's connections to its tools and the routes that bind them to instances (api-spec §5.3; connector-gateway
//! spec §13, §3.1; data-model §4.5).
//!
//! **Connect (OAuth tools).** A customer **owner** starts a connection for one app (`start`): Ever Ops mints a single-use
//! `state` (32 random bytes; the row keeps its SHA-256, the org, the owner, the tool and the app; 10 minutes) and the
//! tool's authorize URL. The tool sends the owner back to the customer app with `?code&state`; the app calls
//! `complete` with the same owner's session: the state must be unused, unexpired, issued to this owner for this tool —
//! then the plugin exchanges the code, the credential is sealed (`connection_secrets`: a data key per row under the
//! connectors key, bound to the connection, the tool and the owning provider) and the connection is `active`. The
//! credential is never returned. The owning provider is the one of the app (a provider's branded app, §0A.2), copied by a
//! database trigger; a shared app has none.
//!
//! **Routes.** A customer owner says which of the engagement's instances may use which resource of which connection
//! (`PUT …/engagements/{id}/routes`, the whole list): the route copies the instance's engagement, provider and team
//! (database trigger), a branded connection of another provider is refused, a route that is left out is deactivated
//! (never deleted).

use ever_ops_auth::sealed::SealKey;
use ever_ops_connector_api::plugin::{ConnectorPlugin, InstallGrant};
use ever_ops_connector_api::tool::Tool;
use rand::RngCore as _;
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};
use sqlx::{PgConnection, Row};
use time::OffsetDateTime;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::apps;
use crate::secrets::{Credential, seal_credential};

/// How long a connect state lives.
pub const STATE_TTL: time::Duration = time::Duration::minutes(10);

/// Failures of a connection operation.
#[derive(Debug, thiserror::Error)]
pub enum ConnectionError {
    /// Not in the caller's org.
    #[error("not found")]
    NotFound,
    /// A field is invalid (`field`, code, why).
    #[error("{0}: {2}")]
    Invalid(&'static str, &'static str, String),
    /// The state is unknown, used, expired or another owner's.
    #[error("the connect state is not valid")]
    StateInvalid,
    /// The tool is not enabled on this instance.
    #[error("tool not enabled")]
    ToolDisabled,
    /// The tool refused the code (`detail`).
    #[error("the tool refused: {0}")]
    Refused(String),
    /// The tool is unreachable (`detail`).
    #[error("the tool is unreachable: {0}")]
    Unavailable(String),
    /// Another customer already holds this app's install in the tool workspace (an event of the workspace has one org).
    #[error("the workspace is connected to another organization")]
    WorkspaceTaken,
    /// Database failure.
    #[error(transparent)]
    Db(#[from] sqlx::Error),
    /// The app or credential cannot be (un)sealed.
    #[error(transparent)]
    App(#[from] apps::AppError),
}

/// `POST /v1/client/orgs/{org}/connections/start`.
#[derive(Debug, Clone, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct StartConnection {
    /// The tool (`linear`, `github`, `slack`).
    pub tool: String,
    /// The app to install (the shared app of the agent, `jolt-crane-ever`).
    pub app_key: String,
}

/// Where to send the owner.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct ConnectionStarted {
    /// The tool's consent page, carrying the single-use `state`.
    pub authorize_url: String,
    /// The `state` (the customer app checks it comes back unchanged).
    pub state: String,
    /// When the state lapses.
    #[serde(with = "time::serde::rfc3339")]
    #[schema(value_type = String, format = DateTime)]
    pub expires_at: OffsetDateTime,
}

/// `POST /v1/client/connections/complete`.
#[derive(Debug, Clone, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CompleteConnection {
    /// The state from `start`.
    pub state: String,
    /// The tool's code.
    pub code: String,
}

/// A connection as the customer sees it (never its credential).
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct Connection {
    /// Id.
    pub id: Uuid,
    /// The tool.
    pub tool: String,
    /// The app it is an install of.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub app_key: Option<String>,
    /// The tool's workspace (Linear organization, Slack team, GitHub installation).
    pub external_account_id: String,
    /// Its name.
    pub display_name: String,
    /// `pending` | `active` | `revoked` | `error`.
    pub status: String,
    /// Granted scopes.
    pub scopes: Vec<String>,
    /// Since.
    #[serde(with = "time::serde::rfc3339")]
    #[schema(value_type = String, format = DateTime)]
    pub created_at: OffsetDateTime,
}

fn connection_of(r: &sqlx::postgres::PgRow) -> Result<Connection, sqlx::Error> {
    Ok(Connection {
        id: r.try_get("id")?,
        tool: r.try_get("tool")?,
        app_key: r.try_get("app_key")?,
        external_account_id: r.try_get("external_account_id")?,
        display_name: r.try_get("display_name")?,
        status: r.try_get("status")?,
        scopes: r.try_get("scopes")?,
        created_at: r.try_get("created_at")?,
    })
}

const CONNECTION_COLUMNS: &str = "c.id, c.kind::text AS tool, a.app_key, c.external_account_id, c.display_name, \
     c.status, c.scopes, c.created_at";

/// The org's connections (RLS: the caller's org).
///
/// # Errors
/// Database failures.
pub async fn list(conn: &mut PgConnection, org: Uuid) -> Result<Vec<Connection>, sqlx::Error> {
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {CONNECTION_COLUMNS} FROM connections c LEFT JOIN provider_apps a ON a.id = c.provider_app_id \
         WHERE c.org_id = $1 AND c.org_id = ANY (app_org_ids()) ORDER BY c.created_at"
    )))
    .bind(org)
    .fetch_all(conn)
    .await?;
    rows.iter().map(connection_of).collect()
}

fn digest(state: &str) -> Vec<u8> {
    Sha256::digest(state.as_bytes()).to_vec()
}

/// Starts a connection (the owner's session; the caller checked the owner).
///
/// # Errors
/// An unknown tool or app, a tool not enabled, a database failure.
pub async fn start(
    sys: &mut PgConnection,
    kek: &SealKey,
    plugin: Option<&dyn ConnectorPlugin>,
    org: Uuid,
    user: Uuid,
    req: &StartConnection,
    redirect_uri: &str,
) -> Result<ConnectionStarted, ConnectionError> {
    let tool = Tool::parse(&req.tool)
        .ok_or_else(|| ConnectionError::Invalid("tool", "enum_invalid", "not a tool".to_owned()))?;
    let plugin = plugin
        .filter(|p| p.tool() == tool)
        .ok_or(ConnectionError::ToolDisabled)?;
    let app = apps::active(sys, kek, tool, &req.app_key)
        .await?
        .ok_or_else(|| {
            ConnectionError::Invalid("app_key", "not_found", "no such app".to_owned())
        })?;
    let mut raw = [0u8; 32];
    rand::rng().fill_bytes(&mut raw);
    let state = format!("ops_cs_{}", hex::encode(raw));
    let expires_at = OffsetDateTime::now_utc() + STATE_TTL;
    let authorize_url = plugin
        .authorize_url(&app.secrets, &state, redirect_uri)
        .ok_or_else(|| {
            ConnectionError::Invalid(
                "tool",
                "not_oauth",
                "this tool does not connect by OAuth".to_owned(),
            )
        })?;
    sqlx::query(
        "INSERT INTO connection_states (state_sha256, org_id, user_id, tool, provider_app_id, redirect_uri, expires_at) \
         VALUES ($1, $2, $3, $4, $5, $6, $7)",
    )
    .bind(digest(&state))
    .bind(org)
    .bind(user)
    .bind(tool.as_str())
    .bind(app.id)
    .bind(redirect_uri)
    .bind(expires_at)
    .execute(sys)
    .await?;
    Ok(ConnectionStarted {
        authorize_url,
        state,
        expires_at,
    })
}

/// A consumed state: who started what.
#[derive(Debug, Clone)]
pub struct Claimed {
    /// The org.
    pub org: Uuid,
    /// The tool.
    pub tool: Tool,
    /// The app.
    pub app_id: Uuid,
    /// The app's key.
    pub app_key: String,
    /// The redirect URI the code was issued for.
    pub redirect_uri: String,
}

/// Consumes a state for `user` (single use: compare-and-set in the caller's transaction).
///
/// # Errors
/// [`ConnectionError::StateInvalid`] for an unknown, used, expired or another owner's state.
pub async fn claim_state(
    sys: &mut PgConnection,
    user: Uuid,
    state: &str,
) -> Result<Claimed, ConnectionError> {
    let row = sqlx::query(
        "/* tenancy: the state names its org; the caller is checked as its owner below */ \
         UPDATE connection_states s SET used_at = now() FROM provider_apps a \
         WHERE s.state_sha256 = $1 AND s.user_id = $2 AND s.used_at IS NULL AND s.expires_at > now() \
           AND a.id = s.provider_app_id \
         RETURNING s.org_id, s.tool, s.provider_app_id, a.app_key, s.redirect_uri",
    )
    .bind(digest(state))
    .bind(user)
    .fetch_optional(sys)
    .await?
    .ok_or(ConnectionError::StateInvalid)?;
    let tool: String = row.try_get("tool")?;
    Ok(Claimed {
        org: row.try_get("org_id")?,
        tool: Tool::parse(&tool).ok_or(ConnectionError::StateInvalid)?,
        app_id: row.try_get("provider_app_id")?,
        app_key: row.try_get("app_key")?,
        redirect_uri: row.try_get("redirect_uri")?,
    })
}

/// The unique index that keeps an app's active install in a workspace one customer's.
const ACTIVE_INSTALL_KEY: &str = "connections_app_workspace_active_key";

/// Stores the grant as the org's connection (insert or refresh the same app's install in the same workspace) with its
/// sealed credential. Returns the connection.
///
/// # Errors
/// [`ConnectionError::WorkspaceTaken`] when another org holds the app's active install in that workspace (ingress
/// resolves an event's org from the app and the workspace, so one org may hold it); database and sealing failures.
pub async fn store_grant(
    sys: &mut PgConnection,
    kek: &SealKey,
    claimed: &Claimed,
    user: Uuid,
    grant: &InstallGrant,
) -> Result<Connection, ConnectionError> {
    let taken: bool = sqlx::query_scalar(
        "/* tenancy: whether another org holds this install; nothing of it is returned */ \
         SELECT EXISTS (SELECT 1 FROM connections WHERE kind = $1::connection_kind AND provider_app_id = $2 \
           AND external_account_id = $3 AND status = 'active' AND org_id <> $4)",
    )
    .bind(claimed.tool.as_str())
    .bind(claimed.app_id)
    .bind(&grant.workspace)
    .bind(claimed.org)
    .fetch_one(&mut *sys)
    .await?;
    if taken {
        return Err(ConnectionError::WorkspaceTaken);
    }
    // the index decides a race between two orgs completing at once; the owning provider is the app's (trigger)
    let (id, owner): (Uuid, Option<Uuid>) = sqlx::query_as(
        "INSERT INTO connections (org_id, kind, external_account_id, display_name, provider_app_id, scopes, status, \
           installed_by, app_user_ref, last_verified_at) \
         VALUES ($1, $2::connection_kind, $3, $4, $5, $6, 'active', $7, $8, now()) \
         ON CONFLICT (kind, external_account_id, org_id, coalesce(provider_app_id, '00000000-0000-0000-0000-000000000000'::uuid)) \
         DO UPDATE SET display_name = EXCLUDED.display_name, scopes = EXCLUDED.scopes, status = 'active', \
           revoked_at = NULL, installed_by = EXCLUDED.installed_by, app_user_ref = EXCLUDED.app_user_ref, \
           owner_provider_id = EXCLUDED.owner_provider_id, last_verified_at = now(), last_error = NULL \
         RETURNING id, owner_provider_id",
    )
    .bind(claimed.org)
    .bind(claimed.tool.as_str())
    .bind(&grant.workspace)
    .bind(grant.workspace_name.chars().take(200).collect::<String>())
    .bind(claimed.app_id)
    .bind(&grant.scopes)
    .bind(user)
    .bind(&grant.app_user_id)
    .fetch_one(&mut *sys)
    .await
    .map_err(|e| {
        if e.as_database_error().and_then(|d| d.constraint()) == Some(ACTIVE_INSTALL_KEY) {
            ConnectionError::WorkspaceTaken
        } else {
            ConnectionError::Db(e)
        }
    })?;
    let sealed = seal_credential(
        kek,
        id,
        claimed.tool.as_str(),
        owner,
        &Credential {
            access: grant.credential.clone(),
            refresh: grant.refresh.clone(),
        },
    )
    .map_err(apps::AppError::from)?;
    sqlx::query(
        "INSERT INTO connection_secrets (connection_id, ciphertext, nonce, wrapped_dek, kek_version, expires_at) \
         VALUES ($1, $2, $3, $4, $5, $6) \
         ON CONFLICT (connection_id) DO UPDATE SET ciphertext = EXCLUDED.ciphertext, nonce = EXCLUDED.nonce, \
           wrapped_dek = EXCLUDED.wrapped_dek, kek_version = EXCLUDED.kek_version, expires_at = EXCLUDED.expires_at",
    )
    .bind(id)
    .bind(sealed.sealed.ct.as_bytes())
    .bind(sealed.sealed.nonce.as_bytes())
    .bind(sealed.wrapped_dek.as_bytes())
    .bind(crate::secrets::KEK_VERSION)
    .bind(grant.expires_at)
    .execute(&mut *sys)
    .await?;
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "/* tenancy: the connection just stored for the claimed org */ \
         SELECT {CONNECTION_COLUMNS} FROM connections c LEFT JOIN provider_apps a ON a.id = c.provider_app_id \
         WHERE c.id = $1 AND c.org_id = $2"
    )))
    .bind(id)
    .bind(claimed.org)
    .fetch_one(sys)
    .await?;
    Ok(connection_of(&row)?)
}

/// One route of an engagement.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct RouteSpec {
    /// The connection.
    pub connection_id: Uuid,
    /// The engagement's instance.
    pub instance_id: Uuid,
    /// The resource (a Linear team id, a channel id, `owner/repo`).
    pub target: String,
    /// `addressed` (default: only what names the agent) | `ambient` (everything visible, as context).
    #[serde(default)]
    pub listen: Option<String>,
    /// The primary (a team's dispatch member) in that conversation.
    #[serde(default)]
    pub is_primary: Option<bool>,
}

/// `PUT /v1/client/engagements/{id}/routes`: the whole list.
#[derive(Debug, Clone, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct Routes {
    /// The routes.
    pub routes: Vec<RouteSpec>,
}

/// The engagement's active routes (the caller's tenant transaction; RLS).
///
/// # Errors
/// Database failures.
pub async fn routes(
    conn: &mut PgConnection,
    engagement: Uuid,
) -> Result<Vec<RouteSpec>, sqlx::Error> {
    let rows = sqlx::query(
        "SELECT connection_id, instance_id, target, listen, is_primary FROM routes \
         WHERE engagement_id = $1 AND active AND (org_id = ANY (app_org_ids()) OR provider_id = ANY (app_provider_ids())) \
         ORDER BY created_at",
    )
    .bind(engagement)
    .fetch_all(conn)
    .await?;
    rows.iter()
        .map(|r| {
            Ok(RouteSpec {
                connection_id: r.try_get("connection_id")?,
                instance_id: r.try_get("instance_id")?,
                target: r.try_get("target")?,
                listen: Some(r.try_get("listen")?),
                is_primary: Some(r.try_get("is_primary")?),
            })
        })
        .collect()
}

/// Replaces the engagement's routes (the caller is a customer owner of `org`, the engagement is the org's).
///
/// # Errors
/// An invalid route, a database failure.
pub async fn set_routes(
    sys: &mut PgConnection,
    org: Uuid,
    engagement: Uuid,
    req: &Routes,
) -> Result<Vec<RouteSpec>, ConnectionError> {
    if req.routes.len() > 200 {
        return Err(ConnectionError::Invalid(
            "routes",
            "too_many",
            "at most 200".to_owned(),
        ));
    }
    for (i, r) in req.routes.iter().enumerate() {
        let field = "routes";
        if r.target.trim().is_empty() || r.target.len() > 256 {
            return Err(ConnectionError::Invalid(
                field,
                "target_invalid",
                format!("route {i}: target is 1–256 characters"),
            ));
        }
        if !matches!(r.listen.as_deref(), None | Some("addressed" | "ambient")) {
            return Err(ConnectionError::Invalid(
                field,
                "enum_invalid",
                format!("route {i}: listen is addressed or ambient"),
            ));
        }
        let ok: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM connections c WHERE c.id = $1 AND c.org_id = $2 AND c.status = 'active') \
               AND EXISTS (SELECT 1 FROM agent_instances i WHERE i.id = $3 AND i.engagement_id = $4 AND i.org_id = $2 \
                             AND i.state NOT IN ('archiving','destroyed'))",
        )
        .bind(r.connection_id)
        .bind(org)
        .bind(r.instance_id)
        .bind(engagement)
        .fetch_one(&mut *sys)
        .await?;
        if !ok {
            return Err(ConnectionError::Invalid(
                field,
                "not_found",
                format!(
                    "route {i}: the connection is not an active one of this org, or the instance not this engagement's"
                ),
            ));
        }
    }
    // left out → deactivated (never deleted)
    sqlx::query(
        "UPDATE routes SET active = false WHERE engagement_id = $1 AND org_id = $2 AND active",
    )
    .bind(engagement)
    .bind(org)
    .execute(&mut *sys)
    .await?;
    for r in &req.routes {
        sqlx::query(
            "/* tenancy: the routes trigger copies the org and provider of the instance, checked above to be \
               this org's */ INSERT INTO routes (connection_id, instance_id, target, listen, is_primary, active) \
             VALUES ($1, $2, $3, $4, $5, true) \
             ON CONFLICT (connection_id, target, instance_id) DO UPDATE SET listen = EXCLUDED.listen, \
               is_primary = EXCLUDED.is_primary, active = true",
        )
        .bind(r.connection_id)
        .bind(r.instance_id)
        .bind(r.target.trim())
        .bind(r.listen.as_deref().unwrap_or("addressed"))
        .bind(r.is_primary.unwrap_or(false))
        .execute(&mut *sys)
        .await
        .map_err(|e| match e.as_database_error().map(|d| d.message().to_owned()) {
            Some(m) if m.contains("branded") || m.contains("provider") => {
                ConnectionError::Invalid("routes", "connection_refused", m)
            }
            _ => ConnectionError::Db(e),
        })?;
    }
    let rows = sqlx::query(
        "SELECT connection_id, instance_id, target, listen, is_primary FROM routes \
         WHERE engagement_id = $1 AND org_id = $2 AND active ORDER BY created_at",
    )
    .bind(engagement)
    .bind(org)
    .fetch_all(sys)
    .await?;
    rows.iter()
        .map(|r| {
            Ok(RouteSpec {
                connection_id: r.try_get("connection_id")?,
                instance_id: r.try_get("instance_id")?,
                target: r.try_get("target")?,
                listen: Some(r.try_get("listen")?),
                is_primary: Some(r.try_get("is_primary")?),
            })
        })
        .collect::<Result<_, sqlx::Error>>()
        .map_err(ConnectionError::Db)
}

#[cfg(test)]
mod tests {
    #[test]
    fn digests_are_stable() {
        assert_eq!(super::digest("a"), super::digest("a"));
        assert_ne!(super::digest("a"), super::digest("b"));
    }
}
