// SPDX-License-Identifier: Apache-2.0
//! "List on Ever Now" (catalogue-spec §2, §9.2; integrations-spec §1.2, §1.4, §1.5; api-spec §5A.2a) —
//! Ever Ops's side of Ever Now's seller-workspace API:
//!
//! - [`link_workspace`]: the provider's seller workspace and its credential, sealed in the database
//!   under `EVER_OPS_CONNECTORS_KEK`, plus the webhook endpoint Ever Now signs `listing.updated` for;
//! - [`request_listing`]: one Ever Now account per listed agent, routed human or team (one handle each,
//!   handle = slug, `<slug>-<provider>` on a collision, a human's handle from its Ever Now profile URL),
//!   after the catalogue's own rules (published + approved, an available release, a certified operator,
//!   the team composition guard, the catalogue's `managed` equal to the release manifest's);
//! - [`sync_link`] (worker job `catalog.sync_ever_now`): creates the account once, pushes the
//!   **operational facts** (profile copy, kind, badges, members, the Ever Ops link, skills / experience /
//!   track record, "operated by", the hand-off) when their hash changed, pauses / resumes, and reads the
//!   listing back into `ever_now_price_mirror` with `read_at`;
//! - [`handle_event`] (worker job `ever_now.handle_event`): a signed `listing.updated` delivery → the
//!   mirror, within one delivery of a console edit.
//!
//! **No price leaves Ever Ops:** nothing here writes a listing. Prices, discounts, billing mode, member
//! rates and the trial slot are entered in Ever Now's console and only read back (Now-vs-Ops).

use std::collections::BTreeMap;

use ever_ops_auth::sealed::{SealKey, Sealed};
use ever_ops_evernow_api::{
    Account, AccountPatch, EverNowError, EverOpsLink, Listing, ListingUpdated, NewAccount,
    NewWebhook, OperatedBy, Profile, ProfileLinkOut, SellerWorkspaceApi, TeamMember, TrackEntry,
    Workspace,
};
use serde::Serialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::{PgConnection, PgPool, Row};
use time::OffsetDateTime;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::CatalogError;

/// The worker job that pushes one link.
pub const JOB_SYNC: &str = "catalog.sync_ever_now";
/// The worker job that applies one inbound Ever Now event.
pub const JOB_EVENT: &str = "ever_now.handle_event";

/// A job's failure: retried with backoff, or parked with its reason.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SyncError {
    /// Transient (Ever Now unavailable, another job holds the link).
    Retry(String),
    /// Needs a person (refused by Ever Now, no workspace linked).
    Park(String),
}

impl From<sqlx::Error> for SyncError {
    fn from(e: sqlx::Error) -> Self {
        Self::Retry(format!("database: {e}"))
    }
}

/// Opens a seller-workspace client for a credential (the worker passes the HTTP plugin).
pub type Connect = dyn Fn(&str) -> Result<Box<dyn SellerWorkspaceApi>, EverNowError> + Send + Sync;

/// How this instance reaches Ever Now.
#[derive(Clone)]
pub struct EverNowSettings {
    /// The KEK the workspace credentials are sealed under (`EVER_OPS_CONNECTORS_KEK`).
    pub kek: SealKey,
    /// This Ever Ops's public URL (`ever_ops_link.instance_url`, the hand-off host).
    pub instance_url: String,
}

impl std::fmt::Debug for EverNowSettings {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EverNowSettings")
            .field("instance_url", &self.instance_url)
            .finish_non_exhaustive()
    }
}

fn aad(provider: Uuid, purpose: &str) -> Vec<u8> {
    format!("ever-ops:provider:{provider}|{purpose}").into_bytes()
}

// ── the workspace ─────────────────────────────────────────────────────────────────────────────────

/// The provider's linked seller workspace, as the provider sees it (never the credential or secret).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct WorkspaceLink {
    /// Linked.
    pub linked: bool,
    /// Ever Now's workspace id.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub workspace_ref: Option<String>,
    /// The workspace's name on Ever Now.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Who Ever Now pays: `ever_ops` (seller of record, hosted) | `workspace_owner` (self-hosted).
    pub payee: String,
    /// Where Ever Now delivers this workspace's events.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub webhook_url: Option<String>,
    /// The credential's scopes on Ever Now.
    pub scopes: Vec<String>,
    /// When it was linked.
    #[serde(
        with = "time::serde::rfc3339::option",
        skip_serializing_if = "Option::is_none"
    )]
    #[schema(value_type = Option<String>, format = DateTime)]
    pub linked_at: Option<OffsetDateTime>,
}

/// The provider's workspace link (provider-scoped transaction).
///
/// # Errors
/// Database failures.
pub async fn workspace(
    conn: &mut PgConnection,
    provider: Uuid,
) -> Result<WorkspaceLink, CatalogError> {
    let row = sqlx::query(
        "SELECT p.ever_now_workspace_ref, p.ever_now_payee, i.settings, i.updated_at \
         FROM providers p LEFT JOIN provider_integrations i ON i.provider_id = p.id AND i.kind = 'ever_now' AND i.enabled \
         WHERE p.id = $1 AND p.id = ANY (app_provider_ids())",
    )
    .bind(provider)
    .fetch_optional(conn)
    .await?
    .ok_or(CatalogError::NotFound)?;
    let settings: Option<Value> = row.try_get("settings")?;
    let workspace_ref: Option<String> = row.try_get("ever_now_workspace_ref")?;
    let s = settings.unwrap_or_default();
    Ok(WorkspaceLink {
        linked: workspace_ref.is_some() && s.get("credential").is_some(),
        workspace_ref,
        name: s["name"].as_str().map(ToOwned::to_owned),
        payee: row.try_get("ever_now_payee")?,
        webhook_url: s["webhook_url"].as_str().map(ToOwned::to_owned),
        scopes: s["scopes"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(Value::as_str)
                    .map(ToOwned::to_owned)
                    .collect()
            })
            .unwrap_or_default(),
        linked_at: s
            .get("credential")
            .is_some()
            .then(|| row.try_get("updated_at"))
            .transpose()?,
    })
}

/// What the provider hands over when linking (`PUT …/ever-now/workspace`).
#[derive(Clone, serde::Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct LinkWorkspace {
    /// Ever Now's workspace id.
    pub workspace_ref: String,
    /// The workspace credential (`ever_now_ws_…`) minted in Ever Now's console: sealed, never shown again.
    pub credential: String,
}

impl std::fmt::Debug for LinkWorkspace {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LinkWorkspace")
            .field("workspace_ref", &self.workspace_ref)
            .field("credential", &"<redacted>")
            .finish()
    }
}

/// What linking must do, read before Ever Now is called (system pool, no transaction held).
#[derive(Debug, Clone)]
pub struct LinkPlan {
    /// The webhook this provider already registered for this workspace (re-linking the same workspace,
    /// e.g. a rotated credential, keeps it): `(id, url, sealed secret)`.
    reuse_webhook: Option<(String, String, Value)>,
    /// Whether that webhook hears the sale events (one registered before purchases were consumed hears
    /// `listing.updated` only and is replaced).
    hears_sales: bool,
    /// The replay cursor of the same workspace (kept across a re-link: the catch-up goes on where it was).
    events_after: Option<String>,
    /// The workspace this link replaces: its listings move to the workspace being linked.
    replaces: Option<String>,
}

/// `provider_integrations.settings.webhook_hears` of an endpoint registered for every consumed event.
const HEARS_SALES: &str = "sales";

/// The first step of linking, before any call to Ever Now (system pool: it must see every provider).
///
/// A provider whose profiles are listed on another workspace is not linked to a new one by accident: their
/// accounts live there. `replace` names that workspace and says so on purpose (a staff step: the provider moved
/// to another seller workspace, or a demo database's placeholder gives way to the real one). The listings then
/// **move** with the link ([`link_store`]): each keeps its row — and every engagement bought on it — and waits
/// for its account on the new workspace.
///
/// Run again once the provider is on the new workspace (nothing listed on `replace` any more), it replaces
/// nothing: the link is an ordinary re-link of the same workspace (a rotated credential is stored, the webhook
/// and the replay cursor are kept).
///
/// # Errors
/// [`CatalogError::Taken`] when another provider linked the workspace; [`CatalogError::InvalidState`]
/// when profiles are listed on another workspace of this provider and `replace` does not name it, when it names
/// a workspace the provider is not linked to, or when the replaced workspace still has open sales
/// ([`replace_blockers`]).
pub async fn link_plan(
    sys: &mut PgConnection,
    provider: Uuid,
    workspace_ref: &str,
    replace: Option<&str>,
) -> Result<LinkPlan, CatalogError> {
    let taken: bool = sqlx::query_scalar(
        "/* tenancy: one provider per workspace — across providers (system pool; the UNIQUE key backs it) */ \
         SELECT EXISTS (SELECT 1 FROM providers WHERE ever_now_workspace_ref = $1 AND id <> $2)",
    )
    .bind(workspace_ref)
    .bind(provider)
    .fetch_one(&mut *sys)
    .await?;
    if taken {
        return Err(CatalogError::Taken("workspace_ref".to_owned()));
    }
    let row = sqlx::query(
        "SELECT p.ever_now_workspace_ref, i.settings, \
           (SELECT count(*) FROM ever_now_profile_links l WHERE l.provider_id = p.id AND l.archived_at IS NULL \
              AND l.sync_state <> 'closed' AND l.workspace_ref IS DISTINCT FROM $2) AS live_elsewhere, \
           (SELECT string_agg(DISTINCT l.workspace_ref, '`, `') FROM ever_now_profile_links l \
              WHERE l.provider_id = p.id AND l.archived_at IS NULL AND l.sync_state <> 'closed' \
                AND l.workspace_ref IS DISTINCT FROM $2) AS listed_on, \
           (SELECT count(*) FROM ever_now_profile_links l WHERE l.provider_id = p.id AND l.archived_at IS NULL \
              AND l.sync_state <> 'closed' AND l.workspace_ref = $3) AS live_on_replaced \
         FROM providers p LEFT JOIN provider_integrations i ON i.provider_id = p.id AND i.kind = 'ever_now' \
         WHERE p.id = $1",
    )
    .bind(provider)
    .bind(workspace_ref)
    .bind(replace)
    .fetch_one(&mut *sys)
    .await?;
    let current: Option<String> = row.try_get("ever_now_workspace_ref")?;
    let live_elsewhere: i64 = row.try_get("live_elsewhere")?;
    let listed_on: Option<String> = row.try_get("listed_on")?;
    let live_on_replaced: i64 = row.try_get("live_on_replaced")?;
    let replaces = match replace {
        None => None,
        Some(old) if old == workspace_ref => {
            return Err(CatalogError::InvalidState(format!(
                "`{old}` is the workspace being linked: there is nothing to replace"
            )));
        }
        // run again after it was done: the provider is on the new workspace and nothing is left on the old one
        Some(_) if current.as_deref() == Some(workspace_ref) && live_on_replaced == 0 => None,
        Some(old) if current.as_deref() != Some(old) => {
            return Err(CatalogError::InvalidState(match current.as_deref() {
                Some(on) => format!(
                    "the provider is linked to seller workspace `{on}`, not to `{old}`: nothing to replace"
                ),
                None => format!(
                    "the provider is linked to no seller workspace, not to `{old}`: nothing to replace"
                ),
            }));
        }
        Some(old) => Some(old.to_owned()),
    };
    // listings on a third workspace are neither the new one's nor the replaced one's
    if live_elsewhere > 0 && (replaces.is_none() || live_elsewhere != live_on_replaced) {
        let listed_on = listed_on.as_deref().unwrap_or("?");
        let replace_with = current.as_deref().unwrap_or(listed_on);
        return Err(CatalogError::InvalidState(format!(
            "{live_elsewhere} profile(s) are listed on seller workspace `{listed_on}`, whose accounts are not the \
             new workspace's. Moving a provider to another workspace is a staff step: `ever-ops-admin ever-now \
             link-workspace --provider <slug> --replace {replace_with}` moves the listings with the link"
        )));
    }
    if let Some(old) = &replaces {
        refuse_open(&replace_blockers(sys, provider, old).await?, old)?;
    }
    let settings: Option<Value> = row.try_get("settings")?;
    let same = settings.filter(|_| current.as_deref() == Some(workspace_ref));
    let hears_sales = same
        .as_ref()
        .is_some_and(|s| s["webhook_hears"] == HEARS_SALES);
    let events_after = same
        .as_ref()
        .and_then(|s| s["events_after"].as_str().map(ToOwned::to_owned));
    let reuse_webhook = same.and_then(|s| {
        Some((
            s["webhook_id"].as_str()?.to_owned(),
            s["webhook_url"].as_str()?.to_owned(),
            s.get("webhook_secret").filter(|v| v.is_object())?.clone(),
        ))
    });
    Ok(LinkPlan {
        reuse_webhook,
        hears_sales,
        events_after,
        replaces,
    })
}

/// What Ever Now answered while linking (no transaction held during the calls).
#[derive(Debug, Clone)]
pub struct LinkRemote {
    ws: Workspace,
    webhook_id: String,
    webhook_url: String,
    /// The signing secret: sealed already (reused) or in clear (just registered).
    secret: RemoteSecret,
    /// The replay cursor carried over from the plan.
    events_after: Option<String>,
    /// The workspace this link replaces, carried over from the plan.
    replaces: Option<String>,
}

#[derive(Clone)]
enum RemoteSecret {
    Sealed(Value),
    Plain(String),
}

impl std::fmt::Debug for RemoteSecret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Sealed(_) => "Sealed(..)",
            Self::Plain(_) => "Plain(<redacted>)",
        })
    }
}

