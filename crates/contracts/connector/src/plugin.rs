// SPDX-License-Identifier: Apache-2.0
//! The connector seam (connector-gateway-spec §2.2): one plugin per tool. A plugin verifies a delivery over its
//! **raw bytes** before it reads anything, normalises it, and executes approved actions with the connection's
//! credential. It never touches storage, never decides policy and never sees another tool's types.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;

use crate::action::ActionOp;
use crate::event::NormalisedEvent;
use crate::tool::Tool;

/// A secret value (a webhook secret, a bot token, an access token): never printed.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Secret(String);

impl Secret {
    /// Wraps a value.
    #[must_use]
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    /// The value (only where it is used: a signature check, an `Authorization` header).
    #[must_use]
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Secret(<redacted>)")
    }
}

/// A tool app's credentials (`provider_apps`, sealed in the database under the connectors key).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppSecrets {
    /// The webhook signing secret (Linear, GitHub, Slack signing secret, Telegram `secret_token`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub webhook_secret: Option<Secret>,
    /// The OAuth client id (not secret, kept with them).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_id: Option<String>,
    /// The OAuth client secret.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client_secret: Option<Secret>,
    /// A bot token (Telegram, Discord) used for every chat of the bot.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bot_token: Option<Secret>,
    /// A GitHub App's private key (PEM).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub private_key: Option<Secret>,
}

/// One inbound HTTP request, exactly as received (§7.1: verify over the raw body first).
#[derive(Debug, Clone, Default)]
pub struct IngressRequest {
    /// The path below `/v1/webhooks/{tool}/{app_key}` (`/events`, `/commands`, ``).
    pub subpath: String,
    /// Header names in lower case, values as sent.
    pub headers: BTreeMap<String, String>,
    /// The raw body.
    pub body: Vec<u8>,
}

impl IngressRequest {
    /// A header by its lower-case name.
    #[must_use]
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(name).map(String::as_str)
    }
}

/// What an app's plugin needs to verify and read a delivery.
#[derive(Debug, Clone)]
pub struct AppContext<'a> {
    /// The app's key (`ever-ops-agents`, `jolt-crane-ever`).
    pub app_key: &'a str,
    /// Its credentials.
    pub secrets: &'a AppSecrets,
    /// The tool user ids of the agents this app speaks for (Linear app users, the GitHub App's bot, Telegram bots) —
    /// an assignment or a mention of one of them addresses an agent.
    pub agent_user_ids: &'a [String],
    /// The ids our own messages come from (echoes are ignored).
    pub own_user_ids: &'a [String],
    /// Now (signature windows).
    pub now: OffsetDateTime,
}

/// What a delivery turned into.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IngressOutcome {
    /// Canonical events (not yet stored or routed).
    Events(Vec<NormalisedEvent>),
    /// A handshake to answer as is (Slack `url_verification`).
    Challenge {
        /// The HTTP status.
        status: u16,
        /// The body.
        body: Vec<u8>,
        /// Its media type.
        content_type: &'static str,
    },
    /// Verified, nothing to do (our own echoes, unsupported subtypes).
    Ignored {
        /// Why.
        reason: &'static str,
    },
}

/// Why a delivery is refused.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum IngestError {
    /// The signature is missing or wrong (`401`, nothing stored but a counter).
    #[error("signature: {0}")]
    Signature(&'static str),
    /// The delivery is outside its time window (`401`).
    #[error("stale delivery")]
    Stale,
    /// Verified but unreadable (`400`).
    #[error("malformed: {0}")]
    Malformed(String),
    /// The app has no secret to verify with (`503`).
    #[error("the app has no webhook secret")]
    NotConfigured,
}

/// The agent identity an action is posted with (§6.0).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentIdentity {
    /// The name shown (`Jolt Crane`, `Jolt Crane · Jigsaw Squad`).
    pub display_name: String,
    /// The avatar.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avatar_url: Option<String>,
    /// The tool user the agent is (a Linear app user, the bot), when it has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub external_user_id: Option<String>,
}

/// Where an action goes (§5.1 `TargetRef`), in the tool's terms.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Target {
    /// The connection's workspace (Linear organization, Slack team, Telegram chat, GitHub installation).
    pub workspace: String,
    /// Channel | chat | repo | team.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conversation: Option<String>,
    /// Thread.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread: Option<String>,
    /// The item (issue id, PR number, message ref).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item: Option<String>,
}

/// One action to execute (already through the policy gate, redaction and, where needed, an approval).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExecAction {
    /// The operation.
    pub op: ActionOp,
    /// Where.
    pub target: Target,
    /// The operation's payload (`{body}`, `{text}`, `{to_state_type}` …).
    pub payload: serde_json::Value,
    /// The gateway's idempotency key (a retry never posts twice where the tool lets us tell).
    pub idempotency_key: String,
}