/// The second step: checks the credential with Ever Now (it must act for `workspace_ref`) and registers
/// this instance's webhook endpoint unless the plan reuses the one already registered.
///
/// # Errors
/// [`CatalogError::Invalid`] for a credential of another workspace or that Ever Now refuses;
/// [`CatalogError::InvalidState`] when Ever Now is unreachable or registers no webhook.
pub async fn link_remote(
    api: &dyn SellerWorkspaceApi,
    plan: LinkPlan,
    hooks_url: &str,
    input: &LinkWorkspace,
) -> Result<LinkRemote, CatalogError> {
    let ws = api.workspace().await.map_err(|e| match e {
        EverNowError::Unavailable(m) => {
            CatalogError::InvalidState(format!("Ever Now is unreachable: {m}"))
        }
        other => CatalogError::Invalid(
            "credential",
            "enum_invalid",
            format!("Ever Now refused the credential: {other}"),
        ),
    })?;
    if ws.id != input.workspace_ref {
        return Err(CatalogError::Invalid(
            "credential",
            "enum_invalid",
            "the credential acts for another seller workspace".to_owned(),
        ));
    }
    let webhook_url = format!(
        "{}/v1/webhooks/ever-now/{}",
        hooks_url.trim_end_matches('/'),
        ws.id
    );
    let listed = |e: EverNowError| {
        CatalogError::InvalidState(format!(
            "Ever Now did not list the workspace's webhooks: {e}"
        ))
    };
    let disable = |id: String| async move {
        match api.disable_webhook(&id).await {
            Ok(()) => Ok(()),
            Err(e) if e.code() == Some("endpoint_not_found") => Ok(()),
            Err(e) => Err(CatalogError::InvalidState(format!(
                "Ever Now did not disable the earlier webhook: {e}"
            ))),
        }
    };
    if let Some((webhook_id, url, sealed)) = plan.reuse_webhook
        && url == webhook_url
    {
        // The stored endpoint is reused only while Ever Now still delivers to it: it turns an endpoint off by
        // itself after repeated failed deliveries, and a re-link is how a provider repairs that.
        let live = api
            .webhooks()
            .await
            .map_err(listed)?
            .iter()
            .any(|w| w.id == webhook_id && w.live());
        if live && plan.hears_sales {
            return Ok(LinkRemote {
                ws,
                webhook_id,
                webhook_url,
                secret: RemoteSecret::Sealed(sealed),
                events_after: plan.events_after,
                replaces: plan.replaces,
            });
        }
        if live {
            // Registered before purchases were consumed: it hears `listing.updated` only. Ever Now keeps one
            // live endpoint per URL and cannot widen one, so the old one is disabled and the URL registered
            // again.
            disable(webhook_id).await?;
        }
    }
    let new = NewWebhook::for_ever_ops(webhook_url.clone());
    let hook = match api.register_webhook(&new).await {
        Ok(hook) => hook,
        Err(e) if e.code() == Some("endpoint_exists") => {
            // Ever Now holds a live endpoint for this URL whose signing secret Ever Ops does not have (an
            // earlier link registered it and never got the answer). A secret is answered once, so that endpoint
            // can only be replaced: it is disabled (never deleted) and the URL registered again.
            for stale in api.webhooks().await.map_err(listed)? {
                if stale.url == webhook_url && stale.live() {
                    disable(stale.id).await?;
                }
            }
            api.register_webhook(&new).await.map_err(|e| {
                CatalogError::InvalidState(format!("Ever Now did not register the webhook: {e}"))
            })?
        }
        Err(e) => {
            return Err(CatalogError::InvalidState(format!(
                "Ever Now did not register the webhook: {e}"
            )));
        }
    };
    let secret = hook.secret.clone().ok_or_else(|| {
        CatalogError::InvalidState("Ever Now answered no webhook secret".to_owned())
    })?;
    Ok(LinkRemote {
        ws,
        webhook_id: hook.id,
        webhook_url,
        secret: RemoteSecret::Plain(secret),
        events_after: plan.events_after,
        replaces: plan.replaces,
    })
}

/// The last step (provider-scoped transaction): seals the credential (and a new signing secret) under the
/// KEK and records the link.
///
/// When the link replaces another workspace ([`link_plan`]'s `replace`), all of it happens in this
/// transaction: the provider must still be on that workspace with nothing open there ([`replace_blockers`],
/// read again under the provider's row lock — the plan was read before Ever Now was called), its listings there
/// move to the new one (`move_listings`), and the move is audited (`ever_now.workspace_replaced`: from where,
/// which listings, the accounts they had there). What moved is answered beside the link.
///
/// # Errors
/// [`CatalogError::Taken`] when another provider linked the workspace meanwhile (the UNIQUE key);
/// [`CatalogError::InvalidState`] when the replaced workspace changed or got an open sale meanwhile;
/// database failures.
pub async fn link_store(
    conn: &mut PgConnection,
    provider: Uuid,
    by: Option<Uuid>,
    kek: &SealKey,
    input: &LinkWorkspace,
    remote: LinkRemote,
) -> Result<(WorkspaceLink, Option<Replaced>), CatalogError> {
    if let Some(old) = &remote.replaces {
        replace_still_allowed(conn, provider, old).await?;
    }
    let seal = |purpose: &str, plain: &str| {
        kek.seal(&aad(provider, purpose), plain.as_bytes())
            .map_err(|e| CatalogError::InvalidState(e.to_string()))
    };
    let webhook_secret = match remote.secret {
        RemoteSecret::Sealed(v) => v,
        RemoteSecret::Plain(p) => json!(seal("ever_now.webhook_secret", &p)?),
    };
    let ws = remote.ws;
    let settings = json!({
        "workspace_ref": ws.id, "name": ws.name, "scopes": ws.scopes, "webhook_id": remote.webhook_id,
        "webhook_url": remote.webhook_url, "webhook_hears": HEARS_SALES, "events_after": remote.events_after,
        "credential": seal("ever_now.credential", &input.credential)?,
        "webhook_secret": webhook_secret,
        "payees": ws.payees,
    });
    sqlx::query(
        "INSERT INTO provider_integrations (provider_id, kind, settings, secret_ref, enabled, updated_by, updated_at) \
         VALUES ($1, 'ever_now', $2, 'db:sealed:EVER_OPS_CONNECTORS_KEK', true, $3, now()) \
         ON CONFLICT (provider_id, kind) DO UPDATE SET settings = EXCLUDED.settings, secret_ref = EXCLUDED.secret_ref, \
           enabled = true, updated_by = EXCLUDED.updated_by, updated_at = now()",
    )
    .bind(provider)
    .bind(&settings)
    .bind(by)
    .execute(&mut *conn)
    .await?;
    // the payee follows the workspace's: a seller-of-record payee = Ever Ops (hosted); its own = the owner
    let payee = if ws.payees.iter().any(|p| p.kind == "seller_of_record") {
        "ever_ops"
    } else {
        "workspace_owner"
    };
    sqlx::query(
        "UPDATE providers SET ever_now_workspace_ref = $2, ever_now_credentials_ref = 'db:provider_integrations/ever_now', \
           ever_now_webhook_id = $3, ever_now_webhook_secret_ref = 'db:provider_integrations/ever_now', ever_now_payee = $4 \
         WHERE id = $1 AND id = ANY (app_provider_ids())",
    )
    .bind(provider)
    .bind(&ws.id)
    .bind(&remote.webhook_id)
    .bind(payee)
    .execute(&mut *conn)
    .await?;
    let replaced = match remote.replaces {
        Some(old) => Some(replace_workspace(conn, provider, by, old, &ws.id, payee).await?),
        None => None,
    };
    Ok((workspace(conn, provider).await?, replaced))
}

/// In the link's transaction, before anything is written: the provider is still on the workspace the plan
/// replaces (its row locked until the link commits), and nothing is open there ([`replace_blockers`]).
async fn replace_still_allowed(
    conn: &mut PgConnection,
    provider: Uuid,
    old: &str,
) -> Result<(), CatalogError> {
    let current: Option<String> = sqlx::query_scalar(
        "SELECT ever_now_workspace_ref FROM providers WHERE id = $1 AND id = ANY (app_provider_ids()) FOR UPDATE",
    )
    .bind(provider)
    .fetch_optional(&mut *conn)
    .await?
    .ok_or(CatalogError::NotFound)?;
    if current.as_deref() != Some(old) {
        return Err(CatalogError::InvalidState(format!(
            "the provider's seller workspace changed while it was being linked (it was `{old}`, it is `{}`): \
             run the link again",
            current.as_deref().unwrap_or("none")
        )));
    }
    refuse_open(&replace_blockers(conn, provider, old).await?, old)
}

/// The replacement itself, in the link's transaction: the listings move (`move_listings`) and the audit row
/// says from where, which listings and the accounts they had there.
async fn replace_workspace(
    conn: &mut PgConnection,
    provider: Uuid,
    by: Option<Uuid>,
    old: String,
    new: &str,
    payee: &str,
) -> Result<Replaced, CatalogError> {
    let moved = move_listings(conn, provider, &old, new, payee).await?;
    let (actor_kind, actor_id) = by.map_or_else(
        || {
            (
                ever_ops_db::events::ActorKind::System,
                "cli:ever-now link-workspace".to_owned(),
            )
        },
        |user| {
            (
                ever_ops_db::events::ActorKind::ProviderMember,
                format!("user:{user}"),
            )
        },
    );
    ever_ops_db::events::audit(
        &mut *conn,
        &ever_ops_db::events::Audit {
            org_id: None,
            provider_id: Some(provider),
            actor_kind,
            actor_id,
            scope: None,
            action: "ever_now.workspace_replaced",
            target_kind: "provider",
            target_id: provider.to_string(),
            before: Some(json!({ "workspace_ref": old, "listings": moved })),
            after: Some(json!({
                "workspace_ref": new,
                "listings": moved.iter().map(|m| &m.handle).collect::<Vec<_>>(),
            })),
            request_id: None,
        },
    )
    .await?;
    Ok(Replaced {
        workspace_ref: old,
        moved,
    })
}

/// The workspace a link replaced and what moved from it ([`link_store`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Replaced {
    /// The replaced workspace's id (as Ever Ops held it).
    pub workspace_ref: String,
    /// The listings that moved to the new workspace, by handle.
    pub moved: Vec<MovedListing>,
}

/// A listing that moved with a replaced link.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MovedListing {
    /// Its handle.
    pub handle: String,
    /// The account it had on the replaced workspace (it stays there; the link no longer names it).
    pub account_on_replaced_workspace: Option<String>,
}

/// What still ties the provider to a workspace a link would replace (`old`): sales Ever Ops imported from it
/// that are not over, and deliveries from it the worker has not applied yet. Empty = nothing is orphaned by the
/// move.
///
/// Everything still to happen to such a sale — the capture that names the buyer and sends the activation (read
/// back with `old`'s credential), the start, a refund that revokes the hours — arrives only from `old`: its
/// webhook URL and its event replay. Once the link moves, Ever Ops refuses `old`'s deliveries at the door and
/// replays the new workspace only, so the engagement would keep hours Ever Now refunded and its buyer might
/// never be mailed. A sale is over when it is cancelled, `unmatched` or `ignored`, or its engagement ended.
///
/// An engagement bought on one of the listings is otherwise not orphaned: the listing moves as the same row,
/// so the engagement, its hours and its price history stay on it. (A database whose provider is on a
/// placeholder workspace — the demo seed — has no sale from it: Ever Ops never heard that workspace.)
///
/// # Errors
/// Database failures.
pub async fn replace_blockers(
    conn: &mut PgConnection,
    provider: Uuid,
    old: &str,
) -> Result<Vec<String>, sqlx::Error> {
    let open: Vec<(String, String, Option<String>, Option<String>)> = sqlx::query_as(
        "SELECT s.slot_id, s.state, e.code, e.state::text FROM ever_now_sales s \
           LEFT JOIN engagements e ON e.id = s.engagement_id AND e.provider_id = s.provider_id \
         WHERE s.provider_id = $1 AND s.workspace_ref = $2 AND s.cancelled_at IS NULL \
           AND s.state IN ('pending','imported') AND (e.id IS NULL OR e.state <> 'ended') \
         ORDER BY s.created_at, s.slot_id",
    )
    .bind(provider)
    .bind(old)
    .fetch_all(&mut *conn)
    .await?;
    let mut out: Vec<String> = open
        .into_iter()
        .map(
            |(slot, state, code, engagement_state)| match (code, engagement_state) {
                (Some(code), Some(running)) => {
                    format!("sale `{slot}` (engagement {code}, {running})")
                }
                _ if state == "pending" => {
                    format!(
                        "sale `{slot}` (pending: a later fact arrived, the sale itself not yet)"
                    )
                }
                _ => format!("sale `{slot}` ({state})"),
            },
        )
        .collect();
    let waiting: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM webhook_inbox WHERE source = 'ever_now' AND acknowledged_at IS NULL \
           AND left(source_event, length($1)) = $1 AND (provider_id IS NULL OR provider_id = $2)",
    )
    .bind(format!("ever_now:{old}:"))
    .bind(provider)
    .fetch_one(&mut *conn)
    .await?;
    if waiting > 0 {
        out.push(format!(
            "{waiting} event(s) from it the worker has not applied yet"
        ));
    }
    Ok(out)
}

/// Refuses a replacement while [`replace_blockers`] found anything.
fn refuse_open(blockers: &[String], old: &str) -> Result<(), CatalogError> {
    if blockers.is_empty() {
        return Ok(());
    }
    Err(CatalogError::InvalidState(format!(
        "seller workspace `{old}` cannot be replaced yet: {}. What is left of a sale (the capture that names the \
         buyer and sends the activation, the start, a refund that revokes the hours) arrives only from `{old}`, \
         and Ever Ops stops hearing `{old}` once the link moves. Replace it when these sales have ended or been \
         cancelled (`ever-ops-admin ever-now sales`)",
        blockers.join("; ")
    )))
}

/// Moves the provider's listings from the workspace a link replaces to the new one, in the link's transaction.
///
/// A listing keeps its row, its handle and everything that hangs on it (engagements, hours, the price history).
/// What it loses is the account: that one lives on the old workspace and is not the new workspace's. The link
/// then waits (`requested`, no account) until [`adopt`] attaches the account the new workspace holds for it, or —
/// where the push is on — "List on Ever Now" creates one. Its payout destination follows the new workspace's
/// payee. Nothing is written to Ever Now, and nothing is deleted: the old workspace's accounts stay as they are
/// there, and a closed or archived link stays on the old workspace as history.
async fn move_listings(
    conn: &mut PgConnection,
    provider: Uuid,
    old: &str,
    new: &str,
    payee: &str,
) -> Result<Vec<MovedListing>, CatalogError> {
    let moved = sqlx::query(
        "WITH was AS (SELECT id, handle::text AS handle, ever_now_account_ref FROM ever_now_profile_links \
                       WHERE provider_id = $1 AND workspace_ref = $2 AND archived_at IS NULL \
                         AND sync_state <> 'closed' FOR UPDATE) \
         UPDATE ever_now_profile_links l \
            SET workspace_ref = $3, ever_now_account_ref = NULL, profile_url = NULL, sync_state = 'requested', \
                last_error = NULL, last_pushed_at = NULL, listing_mirror = '{}'::jsonb, payout_destination = $4, \
                created_by_job = 'ever_now.replace_workspace' \
           FROM was WHERE l.id = was.id AND l.provider_id = $1 \
         RETURNING was.handle, was.ever_now_account_ref",
    )
    .bind(provider)
    .bind(old)
    .bind(new)
    .bind(payee)
    .fetch_all(&mut *conn)
    .await?;
    let mut listings = moved
        .iter()
        .map(|r| {
            Ok(MovedListing {
                handle: r.try_get("handle")?,
                account_on_replaced_workspace: r.try_get("ever_now_account_ref")?,
            })
        })
        .collect::<Result<Vec<_>, sqlx::Error>>()?;
    listings.sort_by(|a, b| a.handle.cmp(&b.handle));
    Ok(listings)
}

/// The handles of the provider's listings that wait for their account on the linked workspace (moved there by a
/// replaced link, or requested and never created): what [`adopt`] attaches accounts to.
///
/// # Errors
/// Database failures.
pub async fn awaiting_account(
    conn: &mut PgConnection,
    provider: Uuid,
) -> Result<Vec<String>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT handle::text FROM ever_now_profile_links WHERE provider_id = $1 AND ever_now_account_ref IS NULL \
           AND archived_at IS NULL AND sync_state IN ('requested','error') ORDER BY handle",
    )
    .bind(provider)
    .fetch_all(conn)
    .await
}

/// The provider's workspace credential, opened (system pool).
async fn credential(
    sys: &mut PgConnection,
    provider: Uuid,
    kek: &SealKey,
    purpose: &str,
) -> Result<String, SyncError> {
    let settings: Option<Value> = sqlx::query_scalar(
        "SELECT settings FROM provider_integrations WHERE provider_id = $1 AND kind = 'ever_now' AND enabled",
    )
    .bind(provider)
    .fetch_optional(&mut *sys)
    .await?;
    let key = if purpose == "ever_now.credential" {
        "credential"
    } else {
        "webhook_secret"
    };
    let sealed: Sealed = settings
        .and_then(|s| serde_json::from_value(s[key].clone()).ok())
        .ok_or_else(|| {
            SyncError::Park("the provider has not linked an Ever Now seller workspace".to_owned())
        })?;
    let plain = kek
        .open(&aad(provider, purpose), &sealed)
        .map_err(|e| SyncError::Park(format!("the sealed {key} does not open: {e}")))?;
    String::from_utf8(plain).map_err(|_| SyncError::Park(format!("the sealed {key} is not text")))
}

/// A seller-workspace client acting for `provider` with its sealed credential (system pool): what the sale
/// import reads a slot back with, and what the catch-up replays the workspace's events with.
///
/// # Errors
/// [`SyncError::Park`] when the provider linked no workspace or its credential does not open;
/// [`SyncError::Retry`] when the client cannot be built.
pub async fn client_for(
    sys: &mut PgConnection,
    settings: &EverNowSettings,
    connect: &Connect,
    provider: Uuid,
) -> Result<Box<dyn SellerWorkspaceApi>, SyncError> {
    let secret = credential(sys, provider, &settings.kek, "ever_now.credential").await?;
    connect(&secret).map_err(|e| SyncError::Retry(e.to_string()))
}

/// Whether the provider holds a working link of this account to this subject (what "linked before" means).
async fn link_is_live(
    conn: &mut PgConnection,
    provider: Uuid,
    account: &str,
    subject_kind: &str,
    subject: Uuid,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM ever_now_profile_links WHERE provider_id = $1 AND ever_now_account_ref = $2                           AND subject_kind = $3 AND subject_id = $4 AND archived_at IS NULL                           AND sync_state <> 'closed')",
    )
    .bind(provider)
    .bind(account)
    .bind(subject_kind)
    .bind(subject)
    .fetch_one(conn)
    .await
}

/// Ever Now's public page of an account as Ever Ops stores it, `<origin>/@<handle>`, from the address Ever Now
/// answered for that account. A one-segment address of that very handle on its origin gives the `@` form,
/// whether it came without the `@` (the older address form, which now answers 404) or with
/// it. Anything else (another path or handle, a query, a fragment, credentials) is kept as received, and logged.
#[must_use]
pub fn ever_now_profile_url(answered: &str, handle: &str) -> String {
    let at = profile_address(answered)
        .filter(|(_, segment)| *segment == handle)
        .map(|(origin, _)| format!("{origin}/@{handle}"));
    at.unwrap_or_else(|| {
        tracing::warn!(
            answered,
            handle,
            "Ever Now answered a profile address that is not <origin>/@<handle>: stored as received"
        );
        answered.to_owned()
    })
}

/// An address of one handle, `<scheme>://<host[:port]>/<handle>` or `…/@<handle>` (one trailing slash
/// tolerated): its origin and the handle. `None` for anything else (another path, a query, a fragment,
/// credentials, a segment that is no handle).
fn profile_address(url: &str) -> Option<(&str, &str)> {
    let (scheme, rest) = url.split_once("://")?;
    let (host, path) = rest.split_once('/')?;
    let segment = path.strip_suffix('/').unwrap_or(path);
    let segment = segment.strip_prefix('@').unwrap_or(segment);
    let plain_host = !host.is_empty()
        && host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b':'));
    (matches!(scheme, "https" | "http") && plain_host && crate::valid_slug(segment))
        .then(|| (&url[..scheme.len() + 3 + host.len()], segment))
}

/// The agent, team or person an account is adopted for.
struct AdoptSubject<'a> {
    kind: &'a str,
    id: Uuid,
    badges: &'a [String],
}

/// Links one account of the workspace to its subject: `linked`, `already` (this very link exists and works) or
/// `conflict` (something else holds the handle, the account or the profile: a closed link, another account of
/// the same profile, another provider).
///
/// A listing of this very subject that **waits for its account** (its workspace was replaced, or it was
/// requested and never created) takes the account Ever Now holds: the link, and every engagement on it, stays
/// the same row. Never when another link already holds the handle or the account.
async fn link_account(
    tx: &mut PgConnection,
    provider: Uuid,
    workspace: &str,
    account: &ever_ops_evernow_api::AccountRef,
    handle: &str,
    profile_url: &str,
    subject: &AdoptSubject<'_>,
) -> Result<&'static str, sqlx::Error> {
    let state = if account.paused { "paused" } else { "active" };
    let attached = sqlx::query(
        "UPDATE ever_now_profile_links l \
            SET workspace_ref = $4, ever_now_account_ref = $5, handle = $6::citext, profile_url = $7, badges = $8, \
                sync_state = $9, last_error = NULL, created_by_job = 'ever_now.adopt' \
          WHERE l.provider_id = $1 AND l.subject_kind = $2 AND l.subject_id = $3 \
            AND l.ever_now_account_ref IS NULL AND l.archived_at IS NULL AND l.sync_state IN ('requested','error') \
            AND NOT EXISTS (SELECT 1 FROM ever_now_profile_links o WHERE o.id <> l.id \
                              AND (o.handle = $6::citext OR o.ever_now_account_ref = $5))",
    )
    .bind(provider)
    .bind(subject.kind)
    .bind(subject.id)
    .bind(workspace)
    .bind(&account.id)
    .bind(handle)
    .bind(profile_url)
    .bind(subject.badges)
    .bind(state)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    if attached == 1 {
        return Ok("linked");
    }
    let linked = sqlx::query(
        "INSERT INTO ever_now_profile_links (provider_id, subject_kind, subject_id, workspace_ref, ever_now_account_ref, \
           handle, profile_url, kind, badges, sync_state, created_by_job) \
         VALUES ($1, $2, $3, $4, $5, $6::citext, $7, $8, $9, $10, 'ever_now.adopt') \
         ON CONFLICT DO NOTHING",
    )
    .bind(provider)
    .bind(subject.kind)
    .bind(subject.id)
    .bind(workspace)
    .bind(&account.id)
    .bind(handle)
    .bind(profile_url)
    .bind(&account.kind)
    .bind(subject.badges)
    .bind(state)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    if linked == 1 {
        return Ok("linked");
    }
    let live = link_is_live(tx, provider, &account.id, subject.kind, subject.id).await?;
    Ok(if live { "already" } else { "conflict" })
}

/// What [`adopt`] did.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Adopted {
    /// Handles linked now.
    pub linked: Vec<String>,
    /// Handles that were linked before.
    pub already: Vec<String>,
    /// Handles of the workspace that name no agent, team or person of the provider (left alone).
    pub unmatched: Vec<String>,
    /// Handles that could not be linked because something else holds the handle, the account or the profile:
    /// a closed or archived link, the profile's link to another account, another provider's link. A person
    /// must look (left alone).
    pub conflicts: Vec<String>,
}

/// Links the accounts the provider's seller workspace **already holds** on Ever Now to the provider's agents,
/// teams and people — by handle = slug (a person also by the handle of its Ever Now URL), same kind. For a
/// workspace whose accounts were created on Ever Now's side (its own roster import, the console): nothing is
/// created or written on Ever Now. A link is what the sale import finds a sold profile by.
///
/// The link starts `paused` or `active` as the account is. System pool; the caller holds no transaction on
/// Ever Now's answer.
///
/// # Errors
/// [`SyncError`]: no linked workspace or credential (park), Ever Now unavailable (retry), database.
pub async fn adopt(
    sys: &PgPool,
    settings: &EverNowSettings,
    connect: &Connect,
    provider: Uuid,
    ever_now_url: &str,
) -> Result<Adopted, SyncError> {
    let mut conn = sys.acquire().await?;
    let workspace: Option<String> =
        sqlx::query_scalar("/* tenancy: one provider by id (CLI / worker, system pool) */ SELECT ever_now_workspace_ref FROM providers WHERE id = $1")
            .bind(provider)
            .fetch_optional(&mut *conn)
            .await?
            .flatten();
    let Some(workspace) = workspace else {
        return Err(SyncError::Park(
            "the provider has not linked an Ever Now seller workspace".to_owned(),
        ));
    };
    let api = client_for(&mut conn, settings, connect, provider).await?;
    let accounts = api.accounts().await.map_err(|e| match e {
        EverNowError::Unavailable(m) => SyncError::Retry(m),
        other => SyncError::Park(format!("listing the workspace's accounts: {other}")),
    })?;
    let mut out = Adopted::default();
    drop(conn);
    let mut tx = sys.begin().await?;
    for a in accounts.iter().filter(|a| !a.deactivated) {
        let Some(handle) = a.handle.as_deref().filter(|h| crate::valid_slug(h)) else {
            continue;
        };
        let (subject_kind, table, extra) = match a.kind.as_str() {
            "agent" => ("agent", "agent_profiles", ""),
            "team" => ("team", "teams", ""),
            // a person also by the handle of its Ever Now URL, as `people::handle_of` reads it: either
            // accepted form, or the older `https://now.ever.co/<handle>` form of a row stored then
            "human" => (
                "person",
                "people",
                " OR rtrim(ever_now_url, '/') IN ('https://now.ever.co/@' || $2, 'https://ever.co/@' || $2, \
                 'https://now.ever.co/' || $2)",
            ),
            _ => continue,
        };
        let subject: Option<Uuid> = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
            "SELECT id FROM {table} WHERE provider_id = $1 AND archived_at IS NULL AND (slug = $2::citext{extra}) \
             ORDER BY (slug = $2::citext) DESC LIMIT 1"
        )))
        .bind(provider)
        .bind(handle)
        .fetch_optional(&mut *tx)
        .await?;
        let Some(subject) = subject else {
            out.unmatched.push(handle.to_owned());
            continue;
        };
        let badges: Vec<String> = match subject_kind {
            "agent" => {
                let managed: bool = sqlx::query_scalar(
                    "SELECT managed FROM agent_profiles WHERE id = $1 AND provider_id = $2",
                )
                .bind(subject)
                .bind(provider)
                .fetch_one(&mut *tx)
                .await?;
                vec![
                    "agent".to_owned(),
                    if managed { "operated" } else { "automated" }.to_owned(),
                ]
            }
            "team" => vec!["team".to_owned(), "operated".to_owned()],
            _ => vec!["human".to_owned()],
        };
        let subject = AdoptSubject {
            kind: subject_kind,
            id: subject,
            badges: &badges,
        };
        // Ever Now's public page of an account: `<origin>/@<handle>`
        let profile_url = format!("{}/@{handle}", ever_now_url.trim_end_matches('/'));
        match link_account(
            &mut tx,
            provider,
            &workspace,
            a,
            handle,
            &profile_url,
            &subject,
        )
        .await?
        {
            "linked" => out.linked.push(handle.to_owned()),
            "already" => out.already.push(handle.to_owned()),
            _ => out.conflicts.push(handle.to_owned()),
        }
    }
    tx.commit().await?;
    Ok(out)
}