/// What the tool answered.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExecResult {
    /// The tool's id of what was created (a comment id, a message `ts`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_ref: Option<String>,
    /// A link.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
}

/// Why an execution failed (§10.2).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ExecError {
    /// Retry later (network, 408, 429, 5xx); `Retry-After` wins.
    #[error("retry: {detail}")]
    Retry {
        /// What happened.
        detail: String,
        /// The tool's `Retry-After`.
        retry_after: Option<Duration>,
    },
    /// The credential no longer works (401 / 403): a health check, then `needs_reauth`.
    #[error("unauthorized: {0}")]
    Unauthorized(String),
    /// The tool refused the request (400 / 404 / 422): never retried.
    #[error("refused ({code}): {detail}")]
    Refused {
        /// A stable code.
        code: String,
        /// What the tool said (never a secret).
        detail: String,
    },
    /// The plugin does not support the operation.
    #[error("unsupported operation")]
    Unsupported,
}

/// An install's result (OAuth code exchange, a GitHub installation).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstallGrant {
    /// The workspace (Linear organization id, Slack team id, GitHub installation id).
    pub workspace: String,
    /// Its name.
    pub workspace_name: String,
    /// The access credential (a bot token, an access token).
    pub credential: Secret,
    /// A refresh token.
    pub refresh: Option<Secret>,
    /// When the credential expires.
    pub expires_at: Option<OffsetDateTime>,
    /// Granted scopes.
    pub scopes: Vec<String>,
    /// The tool user the app is in this workspace (Linear app user, Slack bot user) — an assignment to it addresses
    /// the agent.
    pub app_user_id: Option<String>,
}

/// One tool's plugin.
#[async_trait]
pub trait ConnectorPlugin: Send + Sync {
    /// The tool.
    fn tool(&self) -> Tool;

    /// Verifies a delivery's signature (and its time window) over the raw bytes with the app's credentials. The gateway
    /// calls it before it looks anything else up or stores anything (§7.1): a forgery costs the app's lookup and
    /// nothing more. Never touches storage.
    ///
    /// # Errors
    /// A bad or stale signature, an app without its secret.
    fn verify(
        &self,
        secrets: &AppSecrets,
        req: &IngressRequest,
        now: OffsetDateTime,
    ) -> Result<(), IngestError>;

    /// Normalises a delivery [`Self::verify`] accepted. It checks the signature again (an HMAC is cheap), so a caller
    /// that skipped `verify` still cannot feed it a forgery. Never touches storage.
    ///
    /// # Errors
    /// A bad or stale signature, an unreadable body, an app without its secret.
    fn ingest(
        &self,
        ctx: &AppContext<'_>,
        req: &IngressRequest,
    ) -> Result<IngressOutcome, IngestError>;

    /// Executes one approved action with the connection's credential as `identity`.
    ///
    /// # Errors
    /// See [`ExecError`].
    async fn execute(
        &self,
        credential: &Secret,
        identity: &AgentIdentity,
        action: &ExecAction,
    ) -> Result<ExecResult, ExecError>;

    /// The authorize URL an owner is sent to (OAuth tools), carrying the signed `state`; `None` when the tool installs
    /// otherwise (a Telegram deep link, a Plane token).
    fn authorize_url(
        &self,
        secrets: &AppSecrets,
        state: &str,
        redirect_uri: &str,
    ) -> Option<String>;

    /// Completes an install: exchanges the code for the credential.
    ///
    /// # Errors
    /// The tool refused the code, or is unreachable.
    async fn exchange_code(
        &self,
        secrets: &AppSecrets,
        code: &str,
        redirect_uri: &str,
    ) -> Result<InstallGrant, ExecError>;
}

/// The plugins of this instance, by tool (only the enabled ones).
#[derive(Clone, Default)]
pub struct Connectors(BTreeMap<Tool, Arc<dyn ConnectorPlugin>>);

impl std::fmt::Debug for Connectors {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_list().entries(self.0.keys()).finish()
    }
}

impl Connectors {
    /// No tool enabled.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds (or replaces) the plugin of its tool.
    #[must_use]
    pub fn with(mut self, plugin: Arc<dyn ConnectorPlugin>) -> Self {
        self.0.insert(plugin.tool(), plugin);
        self
    }

    /// The plugin of an enabled tool.
    #[must_use]
    pub fn get(&self, tool: Tool) -> Option<&Arc<dyn ConnectorPlugin>> {
        self.0.get(&tool)
    }

    /// The enabled tools.
    #[must_use]
    pub fn tools(&self) -> Vec<Tool> {
        self.0.keys().copied().collect()
    }
}