/// The webhook signing secret of the workspace `workspace_ref` and its provider (system pool), for the
/// `hooks` role.
///
/// # Errors
/// `None` for a workspace no provider linked.
pub async fn webhook_secret(
    sys: &mut PgConnection,
    workspace_ref: &str,
    kek: &SealKey,
) -> Result<Option<(Uuid, String)>, sqlx::Error> {
    let provider: Option<Uuid> = sqlx::query_scalar(
        "/* tenancy: the webhook names its workspace — system pool */ SELECT id FROM providers WHERE ever_now_workspace_ref = $1",
    )
    .bind(workspace_ref)
    .fetch_optional(&mut *sys)
    .await?;
    let Some(provider) = provider else {
        return Ok(None);
    };
    Ok(credential(sys, provider, kek, "ever_now.webhook_secret")
        .await
        .ok()
        .map(|s| (provider, s)))
}

// ── listing a profile ─────────────────────────────────────────────────────────────────────────────

/// A profile's link to Ever Now, as its provider sees it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct Listed {
    /// `agents` | `humans` | `teams`.
    pub kind: String,
    /// The profile.
    pub slug: String,
    /// The handle on Ever Now.
    pub handle: String,
    /// `requested` | `creating` | `active` | `paused` | `error` | `closed`.
    pub sync_state: String,
    /// Badges pushed (`agent`, `operated` — the small label "Ops" —, `automated`, `team`, `human`).
    pub badges: Vec<String>,
    /// The profile on Ever Now.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub profile_url: Option<String>,
    /// Last push.
    #[serde(
        with = "time::serde::rfc3339::option",
        skip_serializing_if = "Option::is_none"
    )]
    #[schema(value_type = Option<String>, format = DateTime)]
    pub last_pushed_at: Option<OffsetDateTime>,
    /// Last read of the listing.
    #[serde(
        with = "time::serde::rfc3339::option",
        skip_serializing_if = "Option::is_none"
    )]
    #[schema(value_type = Option<String>, format = DateTime)]
    pub last_mirrored_at: Option<OffsetDateTime>,
    /// The last error.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
    /// Where prices, discounts and availability are edited.
    pub edit_on: String,
}

/// `agents` | `humans` | `teams` → (table, link subject kind, Ever Now kind).
pub fn kind_of(path_kind: &str) -> Option<(&'static str, &'static str, &'static str)> {
    match path_kind {
        "agents" => Some(("agent_profiles", "agent", "agent")),
        "humans" => Some(("people", "person", "human")),
        "teams" => Some(("teams", "team", "team")),
        _ => None,
    }
}

/// One subject of the provider (`id`, published + approved, its slug); `NotFound` outside.
async fn subject(
    conn: &mut PgConnection,
    provider: Uuid,
    table: &str,
    slug: &str,
) -> Result<(Uuid, bool, String), CatalogError> {
    let row: Option<(Uuid, String, String)> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT id, publication::text, moderation::text FROM {table} WHERE slug = $1 AND provider_id = $2 \
           AND provider_id = ANY (app_provider_ids()) AND archived_at IS NULL"
    )))
    .bind(slug)
    .bind(provider)
    .fetch_optional(conn)
    .await?;
    let (id, publication, moderation) = row.ok_or(CatalogError::NotFound)?;
    Ok((
        id,
        publication == "published" && moderation == "approved",
        moderation,
    ))
}

/// Resolves a profile of the provider before anything else (so a foreign slug answers `404`).
///
/// # Errors
/// [`CatalogError::NotFound`].
pub async fn resolve(
    conn: &mut PgConnection,
    provider: Uuid,
    path_kind: &str,
    slug: &str,
) -> Result<Uuid, CatalogError> {
    let (table, _, _) = kind_of(path_kind).ok_or(CatalogError::NotFound)?;
    Ok(subject(conn, provider, table, slug).await?.0)
}

/// Why a profile cannot be listed — or stay listed.
enum ListingProblem {
    /// What keeps it from being listed.
    State(String),
    /// The team's composition guard.
    Team(Vec<String>),
}

impl ListingProblem {
    fn reason(&self) -> String {
        match self {
            Self::State(m) => m.clone(),
            Self::Team(p) => format!("the team fails its composition guard: {}", p.join("; ")),
        }
    }
}

/// The catalogue's listing rules for one profile (catalogue-spec §4, the team composition guard):
/// checked when listing is asked for and again on every push, so an agent whose release is withdrawn or a
/// team that stops passing its guard is paused on Ever Now. `None` when the profile can be listed.
async fn listing_problem(
    conn: &mut PgConnection,
    provider: Uuid,
    subject_kind: &str,
    id: Uuid,
) -> Result<Option<ListingProblem>, sqlx::Error> {
    match subject_kind {
        "agent" => {
            let a = sqlx::query(
                "SELECT a.managed, (r.status = 'available') AS released, r.manifest->'agent'->>'mode' AS mode, \
                   EXISTS (SELECT 1 FROM operator_certifications c WHERE c.agent_profile_id = a.id AND c.revoked_at IS NULL \
                             AND c.person_id = a.default_operator_person_id) AS certified \
                 FROM agent_profiles a LEFT JOIN agent_releases r ON r.id = a.current_release_id \
                 WHERE a.id = $1 AND a.provider_id = $2",
            )
            .bind(id)
            .bind(provider)
            .fetch_one(&mut *conn)
            .await?;
            let managed: bool = a.try_get("managed")?;
            if a.try_get::<Option<bool>, _>("released")? != Some(true) {
                return Ok(Some(ListingProblem::State(
                    "the agent has no available release: register one from its agent.lock.json"
                        .to_owned(),
                )));
            }
            if managed && !a.try_get::<bool, _>("certified")? {
                return Ok(Some(ListingProblem::State(
                    "an operated agent is listed with a certified default operator (catalogue-spec §4)"
                        .to_owned(),
                )));
            }
            if let Some(mode) = a.try_get::<Option<String>, _>("mode")?
                && (mode == "operated") != managed
            {
                return Ok(Some(ListingProblem::State(format!(
                    "the catalogue says {} but the release's manifest says {mode}: make them agree",
                    if managed { "operated" } else { "automated" }
                ))));
            }
            Ok(None)
        }
        "team" => {
            let problems: Vec<String> = sqlx::query_scalar("SELECT teams_publishable($1)")
                .bind(id)
                .fetch_one(&mut *conn)
                .await?;
            Ok((!problems.is_empty()).then_some(ListingProblem::Team(problems)))
        }
        _ => Ok(None),
    }
}

/// "List on Ever Now" for one profile (provider-scoped transaction): the catalogue's listing rules, then
/// the link (created once, idempotent on the profile) and a sync job.
///
/// # Errors
/// [`CatalogError::InvalidState`] naming what keeps the profile from being listed;
/// [`CatalogError::TeamIncomplete`] for a team that fails its composition guard.
#[allow(
    clippy::too_many_lines,
    reason = "the listing rules of the three kinds, in one place"
)]
pub async fn request_listing(
    conn: &mut PgConnection,
    provider: Uuid,
    path_kind: &str,
    slug: &str,
) -> Result<Listed, CatalogError> {
    let (table, subject_kind, now_kind) = kind_of(path_kind).ok_or(CatalogError::NotFound)?;
    let (id, public, moderation) = subject(conn, provider, table, slug).await?;
    let p = sqlx::query(
        "SELECT slug::text AS slug, ever_now_workspace_ref, ever_now_payee, status::text AS status FROM providers \
         WHERE id = $1 AND id = ANY (app_provider_ids())",
    )
    .bind(provider)
    .fetch_one(&mut *conn)
    .await?;
    let workspace: Option<String> = p.try_get("ever_now_workspace_ref")?;
    let Some(workspace) = workspace else {
        return Err(CatalogError::InvalidState(
            "link your Ever Now seller workspace first (PUT …/ever-now/workspace)".to_owned(),
        ));
    };
    if !public {
        return Err(CatalogError::InvalidState(if moderation == "approved" {
            "publish the profile first".to_owned()
        } else {
            format!(
                "the profile waits for Ever Ops moderation ({moderation}): it is listed once approved"
            )
        }));
    }
    match listing_problem(conn, provider, subject_kind, id).await? {
        Some(ListingProblem::State(m)) => return Err(CatalogError::InvalidState(m)),
        Some(ListingProblem::Team(problems)) => return Err(CatalogError::TeamIncomplete(problems)),
        None => {}
    }
    let mut badges: Vec<String> = Vec::new();
    let mut handle = slug.to_owned();
    match subject_kind {
        "agent" => {
            let managed: bool = sqlx::query_scalar(
                "SELECT managed FROM agent_profiles WHERE id = $1 AND provider_id = $2",
            )
            .bind(id)
            .bind(provider)
            .fetch_one(&mut *conn)
            .await?;
            badges.push("agent".to_owned());
            badges.push(if managed { "operated" } else { "automated" }.to_owned());
        }
        "team" => {
            badges.push("team".to_owned());
            let operated: bool = sqlx::query_scalar(
                "SELECT EXISTS (SELECT 1 FROM team_members WHERE team_id = $1 AND provider_id = $2 AND managed \
                   AND upper_inf(active_during))",
            )
            .bind(id)
            .bind(provider)
            .fetch_one(&mut *conn)
            .await?;
            if operated {
                badges.push("operated".to_owned());
            }
        }
        _ => {
            badges.push("human".to_owned());
            let url: Option<String> = sqlx::query_scalar(
                "SELECT ever_now_url FROM people WHERE id = $1 AND provider_id = $2",
            )
            .bind(id)
            .bind(provider)
            .fetch_one(&mut *conn)
            .await?;
            if let Some(h) = url.as_deref().and_then(crate::people::handle_of) {
                h.clone_into(&mut handle);
            }
        }
    }
    let payee: String = p.try_get("ever_now_payee")?;
    let destination = if payee == "workspace_owner" {
        "workspace_owner"
    } else {
        "ever_ops"
    };
    // handles are one space across Ever Now (and across Ever Ops's links): a handle another profile holds
    // falls back to `<handle>-<provider>`, as the worker does when Ever Now has it taken
    let provider_slug: String = p.try_get("slug")?;
    let fallback = format!("{handle}-{provider_slug}");
    for (attempt, candidate) in [&handle, &fallback].into_iter().enumerate() {
        let mut savepoint = sqlx::Connection::begin(&mut *conn).await?;
        let inserted = sqlx::query(
            "INSERT INTO ever_now_profile_links (provider_id, subject_kind, subject_id, workspace_ref, handle, kind, badges, \
               payout_destination, sync_state) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, 'requested') \
             ON CONFLICT (subject_kind, subject_id) DO UPDATE SET badges = EXCLUDED.badges, archived_at = NULL, \
               sync_state = CASE WHEN ever_now_profile_links.sync_state IN ('error', 'closed') AND ever_now_profile_links.ever_now_account_ref IS NULL \
                                 THEN 'requested' ELSE ever_now_profile_links.sync_state END",
        )
        .bind(provider)
        .bind(subject_kind)
        .bind(id)
        .bind(&workspace)
        .bind(candidate)
        .bind(now_kind)
        .bind(&badges)
        .bind(destination)
        .execute(&mut *savepoint)
        .await;
        match inserted {
            Ok(_) => {
                savepoint.commit().await?;
                break;
            }
            Err(sqlx::Error::Database(db))
                if attempt == 0
                    && db.code().as_deref() == Some("23505")
                    && db.constraint().is_some_and(|c| c.contains("handle")) =>
            {
                savepoint.rollback().await?;
            }
            Err(e) => return Err(e.into()),
        }
    }
    enqueue_for_subject(conn, provider, subject_kind, id).await?;
    listed(conn, provider, path_kind, slug)
        .await?
        .ok_or(CatalogError::NotFound)
}

/// The link of one profile (`None` while not listed).
///
/// # Errors
/// [`CatalogError::NotFound`] for a profile outside the provider.
pub async fn listed(
    conn: &mut PgConnection,
    provider: Uuid,
    path_kind: &str,
    slug: &str,
) -> Result<Option<Listed>, CatalogError> {
    let (table, subject_kind, _) = kind_of(path_kind).ok_or(CatalogError::NotFound)?;
    let (id, _, _) = subject(conn, provider, table, slug).await?;
    let row = sqlx::query(
        "SELECT handle::text AS handle, sync_state, badges, profile_url, last_pushed_at, last_mirrored_at, last_error \
         FROM ever_now_profile_links WHERE subject_kind = $1 AND subject_id = $2 AND provider_id = $3 AND archived_at IS NULL",
    )
    .bind(subject_kind)
    .bind(id)
    .bind(provider)
    .fetch_optional(conn)
    .await?;
    row.map(|r| {
        Ok::<Listed, sqlx::Error>(Listed {
            kind: path_kind.to_owned(),
            slug: slug.to_owned(),
            handle: r.try_get("handle")?,
            sync_state: r.try_get("sync_state")?,
            badges: r.try_get("badges")?,
            profile_url: r.try_get("profile_url")?,
            last_pushed_at: r.try_get("last_pushed_at")?,
            last_mirrored_at: r.try_get("last_mirrored_at")?,
            last_error: r.try_get("last_error")?,
            edit_on: "Ever Now seller console (prices, discounts, availability)".to_owned(),
        })
    })
    .transpose()
    .map_err(CatalogError::from)
}

/// Queues a push for every live link of the subject and, for an agent or a person, of the teams it sits
/// in (their member list shows it) — in the caller's transaction, so an edit and its push commit together.
/// At most one waiting push per link (`ever_now_push_waiting`: a burst of edits, or a provider looping
/// `pull`, queues one; a running push does not count, so an edit made while it runs gets its own).
///
/// # Errors
/// Database failures.
pub async fn enqueue_for_subject(
    conn: &mut PgConnection,
    provider: Uuid,
    subject_kind: &str,
    id: Uuid,
) -> Result<u64, sqlx::Error> {
    let n = sqlx::query(
        "INSERT INTO ops_job (kind, payload) \
         SELECT $4, jsonb_build_object('link', l.id) FROM ever_now_profile_links l \
         WHERE l.provider_id = $1 AND l.archived_at IS NULL AND l.sync_state <> 'closed' \
           AND NOT ever_now_push_waiting(l.id) \
           AND ((l.subject_kind = $2 AND l.subject_id = $3) \
                OR (l.subject_kind = 'team' AND l.subject_id IN ( \
                      SELECT team_id FROM team_members WHERE provider_id = $1 AND upper_inf(active_during) \
                        AND (agent_profile_id = $3 OR person_id = $3))))",
    )
    .bind(provider)
    .bind(subject_kind)
    .bind(id)
    .bind(JOB_SYNC)
    .execute(conn)
    .await?
    .rows_affected();
    Ok(n)
}

/// [`enqueue_for_subject`] for a profile named by its slug (`subject_kind`: `agent` | `person` | `team`);
/// nothing for an unknown slug.
///
/// # Errors
/// Database failures.
pub async fn enqueue_for_slug(
    conn: &mut PgConnection,
    provider: Uuid,
    subject_kind: &str,
    slug: &str,
) -> Result<u64, sqlx::Error> {
    let id: Option<Uuid> = sqlx::query_scalar(
        "SELECT id FROM agent_profiles WHERE $2 = 'agent' AND slug = $3::citext AND provider_id = $1 \
         UNION ALL SELECT id FROM people WHERE $2 = 'person' AND slug = $3::citext AND provider_id = $1 \
         UNION ALL SELECT id FROM teams WHERE $2 = 'team' AND slug = $3::citext AND provider_id = $1",
    )
    .bind(provider)
    .bind(subject_kind)
    .bind(slug)
    .fetch_optional(&mut *conn)
    .await?;
    match id {
        Some(id) => enqueue_for_subject(conn, provider, subject_kind, id).await,
        None => Ok(0),
    }
}

/// Queues a push for every live link of the provider (drift repair, a re-linked workspace).
///
/// # Errors
/// Database failures.
pub async fn enqueue_provider(conn: &mut PgConnection, provider: Uuid) -> Result<u64, sqlx::Error> {
    let n = sqlx::query(
        "INSERT INTO ops_job (kind, payload) SELECT $2, jsonb_build_object('link', l.id) FROM ever_now_profile_links l \
         WHERE l.provider_id = $1 AND l.archived_at IS NULL AND l.sync_state <> 'closed' \
           AND NOT ever_now_push_waiting(l.id)",
    )
    .bind(provider)
    .bind(JOB_SYNC)
    .execute(conn)
    .await?
    .rows_affected();
    Ok(n)
}

/// The sweep (worker, every 15 minutes): a push for every live link not pushed for 15 minutes
/// (integrations §1.5, drift repair). Its jobs carry a `run_at`, so they queue behind every fresh edit
/// (claims take jobs without one first).
///
/// # Errors
/// Database failures.
pub async fn sweep(sys: &PgPool) -> Result<u64, sqlx::Error> {
    let n = sqlx::query(
        "/* tenancy: worker sweep over every provider's links */ INSERT INTO ops_job (kind, payload, run_at) \
         SELECT $1, jsonb_build_object('link', l.id, 'sweep', true), now() FROM ever_now_profile_links l \
         WHERE l.archived_at IS NULL AND l.sync_state NOT IN ('closed') \
           AND (l.last_pushed_at IS NULL OR l.last_pushed_at < now() - interval '15 minutes') \
           AND NOT EXISTS (SELECT 1 FROM ops_job j WHERE j.kind = $1 AND j.completed_at IS NULL AND j.parked_at IS NULL \
                             AND j.payload->>'link' = l.id::text)",
    )
    .bind(JOB_SYNC)
    .execute(sys)
    .await?
    .rows_affected();
    Ok(n)
}

// ── the push (worker) ─────────────────────────────────────────────────────────────────────────────

struct LinkRow {
    id: Uuid,
    provider: Uuid,
    subject_kind: String,
    subject_id: Uuid,
    handle: String,
    kind: String,
    account: Option<String>,
    mirrored_version: Option<u64>,
}

fn cut(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_owned()
    } else {
        let mut out: String = s.chars().take(max.saturating_sub(1)).collect();
        out.push('…');
        out
    }
}

fn tr(v: &Value, f: &str) -> String {
    v.get("en")
        .and_then(|e| e.get(f))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned()
}

/// The operational facts of a link's subject (integrations §1.2), plus the badges and, for a team,
/// its member handles (`{team_member_id: handle}`).
#[allow(
    clippy::too_many_lines,
    reason = "the three profile kinds, field by field"
)]
async fn desired(
    sys: &mut PgConnection,
    link: &LinkRow,
    instance_url: &str,
) -> Result<Desired, SyncError> {
    let p = sqlx::query(
        "/* tenancy: the link's own provider (worker, system pool) */ \
         SELECT p.display_name, p.website_url, p.status::text AS status FROM providers p WHERE p.id = $1",
    )
    .bind(link.provider)
    .fetch_one(&mut *sys)
    .await?;
    let provider_name: String = p.try_get("display_name")?;
    let site: String = p.try_get("website_url")?;
    let provider_active = p.try_get::<String, _>("status")? == "active";
    let operated_by = OperatedBy {
        name: provider_name.clone(),
        url: site.clone(),
    };
    let ever_ops_link = EverOpsLink {
        instance_url: instance_url.trim_end_matches('/').to_owned(),
        kind: link.kind.clone(),
        reference: link.subject_id.to_string(),
        provider_ref: link.provider.to_string(),
    };
    let base = instance_url.trim_end_matches('/');
    let mut profile = Profile {
        managed_by: Some(ever_ops_evernow_api::MANAGED_BY.to_owned()),
        ever_ops_link: Some(ever_ops_link),
        operated_by: Some(operated_by),
        access_endpoint: Some(format!("{base}/activate")),
        access_docs_url: Some(format!("{base}/docs/ever-now")),
        access_notes: Some(
            "You'll get a personal activation link within minutes of your purchase; it is also posted in this conversation."
                .to_owned(),
        ),
        ..Profile::default()
    };
    let mut badges = Vec::new();
    let mut member_refs = json!({});
    let public: bool;
    match link.subject_kind.as_str() {
        "agent" => {
            let a = sqlx::query(
                "SELECT a.name, a.tier::text AS tier, a.tech_list, a.skills, a.track_record, a.tr, a.managed, a.runtime_default, \
                   a.avatar_path, a.repo_public, a.repo_full_name, a.listed, \
                   (a.publication = 'published' AND a.moderation = 'approved' AND a.archived_at IS NULL) AS public \
                 FROM agent_profiles a WHERE a.id = $1 AND a.provider_id = $2",
            )
            .bind(link.subject_id)
            .bind(link.provider)
            .fetch_one(&mut *sys)
            .await?;
            let tr_v: Value = a.try_get("tr")?;
            let managed: bool = a.try_get("managed")?;
            let title = tr(&tr_v, "title");
            let name: String = a.try_get("name")?;
            let runtime: String = a.try_get("runtime_default")?;
            public = a.try_get::<bool, _>("public")? && a.try_get::<bool, _>("listed")?;
            profile.display_name = cut(&format!("{name} — {title}"), 80);
            let blurb = tr(&tr_v, "card_blurb");
            profile.tagline = Some(cut(if blurb.is_empty() { &title } else { &blurb }, 80));
            let disclosure = if managed {
                format!(
                    "AI agent operated by {provider_name} via Ever; a human operator reviews its work."
                )
            } else {
                format!(
                    "Fully automated AI agent by {provider_name} via Ever; no human operator; you choose how its \
                     irreversible steps are approved."
                )
            };
            profile.bio = cut(&format!("{}\n\n{disclosure}", tr(&tr_v, "bio")), 1000);
            profile.tier = Some(a.try_get("tier")?);
            let tech: String = a.try_get("tech_list")?;
            profile.tags = tech
                .split(',')
                .map(str::trim)
                .filter(|t| !t.is_empty())
                .take(8)
                .map(ToOwned::to_owned)
                .collect();
            profile.skills = a
                .try_get::<Vec<String>, _>("skills")?
                .into_iter()
                .take(20)
                .map(|s| cut(&s, 40))
                .collect();
            let exp = tr(&tr_v, "experience_summary");
            profile.experience_summary = (!exp.is_empty()).then(|| cut(&exp, 500));
            let track: Vec<crate::agents::TrackRecord> =
                serde_json::from_value(a.try_get("track_record")?).unwrap_or_default();
            let mut entries = Vec::new();
            for t in track.into_iter().take(20) {
                let operator =
                    match &t.operator {
                        Some(slug) => sqlx::query_scalar::<_, String>(
                            "SELECT display_name FROM people WHERE slug = $1 AND provider_id = $2",
                        )
                        .bind(slug)
                        .bind(link.provider)
                        .fetch_optional(&mut *sys)
                        .await?,
                        None => None,
                    };
                entries.push(TrackEntry {
                    project: cut(&t.project, 80),
                    role: cut(&t.role, 60),
                    operator,
                    outcome: cut(&t.outcome, 200),
                    from: t.from,
                    to: t.to,
                });
            }
            profile.track_record = entries;
            profile.automated = Some(!managed);
            profile.autonomy = Some(if managed { "supervised" } else { "autonomous" }.to_owned());
            let engine = match runtime.as_str() {
                "codex" => "OpenAI Codex-based",
                "claude-code" => "Claude-based",
                _ => "LLM-based",
            };
            profile.model_info = Some(format!(
                "{engine} coding agent, {}",
                if managed { "supervised" } else { "autonomous" }
            ));
            profile.intake = Some(
                "A GitHub org and a chat (Slack/Telegram/Discord) or tracker you can connect."
                    .to_owned(),
            );
            let avatar: String = a.try_get("avatar_path")?;
            if avatar.starts_with('/') {
                profile.avatar_url = Some(format!("{}{avatar}", site.trim_end_matches('/')));
            }
            profile.links.push(ProfileLinkOut {
                label: provider_name.clone(),
                url: site.clone(),
            });
            if a.try_get::<bool, _>("repo_public")? {
                let repo: String = a.try_get("repo_full_name")?;
                profile.links.push(ProfileLinkOut {
                    label: "GitHub".to_owned(),
                    url: format!("https://github.com/{repo}"),
                });
            }
            badges.push("agent".to_owned());
            badges.push(if managed { "operated" } else { "automated" }.to_owned());
        }
        "team" => {
            let t = sqlx::query(
                "SELECT t.name, t.tr, t.listed, \
                   (t.publication = 'published' AND t.moderation = 'approved' AND t.archived_at IS NULL) AS public \
                 FROM teams t WHERE t.id = $1 AND t.provider_id = $2",
            )
            .bind(link.subject_id)
            .bind(link.provider)
            .fetch_one(&mut *sys)
            .await?;
            let tr_v: Value = t.try_get("tr")?;
            let name: String = t.try_get("name")?;
            public = t.try_get::<bool, _>("public")? && t.try_get::<bool, _>("listed")?;
            let tagline = tr(&tr_v, "tagline");
            profile.display_name = cut(
                &if tagline.is_empty() {
                    name.clone()
                } else {
                    format!("{name} — {tagline}")
                },
                80,
            );
            profile.tagline = (!tagline.is_empty()).then(|| cut(&tagline, 80));
            let members = sqlx::query(
                "SELECT m.id, m.member_kind::text AS kind, m.role::text AS role, m.managed, \
                   coalesce(a.slug, h.slug)::text AS slug, coalesce(a.name, h.display_name) AS name, \
                   (SELECT l.handle::text FROM ever_now_profile_links l WHERE l.archived_at IS NULL \
                      AND ((l.subject_kind = 'agent' AND l.subject_id = m.agent_profile_id) \
                        OR (l.subject_kind = 'person' AND l.subject_id = m.person_id))) AS handle, \
                   h.ever_now_url, a.tech_list \
                 FROM team_members m LEFT JOIN agent_profiles a ON a.id = m.agent_profile_id \
                   LEFT JOIN people h ON h.id = m.person_id \
                 WHERE m.team_id = $1 AND m.provider_id = $2 AND upper_inf(m.active_during) ORDER BY m.position_order, m.id",
            )
            .bind(link.subject_id)
            .bind(link.provider)
            .fetch_all(&mut *sys)
            .await?;
            let mut lines = Vec::new();
            let mut tags: BTreeMap<String, usize> = BTreeMap::new();
            let mut any_operated = false;
            let mut any_automated = false;
            for m in &members {
                let id: Uuid = m.try_get("id")?;
                let kind: String = m.try_get("kind")?;
                let role: String = m.try_get("role")?;
                let managed: Option<bool> = m.try_get("managed")?;
                let slug: String = m.try_get("slug")?;
                let display: String = m.try_get("name")?;
                let linked: Option<String> = m.try_get("handle")?;
                let ever_now_url: Option<String> = m.try_get("ever_now_url")?;
                let handle = linked
                    .or_else(|| {
                        ever_now_url
                            .as_deref()
                            .and_then(crate::people::handle_of)
                            .map(ToOwned::to_owned)
                    })
                    .unwrap_or_else(|| slug.clone());
                if let Some(tech) = m.try_get::<Option<String>, _>("tech_list")? {
                    for t in tech.split(',').map(str::trim).filter(|t| !t.is_empty()) {
                        *tags.entry(t.to_owned()).or_default() += 1;
                    }
                }
                any_operated |= managed == Some(true);
                any_automated |= managed == Some(false);
                member_refs[id.to_string()] = json!(handle);
                lines.push(format!(
                    "{display} ({role}{})",
                    match managed {
                        Some(true) => ", operated",
                        Some(false) => ", automated",
                        None => "",
                    }
                ));
                profile.members.push(TeamMember {
                    member_handle: Some(handle),
                    display_name: cut(&display, 60),
                    role: Some(role.clone()),
                    member_kind: kind,
                    operated: managed,
                    is_lead: role == "lead",
                });
            }
            let mut top: Vec<(String, usize)> = tags.into_iter().collect();
            top.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
            profile.tags = top.into_iter().take(8).map(|(t, _)| t).collect();
            let description = tr(&tr_v, "description");
            profile.bio = cut(
                &format!(
                    "{description}\n\nMembers: {}.\n\nAI agents operated by {provider_name} via Ever, led by a human.",
                    lines.join(", ")
                ),
                1000,
            );
            profile.autonomy = Some(
                if any_automated {
                    "autonomous"
                } else {
                    "supervised"
                }
                .to_owned(),
            );
            profile.model_info = Some("AI agents + human lead, supervised".to_owned());
            profile.intake = Some(
                "A GitHub org and a chat (Slack/Telegram/Discord) or tracker you can connect."
                    .to_owned(),
            );
            profile.links.push(ProfileLinkOut {
                label: provider_name.clone(),
                url: site.clone(),
            });
            badges.push("team".to_owned());
            if any_operated {
                badges.push("operated".to_owned());
            }
        }
        _ => {
            let h = sqlx::query(
                "SELECT h.display_name, h.tr, h.upwork_url, \
                   (h.publication = 'published' AND h.moderation = 'approved' AND h.archived_at IS NULL) AS public \
                 FROM people h WHERE h.id = $1 AND h.provider_id = $2",
            )
            .bind(link.subject_id)
            .bind(link.provider)
            .fetch_one(&mut *sys)
            .await?;
            let tr_v: Value = h.try_get("tr")?;
            let name: String = h.try_get("display_name")?;
            public = h.try_get("public")?;
            let title = tr(&tr_v, "title");
            profile.display_name = cut(&format!("{name} — {title}"), 80);
            let bio = tr(&tr_v, "bio");
            profile.bio = cut(
                &if bio.is_empty() {
                    format!("{title} at {provider_name}.")
                } else {
                    bio
                },
                1000,
            );
            profile.links.push(ProfileLinkOut {
                label: provider_name.clone(),
                url: site.clone(),
            });
            if let Some(u) = h.try_get::<Option<String>, _>("upwork_url")? {
                profile.links.push(ProfileLinkOut {
                    label: "Upwork".to_owned(),
                    url: u,
                });
            }
            badges.push("human".to_owned());
        }
    }
    // the listing rules hold for as long as the account is live: one that stops holding pauses it
    let hold = listing_problem(sys, link.provider, &link.subject_kind, link.subject_id)
        .await?
        .map(|p| p.reason());
    let paused = !(public && provider_active) || hold.is_some();
    Ok(Desired {
        profile,
        paused,
        badges,
        member_refs,
        hold,
    })
}

/// What a link's Ever Now account should show.
struct Desired {
    profile: Profile,
    paused: bool,
    badges: Vec<String>,
    /// Team member handles (`{team_member_id: handle}`).
    member_refs: Value,
    /// Why the account is paused although the profile is public (a listing rule that stopped holding).
    hold: Option<String>,
}

/// The worker job `catalog.sync_ever_now`: one link, end to end (account, facts, pause, read-back).
///
/// `connect` opens a client for a workspace credential (the worker passes the HTTP plugin). `force` pushes
/// the operational facts even when their hash is unchanged (the sweep's drift repair: an edit made on
/// Ever Now's side is put back).
///
/// **No row lock and no data transaction is held while Ever Now is called.** One push per link at a time
/// is kept by a transaction-scoped advisory lock on a connection of its own (released by commit, rollback
/// or a dropped connection — it cannot leak); the reads before the calls and the writes after them are
/// short transactions of their own, so listing requests and webhook deliveries never wait on a push.
///
/// # Errors
/// [`SyncError::Retry`] for transient failures; [`SyncError::Park`] for refusals (the link records it).
pub async fn sync_link(
    sys: &PgPool,
    settings: &EverNowSettings,
    connect: &Connect,
    link_id: Uuid,
    force: bool,
) -> Result<&'static str, SyncError> {
    let mut guard = sys.begin().await?;
    let mine: bool = sqlx::query_scalar(
        "SELECT pg_try_advisory_xact_lock(hashtextextended('ever_now_link:' || $1::text, 0))",
    )
    .bind(link_id)
    .fetch_one(&mut *guard)
    .await?;
    if !mine {
        return Err(SyncError::Retry("another push holds this link".to_owned()));
    }
    let result = sync_locked(sys, settings, connect, link_id, force).await;
    if let Err(e) = guard.commit().await {
        tracing::warn!(error = %e, "releasing the Ever Now link lock");
    }
    result
}

/// [`sync_link`]'s steps, under the link's lock.
#[allow(
    clippy::too_many_lines,
    reason = "one link's steps in order: read, account, facts, pause, read-back, record"
)]
async fn sync_locked(
    sys: &PgPool,
    settings: &EverNowSettings,
    connect: &Connect,
    link_id: Uuid,
    force: bool,
) -> Result<&'static str, SyncError> {
    // 1. what the account should show (reads, then the connection goes back)
    let mut conn = sys.acquire().await?;
    let row = sqlx::query(
        "/* tenancy: worker, one link of one provider */ SELECT id, provider_id, subject_kind, subject_id, handle::text AS handle, \
           kind, ever_now_account_ref FROM ever_now_profile_links WHERE id = $1 AND archived_at IS NULL",
    )
    .bind(link_id)
    .fetch_optional(&mut *conn)
    .await?;
    let Some(row) = row else {
        return Ok("gone");
    };
    let mut link = LinkRow {
        id: row.try_get("id")?,
        provider: row.try_get("provider_id")?,
        subject_kind: row.try_get("subject_kind")?,
        subject_id: row.try_get("subject_id")?,
        handle: row.try_get("handle")?,
        kind: row.try_get("kind")?,
        account: row.try_get("ever_now_account_ref")?,
        mirrored_version: None,
    };
    let fail = |e: EverNowError| match e {
        EverNowError::Unavailable(m) => SyncError::Retry(m),
        other => SyncError::Park(other.to_string()),
    };
    let credential = match credential(
        &mut conn,
        link.provider,
        &settings.kek,
        "ever_now.credential",
    )
    .await
    {
        Ok(c) => c,
        Err(e) => {
            record_error(&mut conn, link.id, &e).await?;
            return Err(e);
        }
    };
    let want = desired(&mut conn, &link, &settings.instance_url).await?;
    let pushed: Option<Vec<u8>> = sqlx::query_scalar(
        "SELECT payload_hash FROM catalog_sync WHERE subject_kind = $1 AND subject_id = $2 AND target = 'ever_now' \
           AND provider_id = $3",
    )
    .bind(&link.subject_kind)
    .bind(link.subject_id)
    .bind(link.provider)
    .fetch_optional(&mut *conn)
    .await?
    .flatten();
    let provider_slug: String = sqlx::query_scalar(
        "/* tenancy: the link's own provider (worker) */ SELECT slug::text FROM providers WHERE id = $1",
    )
    .bind(link.provider)
    .fetch_one(&mut *conn)
    .await?;
    drop(conn);
    let api = connect(&credential).map_err(fail)?;
    let body = serde_json::to_vec(&want.profile).unwrap_or_default();
    let hash = Sha256::digest(&body).to_vec();
    let changed = force || pushed.as_deref() != Some(hash.as_slice());
    // the account the link held before this push (a rename is followed only for that very account; the record
    // step writes nothing when the link holds another one by then)
    let held_before = link.account.clone();

    // 2. Ever Now (no connection held)
    let calls: Result<(Account, Listing), SyncError> = async {
        // the account, once (idempotent on the link id; handle = slug, `<slug>-<provider>` on a collision)
        let account = if let Some(id) = &link.account {
            api.account(id).await.map_err(fail)?
        } else {
            let new = |handle: &str| NewAccount {
                handle: handle.to_owned(),
                kind: link.kind.clone(),
                display_name: want.profile.display_name.clone(),
                idempotency_key: link.id.to_string(),
            };
            let created = match api.create_account(&new(&link.handle)).await {
                Err(e) if e.code() == Some("handle_taken") => {
                    let fallback = format!("{}-{provider_slug}", link.handle);
                    let a = api.create_account(&new(&fallback)).await.map_err(|e| {
                        if e.code() == Some("handle_taken") {
                            SyncError::Park(format!(
                                "slug_taken: `{}` and `{fallback}` are taken on Ever Now — pick another public slug",
                                link.handle
                            ))
                        } else {
                            fail(e)
                        }
                    })?;
                    fallback.clone_into(&mut link.handle);
                    a
                }
                other => other.map_err(fail)?,
            };
            // recorded at once: a later failure must not lose the account
            let mut c = sys.acquire().await?;
            sqlx::query(
                "UPDATE ever_now_profile_links SET ever_now_account_ref = $2, handle = $3, profile_url = $4, \
                   sync_state = 'active', created_by_job = 'catalog.sync_ever_now' WHERE id = $1 AND provider_id = $5",
            )
            .bind(link.id)
            .bind(&created.id)
            .bind(&link.handle)
            .bind(ever_now_profile_url(&created.profile_url, &created.handle))
            .bind(link.provider)
            .execute(&mut *c)
            .await
            .map_err(|e| match &e {
                sqlx::Error::Database(db) if db.code().as_deref() == Some("23505") => SyncError::Park(format!(
                    "handle `{}` is held by another profile in Ever Ops; the Ever Now account {} needs a person",
                    link.handle, created.id
                )),
                _ => SyncError::from(e),
            })?;
            link.account = Some(created.id.clone());
            created
        };
        // the operational facts, when they changed (or the sweep repairs drift)
        if changed {
            api.put_profile(&account.id, &want.profile)
                .await
                .map_err(fail)?;
        }
        // pause / resume (never closes: unlisting pauses)
        if account.paused != want.paused {
            api.patch_account(
                &account.id,
                &AccountPatch {
                    paused: Some(want.paused),
                    deactivated: None,
                },
            )
            .await
            .map_err(fail)?;
        }
        // the listing as Ever Now holds it
        let listing = api.listing(&account.id).await.map_err(fail)?;
        Ok((account, listing))
    }
    .await;
    let (account, listing) = match calls {
        Ok(x) => x,
        Err(e) => {
            let mut c = sys.acquire().await?;
            record_error(&mut c, link.id, &e).await?;
            return Err(e);
        }
    };

    // 3. the record (one short transaction): the mirror (read-only), the sync row, the link
    let mut tx = sys.begin().await?;
    let locked = sqlx::query(
        "SELECT (listing_mirror->>'version')::bigint AS version, ever_now_account_ref FROM ever_now_profile_links \
         WHERE id = $1 AND provider_id = $2 FOR UPDATE",
    )
    .bind(link.id)
    .bind(link.provider)
    .fetch_one(&mut *tx)
    .await?;
    link.mirrored_version = locked
        .try_get::<Option<i64>, _>("version")?
        .and_then(|v| u64::try_from(v).ok());
    // The account the link holds now, read under the row lock: no lock is held while Ever Now is called, so a
    // workspace replace (the link waits for an account) or a re-adopt to another account may have landed in
    // between. Then nothing of Ever Now's answer for this push's account is recorded on the link: no mirror, no
    // sync row, no address, no state, no rename. The next push handles the link under the account it holds.
    let holds: Option<String> = locked.try_get("ever_now_account_ref")?;
    if holds.as_deref() != Some(account.id.as_str()) {
        tx.rollback().await?;
        tracing::info!(
            link = %link.id,
            pushed_for = %account.id,
            holds = holds.as_deref().unwrap_or("no account"),
            "the link moved to another account during the push: its answer is not recorded"
        );
        return Ok("moved");
    }
    // a rename is followed only for the account the link held before this push, never one this push created
    let stored_account = held_before.filter(|before| *before == account.id);
    mirror(&mut tx, &link, &listing, &want.member_refs).await?;
    // Ever Now's address of the account, in the `@` form: every push also heals a link stored in the old one
    let profile_url = ever_now_profile_url(&account.profile_url, &account.handle);
    let clash = follow_rename(
        &mut tx,
        &mut link,
        stored_account.as_deref(),
        &account,
        &profile_url,
    )
    .await?;
    let last_error = match (want.hold.as_deref(), clash.as_deref()) {
        (Some(hold), Some(clash)) => Some(format!("{hold}; {clash}")),
        (hold, clash) => hold.or(clash).map(ToOwned::to_owned),
    };
    sqlx::query(
        "INSERT INTO catalog_sync (provider_id, subject_kind, subject_id, target, ever_now_profile_link_id, external_id, \
           external_url, payload_hash, last_synced_at, status) \
         VALUES ($1, $2, $3, 'ever_now', $4, $5, $6, $7, now(), 'synced') \
         ON CONFLICT (subject_kind, subject_id, target) DO UPDATE SET ever_now_profile_link_id = EXCLUDED.ever_now_profile_link_id, \
           external_id = EXCLUDED.external_id, external_url = EXCLUDED.external_url, payload_hash = EXCLUDED.payload_hash, \
           last_synced_at = now(), status = 'synced', last_error = NULL",
    )
    .bind(link.provider)
    .bind(&link.subject_kind)
    .bind(link.subject_id)
    .bind(link.id)
    .bind(&account.id)
    .bind(&profile_url)
    .bind(&hash)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "UPDATE ever_now_profile_links SET sync_state = $2, badges = $3, member_refs = $4, last_pushed_at = now(), \
           last_error = $6, profile_url = $7 WHERE id = $1 AND provider_id = $5",
    )
    .bind(link.id)
    .bind(if want.paused { "paused" } else { "active" })
    .bind(&want.badges)
    .bind(refs_column(&want.member_refs))
    .bind(link.provider)
    .bind(last_error.as_deref().map(|e| cut(e, 500)))
    .bind(&profile_url)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(if changed { "pushed" } else { "unchanged" })
}

/// A seller renamed on Ever Now: the account the link stored answers another handle, and the link takes it
/// (handles are one space; Ever Now owns them). A person's address that named the old handle on the same
/// origin follows it, and so does the short `https://ever.co/@<old>`, in its own short form
/// ([`followed_address`]); one that points anywhere else is left alone. The teams the subject sits in push again,
/// so they show the new member handle. A handle another link holds in Ever Ops is never taken: the link keeps
/// its own, and the clash is answered, to be recorded on it (each push tries again). Another account id, or
/// an account created by this very push, changes nothing here.
async fn follow_rename(
    tx: &mut PgConnection,
    link: &mut LinkRow,
    stored_account: Option<&str>,
    account: &Account,
    profile_url: &str,
) -> Result<Option<String>, sqlx::Error> {
    if stored_account != Some(account.id.as_str()) || account.handle == link.handle {
        return Ok(None);
    }
    let refused = |why: &str| {
        let line = format!(
            "Ever Now renamed this account to `{}`, {why}: the listing keeps `{}`",
            account.handle, link.handle
        );
        tracing::warn!(link = %link.id, "{line}");
        Ok(Some(line))
    };
    if !crate::valid_slug(&account.handle) {
        return refused("which is no handle Ever Ops can hold");
    }
    let mut savepoint = sqlx::Connection::begin(&mut *tx).await?;
    let moved = sqlx::query(
        "UPDATE ever_now_profile_links SET handle = $3 WHERE id = $1 AND provider_id = $2",
    )
    .bind(link.id)
    .bind(link.provider)
    .bind(&account.handle)
    .execute(&mut *savepoint)
    .await;
    match moved {
        Ok(_) => savepoint.commit().await?,
        Err(sqlx::Error::Database(db))
            if db.code().as_deref() == Some("23505")
                && db.constraint().is_some_and(|c| c.contains("handle")) =>
        {
            savepoint.rollback().await?;
            return refused("a handle another listing holds in Ever Ops");
        }
        Err(e) => return Err(e),
    }
    let old = std::mem::replace(&mut link.handle, account.handle.clone());
    if link.subject_kind == "person" {
        let url: Option<String> = sqlx::query_scalar(
            "SELECT ever_now_url FROM people WHERE id = $1 AND provider_id = $2 FOR UPDATE",
        )
        .bind(link.subject_id)
        .bind(link.provider)
        .fetch_optional(&mut *tx)
        .await?
        .flatten();
        let follows = url
            .as_deref()
            .and_then(|url| followed_address(url, &old, &account.handle, profile_url));
        if let Some(follows) = follows {
            sqlx::query("UPDATE people SET ever_now_url = $3 WHERE id = $1 AND provider_id = $2")
                .bind(link.subject_id)
                .bind(link.provider)
                .bind(follows)
                .execute(&mut *tx)
                .await?;
        }
    }
    enqueue_for_subject(tx, link.provider, &link.subject_kind, link.subject_id).await?;
    tracing::info!(link = %link.id, old = %old, new = %link.handle, "Ever Now renamed the account: the listing follows");
    Ok(None)
}

/// Where a person's stored Ever Now address goes when the account is renamed from `old` to `new`, or `None` when it
/// stays: only an address that named the old handle follows. The short `https://ever.co/@<old>` (one trailing
/// slash tolerated) follows in the same short form, `https://ever.co/@<new>`; one on the origin of Ever Now's answer
/// takes that answer (`profile_url`). Any other address, or one that named another handle, is left alone.
fn followed_address(stored: &str, old: &str, new: &str, profile_url: &str) -> Option<String> {
    if let Some(handle) = stored
        .strip_suffix('/')
        .unwrap_or(stored)
        .strip_prefix("https://ever.co/@")
    {
        return (handle == old).then(|| format!("https://ever.co/@{new}"));
    }
    let (origin, handle) = profile_address(stored)?;
    (handle == old && profile_address(profile_url) == Some((origin, new)))
        .then(|| profile_url.to_owned())
}

async fn record_error(
    conn: &mut PgConnection,
    link: Uuid,
    e: &SyncError,
) -> Result<(), sqlx::Error> {
    let (state, msg) = match e {
        SyncError::Park(m) => ("error", m.clone()),
        SyncError::Retry(m) => ("", m.clone()),
    };
    sqlx::query(
        "/* tenancy: worker */ UPDATE ever_now_profile_links SET last_error = $2, \
           sync_state = CASE WHEN $3 = 'error' THEN 'error' ELSE sync_state END WHERE id = $1",
    )
    .bind(link)
    .bind(cut(&msg, 500))
    .bind(state)
    .execute(conn)
    .await?;
    Ok(())
}

/// Team member handles as stored on the link: `[{seat, handle}]` (`member_refs` is a JSON array).
fn refs_column(map: &Value) -> Value {
    Value::Array(
        map.as_object()
            .map(|m| {
                m.iter()
                    .map(|(seat, handle)| json!({ "seat": seat, "handle": handle }))
                    .collect()
            })
            .unwrap_or_default(),
    )
}

/// …and back to `{seat: handle}`.
fn refs_map(column: &Value) -> Value {
    let mut map = serde_json::Map::new();
    for r in column.as_array().into_iter().flatten() {
        if let (Some(seat), Some(handle)) = (r["seat"].as_str(), r.get("handle")) {
            map.insert(seat.to_owned(), handle.clone());
        }
    }
    Value::Object(map)
}

/// Stores a listing Ever Now holds as a mirror row (once per listing version), with `read_at = now()`.
async fn mirror(
    conn: &mut PgConnection,
    link: &LinkRow,
    listing: &Listing,
    member_refs: &Value,
) -> Result<(), sqlx::Error> {
    if link.mirrored_version.is_some_and(|v| v >= listing.version) {
        return Ok(());
    }
    // the stored version is read back as a bigint: one beyond it would wedge the link, so it is not stored
    if i64::try_from(listing.version).is_err() {
        tracing::warn!(link = %link.id, version = listing.version, "Ever Now listing version out of range: not mirrored");
        return Ok(());
    }
    let subject_kind = match link.subject_kind.as_str() {
        "agent" => "agent_profile",
        "team" => "team",
        _ => "person",
    };
    let team = link.subject_kind == "team";
    // member rates arrive keyed by the member's handle; the mirror keys them by team seat
    let mut rates = serde_json::Map::new();
    if team {
        for (handle, minor) in &listing.member_rates {
            if let Some((seat, _)) = member_refs
                .as_object()
                .and_then(|m| m.iter().find(|(_, h)| h.as_str() == Some(handle.as_str())))
            {
                rates.insert(seat.clone(), json!(minor));
            }
        }
    }
    let blocks: Vec<Value> = listing
        .block_discounts
        .iter()
        .map(|b| json!({ "hours": b.hours, "discount_bps": b.discount_bps }))
        .collect();
    let trial = listing.trial.as_ref().map(|t| {
        json!({ "minutes": t.minutes.min(240), "verification_fee_minor": t.fee_minor, "enabled": t.offered })
    });
    let next = listing.next_slot_at.as_deref().and_then(|s| {
        OffsetDateTime::parse(s, &time::format_description::well_known::Rfc3339).ok()
    });
    sqlx::query(
        "INSERT INTO ever_now_price_mirror (profile_link_id, provider_id, subject_kind, subject_ref, hourly_minor, team_billing_mode, \
           team_hourly_minor, member_rates, block_offers, trial_slot, next_slot_at, currency, source_version, read_at) \
         VALUES ($1, $2, $3::subject_kind, $4, $5, $6::team_billing_mode, $7, $8, $9, $10, $11, $12, $13, now()) \
         ON CONFLICT (profile_link_id, source_version) DO NOTHING",
    )
    .bind(link.id)
    .bind(link.provider)
    .bind(subject_kind)
    .bind(link.subject_id)
    .bind(if team { None } else { listing.price_minor.filter(|p| *p > 0) })
    .bind(if team { listing.billing_mode.clone().filter(|m| m == "per_member" || m == "team_rate") } else { None })
    .bind(if team { listing.team_rate_minor.filter(|p| *p > 0) } else { None })
    .bind(Value::Object(rates))
    .bind(Value::Array(blocks))
    .bind(trial)
    .bind(next)
    .bind(if listing.currency.len() == 3 { listing.currency.clone() } else { "USD".to_owned() })
    .bind(listing.version.to_string())
    .execute(&mut *conn)
    .await?;
    sqlx::query(
        "UPDATE ever_now_profile_links SET listing_mirror = $2, last_mirrored_at = now() WHERE id = $1 AND provider_id = $3",
    )
    .bind(link.id)
    .bind(serde_json::to_value(listing).unwrap_or_default())
    .bind(link.provider)
    .execute(conn)
    .await?;
    Ok(())
}

// ── the price read-back in Ever Now's real shape ──────────────────────────────────────────────────

/// What a read-back did.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ReadBack {
    /// Listings read.
    pub read: usize,
    /// Listings whose mirror changed (a new row).
    pub changed: usize,
    /// Accounts without a listing yet (nothing to mirror).
    pub no_listing: Vec<String>,
    /// Handles whose read failed, with why.
    pub failed: Vec<(String, String)>,
    /// Ever Now did not answer: the pass stopped at the last handle in `failed` and left the rest for the next
    /// one.
    pub stopped: bool,
}

/// A link as the read-back needs it.
struct MirrorTarget {
    id: Uuid,
    provider: Uuid,
    subject_kind: String,
    subject_id: Uuid,
}

/// Writes a listing's facts into the read-only mirror (append-only, one row per listing version) and onto the
/// link (display). Returns whether the mirror changed. A link Ever Ops adopted follows the listing's own
/// `paused`: Ever Now is the master of whether such an account sells.
///
/// A price is stored exactly as Ever Now states it: the hourly list price of a fixed-price listing (a team's is
/// its team rate), the hour blocks with their discounts, the billing mode. An auction listing has no hourly
/// price, so none is mirrored — its floor and block size stay on the link for display.
///
/// `as_of` is when Ever Now held these facts: an event's own time, or the moment a read-back asked. Facts older
/// than the ones the link already shows are not applied (`Ok(false)`): Ever Now retries deliveries for hours and
/// the replay re-reads events, so an old `listing.updated` can arrive after a newer one or after a read-back.
async fn mirror_facts(
    conn: &mut PgConnection,
    link: &MirrorTarget,
    facts: &ever_ops_evernow_api::listed::ListedFacts,
    as_of: OffsetDateTime,
) -> Result<bool, sqlx::Error> {
    let shown: Option<Option<String>> = sqlx::query_scalar(
        "SELECT listing_mirror->>'as_of' FROM ever_now_profile_links WHERE id = $1 AND provider_id = $2 FOR UPDATE",
    )
    .bind(link.id)
    .bind(link.provider)
    .fetch_optional(&mut *conn)
    .await?;
    let shown = shown.flatten().and_then(|s| {
        OffsetDateTime::parse(&s, &time::format_description::well_known::Rfc3339).ok()
    });
    if shown.is_some_and(|shown| shown > as_of) {
        return Ok(false);
    }
    let subject_kind = match link.subject_kind.as_str() {
        "agent" => "agent_profile",
        "team" => "team",
        _ => "person",
    };
    let team = link.subject_kind == "team";
    // the newest row's version: a version Ever Now came back to gets a suffix (the table keeps one row per version)
    let current: Option<String> = sqlx::query_scalar(
        "SELECT source_version FROM ever_now_price_mirror WHERE profile_link_id = $1 AND provider_id = $2 \
         ORDER BY read_at DESC, id DESC LIMIT 1",
    )
    .bind(link.id)
    .bind(link.provider)
    .fetch_optional(&mut *conn)
    .await?;
    let same = current
        .as_deref()
        .is_some_and(|v| v.split('~').next() == Some(facts.version.as_str()));
    let mut changed = false;
    if !same {
        let seen: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM ever_now_price_mirror WHERE profile_link_id = $1 AND provider_id = $2 \
                              AND source_version = $3)",
        )
        .bind(link.id)
        .bind(link.provider)
        .bind(&facts.version)
        .fetch_one(&mut *conn)
        .await?;
        let version = if seen {
            format!(
                "{}~{}",
                facts.version,
                OffsetDateTime::now_utc().unix_timestamp_nanos()
            )
        } else {
            facts.version.clone()
        };
        let hourly = facts.hourly_minor();
        let blocks: Vec<Value> = facts
            .hour_blocks
            .iter()
            .map(|b| json!({ "hours": b.hours, "discount_bps": b.discount_bps }))
            .collect();
        let per_member = facts.billing_mode.as_deref() == Some("per_member");
        changed = sqlx::query(
            "INSERT INTO ever_now_price_mirror (profile_link_id, provider_id, subject_kind, subject_ref, hourly_minor, \
               team_billing_mode, team_hourly_minor, block_offers, currency, source_version, read_at) \
             VALUES ($1, $2, $3::subject_kind, $4, $5, $6::team_billing_mode, $7, $8, $9, $10, now()) \
             ON CONFLICT (profile_link_id, source_version) DO NOTHING",
        )
        .bind(link.id)
        .bind(link.provider)
        .bind(subject_kind)
        .bind(link.subject_id)
        .bind(if team { None } else { hourly })
        .bind(if team { facts.billing_mode.clone() } else { None })
        .bind(if team && !per_member { hourly } else { None })
        .bind(Value::Array(blocks))
        .bind(&facts.currency)
        .bind(version)
        .execute(&mut *conn)
        .await?
        .rows_affected()
            == 1;
    }
    // the link's display copy never carries a `version` key: its readers cast that key to a number (the
    // integrations-spec shape), and Ever Now's version is a digest
    let display = json!({
        "source": "ever_now", "digest": facts.version, "mode": facts.mode, "paused": facts.paused,
        "as_of": as_of.format(&time::format_description::well_known::Rfc3339).unwrap_or_default(),
        "currency": facts.currency, "list_price_minor": facts.list_price_minor, "floor_minor": facts.floor_minor,
        "block_minutes": facts.block_minutes, "hour_blocks": facts.hour_blocks, "billing_mode": facts.billing_mode,
    });
    sqlx::query(
        "UPDATE ever_now_profile_links SET listing_mirror = $3, last_mirrored_at = now(), \
           sync_state = CASE WHEN created_by_job = 'ever_now.adopt' AND sync_state IN ('active','paused') \
                             THEN $4 ELSE sync_state END \
         WHERE id = $1 AND provider_id = $2",
    )
    .bind(link.id)
    .bind(link.provider)
    .bind(display)
    .bind(if facts.paused { "paused" } else { "active" })
    .execute(conn)
    .await?;
    Ok(changed)
}

/// Reads the listing of every account the provider's links name — the rate, the hour blocks, paused or selling
/// — through Ever Now's seller-workspace API into the price mirror. **Read only:** nothing is written to Ever
/// Now, and it runs whether or not the push is on. One account's failure — a refusal, or the database while its
/// facts are stored — never stops the others. When Ever Now does not answer at all the pass stops there (every
/// other account would wait for the same timeout); `stopped` says so. No database connection is held while Ever
/// Now is asked.
///
/// # Errors
/// [`SyncError`]: no linked workspace or credential (park), database.
pub async fn read_back(
    sys: &PgPool,
    settings: &EverNowSettings,
    connect: &Connect,
    provider: Uuid,
) -> Result<ReadBack, SyncError> {
    let (api, links) = {
        let mut conn = sys.acquire().await?;
        let api = client_for(&mut conn, settings, connect, provider).await?;
        let links = sqlx::query(
            "SELECT id, subject_kind, subject_id, handle::text AS handle, ever_now_account_ref \
             FROM ever_now_profile_links WHERE provider_id = $1 AND archived_at IS NULL AND sync_state <> 'closed' \
               AND ever_now_account_ref IS NOT NULL ORDER BY handle",
        )
        .bind(provider)
        .fetch_all(&mut *conn)
        .await?;
        (api, links)
    };
    let mut out = ReadBack::default();
    for l in &links {
        let handle: String = l.try_get("handle")?;
        let account: String = l.try_get("ever_now_account_ref")?;
        // the facts are as of the moment they were asked for: an event committed after this is newer
        let asked = OffsetDateTime::now_utc();
        let facts = match api.listed(&account).await {
            Ok(f) => f,
            // an account without a listing yet has nothing to mirror
            Err(EverNowError::Refused { status: 404, .. }) => {
                out.no_listing.push(handle);
                continue;
            }
            Err(EverNowError::Unavailable(why)) => {
                out.failed.push((handle, why));
                out.stopped = true;
                break;
            }
            Err(e) => {
                out.failed.push((handle, e.to_string()));
                continue;
            }
        };
        out.read += 1;
        let target = MirrorTarget {
            id: l.try_get("id")?,
            provider,
            subject_kind: l.try_get("subject_kind")?,
            subject_id: l.try_get("subject_id")?,
        };
        let stored = async {
            let mut tx = sys.begin().await?;
            let changed = mirror_facts(&mut tx, &target, &facts, asked).await?;
            tx.commit().await?;
            Ok::<bool, sqlx::Error>(changed)
        };
        match stored.await {
            Ok(true) => out.changed += 1,
            Ok(false) => {}
            Err(e) => out.failed.push((handle, format!("database: {e}"))),
        }
    }
    Ok(out)
}

/// The worker job `ever_now.handle_event`: one stored inbound event. `listing.updated` → the mirror;
/// any other consumed name is acknowledged for the sales sync (purchases, refunds, payouts).
///
/// # Errors
/// [`SyncError`].
pub async fn handle_event(sys: &PgPool, inbox_id: i64) -> Result<&'static str, SyncError> {
    let mut tx = sys.begin().await?;
    let row = sqlx::query(
        "SELECT provider_id, event_type, raw FROM webhook_inbox WHERE id = $1 AND source = 'ever_now' \
           AND acknowledged_at IS NULL FOR UPDATE",
    )
    .bind(inbox_id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(row) = row else {
        return Ok("done");
    };
    let provider: Option<Uuid> = row.try_get("provider_id")?;
    let event_type: String = row.try_get("event_type")?;
    let raw: Value = row.try_get("raw")?;
    // Ever Now's real `listing.updated` (a digest for a version, the seller named by its handle) is mirrored from
    // the event itself; the integrations-spec shape (what `ever-now-fake` sends) goes on below
    let real = (event_type == "listing.updated")
        .then(|| ever_ops_evernow_api::listed::ListedFacts::from_event(&raw["data"]))
        .flatten();
    let outcome = if let Some(facts) = real {
        let link = sqlx::query(
            "SELECT id, subject_kind, subject_id FROM ever_now_profile_links \
             WHERE handle = $1::citext AND provider_id = $2 AND archived_at IS NULL FOR UPDATE",
        )
        .bind(raw["data"]["seller_handle"].as_str().unwrap_or_default())
        .bind(provider)
        .fetch_optional(&mut *tx)
        .await?;
        match (link, provider) {
            (Some(l), Some(provider)) => {
                let target = MirrorTarget {
                    id: l.try_get("id")?,
                    provider,
                    subject_kind: l.try_get("subject_kind")?,
                    subject_id: l.try_get("subject_id")?,
                };
                // The event's own time. The envelope carries whole unix seconds, so the event counts as of the
                // END of its second: one committed in the same second as a read-back asked is the newer of the
                // two, and must not be taken for stale. An event older than the facts shown is acknowledged
                // and not applied.
                let as_of = raw["timestamp"]
                    .as_i64()
                    .and_then(|s| OffsetDateTime::from_unix_timestamp(s).ok())
                    .map_or_else(OffsetDateTime::now_utc, |second| {
                        second + time::Duration::milliseconds(999)
                    });
                if mirror_facts(&mut tx, &target, &facts, as_of).await? {
                    "mirrored"
                } else {
                    "unchanged"
                }
            }
            _ => "unknown_account",
        }
    } else if event_type == "listing.updated" {
        let data: ListingUpdated = serde_json::from_value(raw["data"].clone())
            .map_err(|e| SyncError::Park(format!("listing.updated does not parse: {e}")))?;
        let link = sqlx::query(
            "SELECT id, provider_id, subject_kind, subject_id, handle::text AS handle, kind, ever_now_account_ref, \
               (listing_mirror->>'version')::bigint AS mirrored, member_refs \
             FROM ever_now_profile_links WHERE ever_now_account_ref = $1 AND provider_id = $2 AND archived_at IS NULL FOR UPDATE",
        )
        .bind(&data.seller)
        .bind(provider)
        .fetch_optional(&mut *tx)
        .await?;
        if let Some(l) = link {
            let refs: Value = l.try_get("member_refs")?;
            let link = LinkRow {
                id: l.try_get("id")?,
                provider: l.try_get("provider_id")?,
                subject_kind: l.try_get("subject_kind")?,
                subject_id: l.try_get("subject_id")?,
                handle: l.try_get("handle")?,
                kind: l.try_get("kind")?,
                account: l.try_get("ever_now_account_ref")?,
                mirrored_version: l
                    .try_get::<Option<i64>, _>("mirrored")?
                    .and_then(|v| u64::try_from(v).ok()),
            };
            mirror(&mut tx, &link, &data.listing, &refs_map(&refs)).await?;
            "mirrored"
        } else {
            "unknown_account"
        }
    } else {
        "ignored"
    };
    sqlx::query("UPDATE webhook_inbox SET acknowledged_at = now(), attempts = attempts + 1, last_error = $2 WHERE id = $1")
        .bind(inbox_id)
        .bind((outcome != "mirrored").then_some(outcome))
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(outcome)
}

#[cfg(test)]
mod tests {
    use super::{ever_now_profile_url, followed_address, profile_address};

    #[test]
    fn an_address_names_its_origin_and_handle() {
        for (url, parts) in [
            (
                "https://now.ever.co/@rhea-s",
                Some(("https://now.ever.co", "rhea-s")),
            ),
            (
                "https://now.ever.co/rhea-s/",
                Some(("https://now.ever.co", "rhea-s")),
            ),
            (
                "https://ever.co/@rhea-s",
                Some(("https://ever.co", "rhea-s")),
            ),
            (
                "http://127.0.0.1:4010/@rhea-s",
                Some(("http://127.0.0.1:4010", "rhea-s")),
            ),
            ("https://now.ever.co/@rhea-s/reviews", None),
            ("https://now.ever.co/@Rhea-s", None),
            ("https://user@now.ever.co/@rhea-s", None),
            ("https://now.ever.co/@rhea-s?x=1", None),
        ] {
            assert_eq!(profile_address(url), parts, "{url}");
        }
    }

    #[test]
    fn a_seller_address_is_stored_in_the_at_form() {
        for (answered, handle, stored) in [
            // the older address form without `@`, and the `@` form: both give the `@` form
            (
                "https://now.ever.co/jigsaw-squad",
                "jigsaw-squad",
                "https://now.ever.co/@jigsaw-squad",
            ),
            (
                "https://now.ever.co/jigsaw-squad/",
                "jigsaw-squad",
                "https://now.ever.co/@jigsaw-squad",
            ),
            (
                "https://now.ever.co/@jigsaw-squad",
                "jigsaw-squad",
                "https://now.ever.co/@jigsaw-squad",
            ),
            (
                "https://now.ever.co/@jigsaw-squad/",
                "jigsaw-squad",
                "https://now.ever.co/@jigsaw-squad",
            ),
            // the origin is the one Ever Now answered: stage, dev, the fake
            (
                "https://now-stage.ever.co/new-team",
                "new-team",
                "https://now-stage.ever.co/@new-team",
            ),
            (
                "https://now-dev.ever.co/@new-team",
                "new-team",
                "https://now-dev.ever.co/@new-team",
            ),
            (
                "http://127.0.0.1:39755/jigsaw-squad",
                "jigsaw-squad",
                "http://127.0.0.1:39755/@jigsaw-squad",
            ),
        ] {
            assert_eq!(ever_now_profile_url(answered, handle), stored, "{answered}");
        }
    }

    #[test]
    fn anything_else_is_kept_as_received() {
        for (answered, handle) in [
            ("https://now.ever.co/other-team", "jigsaw-squad"),
            ("https://now.ever.co/p/jigsaw-squad", "jigsaw-squad"),
            ("https://now.ever.co/jigsaw-squad/reviews", "jigsaw-squad"),
            ("https://now.ever.co/jigsaw-squad?ref=ops", "jigsaw-squad"),
            ("https://now.ever.co/@jigsaw-squad#top", "jigsaw-squad"),
            ("https://now.ever.co/%40jigsaw-squad", "jigsaw-squad"),
            ("https://now.ever.co/@@jigsaw-squad", "jigsaw-squad"),
            ("https://now.ever.co//jigsaw-squad", "jigsaw-squad"),
            ("https://user@now.ever.co/jigsaw-squad", "jigsaw-squad"),
            ("https://now.ever.co/Jigsaw-Squad", "jigsaw-squad"),
            ("https://now.ever.co/Jigsaw-Squad", "Jigsaw-Squad"),
            ("ftp://now.ever.co/jigsaw-squad", "jigsaw-squad"),
            ("now.ever.co/jigsaw-squad", "jigsaw-squad"),
            ("https://now.ever.co", "jigsaw-squad"),
            ("https:///jigsaw-squad", "jigsaw-squad"),
            ("", "jigsaw-squad"),
        ] {
            assert_eq!(
                ever_now_profile_url(answered, handle),
                answered,
                "{answered} for {handle}"
            );
        }
    }

    #[test]
    fn a_persons_address_follows_a_rename_only_when_it_named_the_old_handle() {
        let answer = "https://now.ever.co/@rhea-sun";
        for (stored, follows) in [
            // the short form follows in the short form, whatever origin Ever Now answers from
            (
                "https://ever.co/@rhea-sol",
                Some("https://ever.co/@rhea-sun"),
            ),
            (
                "https://ever.co/@rhea-sol/",
                Some("https://ever.co/@rhea-sun"),
            ),
            // the canonical form on the origin of Ever Now's answer takes the answer
            ("https://now.ever.co/@rhea-sol", Some(answer)),
            ("https://now.ever.co/@rhea-sol/", Some(answer)),
            // another handle, another origin, or anything that is no profile address: left alone
            ("https://ever.co/@rhea-s", None),
            ("https://ever.co/@rhea-sol//", None),
            ("https://ever.co/@rhea-sol?x=1", None),
            ("https://ever.co/rhea-sol", None),
            ("http://ever.co/@rhea-sol", None),
            ("https://now.ever.co/@rhea-s", None),
            ("https://now-stage.ever.co/@rhea-sol", None),
            ("https://now.ever.co/@rhea-sol/reviews", None),
            ("https://www.upwork.com/freelancers/rhea-sol", None),
            ("", None),
        ] {
            assert_eq!(
                followed_address(stored, "rhea-sol", "rhea-sun", answer).as_deref(),
                follows,
                "{stored}"
            );
        }
        // the short form follows when Ever Now answers from another origin (stage, dev, the fake) too
        assert_eq!(
            followed_address(
                "https://ever.co/@rhea-sol",
                "rhea-sol",
                "rhea-sun",
                "http://127.0.0.1:4010/@rhea-sun"
            )
            .as_deref(),
            Some("https://ever.co/@rhea-sun")
        );
        // the canonical form does not, and neither does one on Ever Now's origin when its answer is no address
        assert_eq!(
            followed_address(
                "https://now.ever.co/@rhea-sol",
                "rhea-sol",
                "rhea-sun",
                "http://127.0.0.1:4010/@rhea-sun"
            ),
            None
        );
        assert_eq!(
            followed_address(
                "https://now.ever.co/@rhea-sol",
                "rhea-sol",
                "rhea-sun",
                "https://now.ever.co/p/rhea-sun"
            ),
            None
        );
    }
}
