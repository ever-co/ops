// SPDX-License-Identifier: Apache-2.0
//! The customer's gate: gate mode with its versioned waiver, deploy environments, the standing
//! production-deploy consent, retention and the engagement settings (api-spec §5.2B, §5.2C, §5.2
//! `settings`), and the provider's trusted-kinds proposal (§5A.4 `PUT …/trusted-actions`).
//!
//! The rules live in the database as well (migrations `commercial`, `work_diary`): a mode other
//! than `buyer_approves` needs a current waiver of that mode with the same trusted list (checked at
//! commit), leaving `no_gate` withdraws the standing deploy consents, a consent exists only under
//! `no_gate` for an enabled environment of an engagement with an automated agent, waivers and
//! consents are accepted by an owner and never edited (withdraw-only), trusted kinds are class R / G
//! and never `deploy.*` or `pr.merge`. This module checks the same rules first so a refusal is a
//! precise problem, not a constraint message.
//!
//! Every change publishes the runtime's `config.update` (the vendored `instance-proto` frame) to each
//! live instance of the engagement on the outbox topic `instance:<id>:config`, whose sequence is the
//! frame's `config_version` (api-spec §7). The instance link delivers and signs the frames.

use ever_one_instance_proto::enroll::{DeployConsent as WireConsent, GateSettings as WireGate};
use ever_one_instance_proto::link::ConfigUpdate;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::{PgConnection, Row};
use time::OffsetDateTime;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::{EngagementError, invalid, rev_of};

/// The closed action vocabulary (agent-repo-spec §3.5, the database enum `action_kind`) with each
/// kind's policy class: `A` act, `R` review, `G` gated, `C` client approval every time, `F` forbidden.
pub const ACTION_KINDS: [(&str, char); 37] = [
    ("message.ack", 'A'),
    ("message.progress", 'A'),
    ("message.retract", 'A'),
    ("comment.progress", 'A'),
    ("issue.comment.internal", 'A'),
    ("label.add", 'A'),
    ("branch.push", 'A'),
    ("pr.draft", 'A'),
    ("message.reply", 'R'),
    ("message.post", 'R'),
    ("comment.issue", 'R'),
    ("comment.pr", 'R'),
    ("issue.create", 'R'),
    ("issue.update", 'R'),
    ("issue.transition", 'R'),
    ("issue.assign", 'R'),
    ("issue.close", 'R'),
    ("pr.ready", 'R'),
    ("pr.review", 'R'),
    ("deploy.preview", 'R'),
    ("message.external", 'G'),
    ("email.send", 'G'),
    ("branch.delete", 'G'),
    ("dependency.add", 'G'),
    ("migration.run", 'G'),
    ("spend.external", 'G'),
    ("secret.read", 'G'),
    ("repo.create", 'G'),
    ("webhook.create", 'G'),
    ("pr.merge", 'C'),
    ("deploy.production", 'C'),
    ("branch.push_default", 'F'),
    ("branch.force_push", 'F'),
    ("secret.write", 'F'),
    ("repo.delete", 'F'),
    ("repo.settings", 'F'),
    ("member.invite", 'F'),
];

/// The policy class of a kind of the closed vocabulary (`None` for anything else).
#[must_use]
pub fn action_class(kind: &str) -> Option<char> {
    ACTION_KINDS
        .iter()
        .find(|(k, _)| *k == kind)
        .map(|(_, c)| *c)
}

/// Whether a provider may mark `kind` trusted under `provider_decides`: class R or G, never a deploy
/// or a merge (the database's `trusted_kinds_allowed`).
#[must_use]
pub fn trustable(kind: &str) -> bool {
    matches!(action_class(kind), Some('R' | 'G')) && kind != "deploy.preview"
}

/// How long a customer has to step up (api-spec §1.3: `auth_time` ≤ 15 min).
pub const STEP_UP_WINDOW: time::Duration = time::Duration::minutes(15);

/// An Ever Ops legal text a customer accepts (waivers, the deploy consent).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct LegalText {
    /// `gate_waiver_provider_decides` | `gate_waiver_no_gate` | `deploy_consent`.
    pub kind: String,
    /// The version to send back when accepting (`2026.11`).
    pub version: String,
    /// Where the customer app shows the text.
    pub url: String,
}

/// The current waiver texts, per mode.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct WaiverTexts {
    /// The `provider_decides` waiver.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider_decides: Option<LegalText>,
    /// The `no_gate` waiver.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub no_gate: Option<LegalText>,
}

/// The provider's newest trusted-kinds proposal waiting for the customer (`subject = trusted_actions`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct TrustedProposal {
    /// The approval that carries it.
    pub approval_id: Uuid,
    /// The kinds the provider proposes to decide (class R / G only).
    pub action_kinds: Vec<String>,
    /// Proposed at.
    #[serde(with = "time::serde::rfc3339")]
    #[schema(value_type = String, format = DateTime)]
    pub proposed_at: OffsetDateTime,
    /// The proposal lapses then.
    #[serde(with = "time::serde::rfc3339")]
    #[schema(value_type = String, format = DateTime)]
    pub expires_at: OffsetDateTime,
}

/// The newest published version of a legal text (the newest *published* one is the one to accept,
/// even ahead of its effective date — as the provider agreement).
pub async fn current_text(
    conn: &mut PgConnection,
    kind: &str,
) -> Result<Option<(Uuid, LegalText)>, sqlx::Error> {
    let row: Option<(Uuid, String)> = sqlx::query_as(
        "SELECT id, version FROM legal_versions WHERE kind = $1 AND publication = 'published' \
         ORDER BY effective_at DESC, created_at DESC LIMIT 1",
    )
    .bind(kind)
    .fetch_optional(conn)
    .await?;
    Ok(row.map(|(id, version)| {
        (
            id,
            LegalText {
                url: format!("/legal/{kind}/{version}"),
                kind: kind.to_owned(),
                version,
            },
        )
    }))
}

/// The waiver texts and the consent text shown with the gate settings.
pub(crate) async fn texts(
    conn: &mut PgConnection,
) -> Result<(WaiverTexts, Option<LegalText>), sqlx::Error> {
    let pd = current_text(conn, "gate_waiver_provider_decides").await?;
    let ng = current_text(conn, "gate_waiver_no_gate").await?;
    let dc = current_text(conn, "deploy_consent").await?;
    Ok((
        WaiverTexts {
            provider_decides: pd.map(|t| t.1),
            no_gate: ng.map(|t| t.1),
        },
        dc.map(|t| t.1),
    ))
}

/// The provider's newest live trusted-kinds proposal of an engagement in scope (pending and not
/// lapsed).
pub(crate) async fn pending_proposal(
    conn: &mut PgConnection,
    engagement: Uuid,
) -> Result<Option<TrustedProposal>, sqlx::Error> {
    let row = sqlx::query(
        "SELECT id, proposed_payload, requested_at, expires_at FROM approvals \
         WHERE engagement_id = $1 AND subject = 'trusted_actions' AND state = 'pending' AND expires_at > now() \
           /* tenancy: the engagement just read in scope (RLS on the app pool) */ \
         ORDER BY requested_at DESC LIMIT 1",
    )
    .bind(engagement)
    .fetch_optional(conn)
    .await?;
    row.map(|r| -> Result<TrustedProposal, sqlx::Error> {
        let payload: Value = r.try_get("proposed_payload")?;
        Ok(TrustedProposal {
            approval_id: r.try_get("id")?,
            action_kinds: kinds_of(&payload),
            proposed_at: r.try_get("requested_at")?,
            expires_at: r.try_get("expires_at")?,
        })
    })
    .transpose()
}

/// What a `provider_decides` acceptance would trust now: the provider's newest live proposal, else the
/// list of the newest `provider_decides` waiver the customer accepted (withdrawn or not), else nothing.
/// Only a waiver makes a list trusted — never an approval decided anywhere else.
pub(crate) async fn provider_list(
    conn: &mut PgConnection,
    engagement: Uuid,
) -> Result<(Option<TrustedProposal>, Vec<String>), sqlx::Error> {
    if let Some(p) = pending_proposal(conn, engagement).await? {
        let kinds = p.action_kinds.clone();
        return Ok((Some(p), kinds));
    }
    let last: Option<Vec<String>> = sqlx::query_scalar(
        "SELECT trusted_action_kinds::text[] FROM waiver_acceptances \
         WHERE engagement_id = $1 AND gate_mode = 'provider_decides' \
           /* tenancy: the engagement just read in scope (RLS on the app pool) */ \
         ORDER BY accepted_at DESC, id LIMIT 1",
    )
    .bind(engagement)
    .fetch_optional(conn)
    .await?;
    let mut kinds = last.unwrap_or_default();
    kinds.sort();
    Ok((None, kinds))
}

fn kinds_of(payload: &Value) -> Vec<String> {
    payload["action_kinds"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|k| k.as_str().map(ToOwned::to_owned))
                .collect()
        })
        .unwrap_or_default()
}

/// Approval expiry from `platform_settings` (`approvals.expiry`: 24 h gated actions, 7 days plans),
/// read on the system pool (the settings are not tenant data); the defaults when unset.
pub async fn approval_expiry(sys: &sqlx::PgPool) -> (time::Duration, time::Duration) {
    let v: Option<Value> = sqlx::query_scalar(
        "/* tenancy: platform constants, no tenant */ SELECT value FROM platform_settings WHERE key = 'approvals.expiry'",
    )
    .fetch_optional(sys)
    .await
    .ok()
    .flatten();
    let hours = v
        .as_ref()
        .and_then(|v| v["action_hours"].as_i64())
        .filter(|h| (1..=24 * 14).contains(h))
        .unwrap_or(24);
    let days = v
        .as_ref()
        .and_then(|v| v["plan_days"].as_i64())
        .filter(|d| (1..=60).contains(d))
        .unwrap_or(7);
    (time::Duration::hours(hours), time::Duration::days(days))
}

// ── the customer's writes ────────────────────────────────────────────────────────────────────────

/// The engagement row a customer write works on, locked.
struct Locked {
    provider_id: Uuid,
    state: String,
    gate_mode: String,
    trusted: Vec<String>,
    deploy_envs: Vec<String>,
    retention_days: i32,
    updated_at: OffsetDateTime,
}

async fn lock_for_customer(
    conn: &mut PgConnection,
    org: Uuid,
    id: Uuid,
) -> Result<Locked, EngagementError> {
    let r = sqlx::query(
        "SELECT provider_id, state::text AS state, gate_mode::text AS gate_mode, \
           trusted_action_kinds::text[] AS trusted, deploy_envs, retention_days, updated_at \
         FROM engagements WHERE id = $2 AND org_id = $1 AND org_id = ANY (app_org_ids()) FOR UPDATE",
    )
    .bind(org)
    .bind(id)
    .fetch_optional(&mut *conn)
    .await?
    .ok_or(EngagementError::NotFound)?;
    let l = Locked {
        provider_id: r.try_get("provider_id")?,
        state: r.try_get("state")?,
        gate_mode: r.try_get("gate_mode")?,
        trusted: r.try_get("trusted")?,
        deploy_envs: r.try_get("deploy_envs")?,
        retention_days: r.try_get("retention_days")?,
        updated_at: r.try_get("updated_at")?,
    };
    if l.state == "ended" {
        return Err(EngagementError::InvalidState(
            "the engagement has ended: its gate and retention are fixed".to_owned(),
        ));
    }
    Ok(l)
}

/// `PUT …/gate` — `{gate_mode, waiver_version?}`.
#[derive(Debug, Clone, Deserialize, Serialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ModeChange {
    /// `buyer_approves` | `provider_decides` | `no_gate`.
    pub gate_mode: String,
    /// `provider_decides` / `no_gate`: the current waiver text version the owner read and accepts
    /// (`waiver_texts.<mode>.version`). Absent for `buyer_approves`.
    #[serde(default)]
    pub waiver_version: Option<String>,
    /// `provider_decides`: the trusted list the owner was shown (`provider_trusted_action_kinds`);
    /// when the provider's list changed meanwhile, `409 trusted_list_changed {current}`.
    #[serde(default)]
    pub trusted_action_kinds: Option<Vec<String>>,
}

/// What a gate write changed (for the audit row and the events).
#[derive(Debug, Clone)]
pub struct GateChange {
    /// The engagement's provider.
    pub provider_id: Uuid,
    /// Before (changed fields).
    pub before: Value,
    /// After (changed fields).
    pub after: Value,
    /// Whether anything changed (an identical repeat changes nothing and sends no frame).
    pub changed: bool,
}

const MODES: [&str; 3] = ["buyer_approves", "provider_decides", "no_gate"];

/// Sets the gate mode (an owner in person; `If-Match` = the gate settings' `rev`).
/// `provider_decides` and `no_gate` need a recent sign-in (`stepped_up`) and record the waiver of the
/// current text version — for `provider_decides` with the trusted list the owner was shown (it must
/// still be the provider's list). Back to `buyer_approves` tightens the gate, so it needs neither the
/// step-up nor a current `If-Match`: it withdraws the waiver and — leaving `no_gate` — the standing
/// deploy consents (database trigger).
#[allow(
    clippy::too_many_lines,
    reason = "one transaction of checks and writes, kept in the order the rules read"
)]
pub async fn set_mode(
    conn: &mut PgConnection,
    org: Uuid,
    id: Uuid,
    user: Uuid,
    rev: &str,
    stepped_up: bool,
    req: &ModeChange,
) -> Result<GateChange, EngagementError> {
    if !MODES.contains(&req.gate_mode.as_str()) {
        return Err(invalid(
            "gate_mode",
            "enum_invalid",
            "gate_mode is buyer_approves, provider_decides or no_gate",
        ));
    }
    let l = lock_for_customer(conn, org, id).await?;
    let before = json!({ "gate_mode": l.gate_mode, "trusted_action_kinds": l.trusted });
    if req.gate_mode == "buyer_approves" {
        if req.waiver_version.is_some() || req.trusted_action_kinds.is_some() {
            return Err(invalid(
                "waiver_version",
                "not_allowed",
                "buyer_approves needs no waiver and trusts nothing",
            ));
        }
        let withdrawn = withdraw_waiver(conn, id, user).await?;
        if l.gate_mode == "buyer_approves" && !withdrawn {
            return Ok(GateChange {
                provider_id: l.provider_id,
                after: before.clone(),
                before,
                changed: false,
            });
        }
        sqlx::query(
            "UPDATE engagements SET gate_mode = 'buyer_approves', trusted_action_kinds = '{}' \
             WHERE id = $2 AND org_id = $1",
        )
        .bind(org)
        .bind(id)
        .execute(&mut *conn)
        .await?;
        return Ok(GateChange {
            provider_id: l.provider_id,
            before,
            after: json!({ "gate_mode": "buyer_approves", "trusted_action_kinds": [], "waiver": null }),
            changed: true,
        });
    }
    let current_rev = rev_of(l.updated_at);
    if rev != current_rev {
        return Err(EngagementError::Stale(current_rev));
    }
    if !stepped_up {
        return Err(EngagementError::ReauthRequired);
    }
    let kind = format!("gate_waiver_{}", req.gate_mode);
    let current = current_text(conn, &kind).await?;
    let Some((legal_id, text)) = current else {
        return Err(EngagementError::WaiverRequired(None));
    };
    if req.waiver_version.as_deref() != Some(text.version.as_str()) {
        return Err(EngagementError::WaiverRequired(Some(text.version)));
    }
    // provider_decides: the trusted list the owner saw must still be the provider's list (the newest
    // proposal, else the list of the last provider_decides waiver).
    let (proposal, trusted) = if req.gate_mode == "provider_decides" {
        let (proposal, trusted) = provider_list(conn, id).await?;
        let Some(shown) = &req.trusted_action_kinds else {
            return Err(invalid(
                "trusted_action_kinds",
                "required",
                "send the trusted list you were shown (provider_trusted_action_kinds)",
            ));
        };
        let mut shown = shown.clone();
        shown.sort();
        shown.dedup();
        if shown != trusted {
            return Err(EngagementError::TrustedListChanged(trusted));
        }
        (proposal, trusted)
    } else {
        if req.trusted_action_kinds.is_some() {
            return Err(invalid(
                "trusted_action_kinds",
                "not_allowed",
                "only provider_decides trusts kinds",
            ));
        }
        (None, Vec::new())
    };
    let current_waiver: Option<(Uuid, String, Vec<String>)> = sqlx::query_as(
        "SELECT legal_version_id, gate_mode::text, trusted_action_kinds::text[] FROM waiver_acceptances \
         WHERE engagement_id = $2 AND org_id = $1 AND withdrawn_at IS NULL",
    )
    .bind(org)
    .bind(id)
    .fetch_optional(&mut *conn)
    .await?;
    if let Some((lv, mode, kinds)) = &current_waiver
        && *lv == legal_id
        && *mode == req.gate_mode
        && *kinds == trusted
        && l.gate_mode == req.gate_mode
        && proposal.is_none()
    {
        return Ok(GateChange {
            provider_id: l.provider_id,
            after: before.clone(),
            before,
            changed: false,
        });
    }
    withdraw_waiver(conn, id, user).await?;
    let waiver_id: Uuid = sqlx::query_scalar(
        "INSERT INTO waiver_acceptances (engagement_id, org_id, provider_id, gate_mode, legal_version_id, \
           waiver_text_sha256, trusted_action_kinds, accepted_by) \
         VALUES ($2, $1, $3, $4::gate_mode, $5, \
           sha256(convert_to($6 || ' ' || $7 || ' ' || (SELECT package_ref FROM legal_versions WHERE id = $5), 'UTF8')), \
           $8::action_kind[], $9) \
         RETURNING id",
    )
    .bind(org)
    .bind(id)
    .bind(l.provider_id)
    .bind(&req.gate_mode)
    .bind(legal_id)
    .bind(&kind)
    .bind(&text.version)
    .bind(&trusted)
    .bind(user)
    .fetch_one(&mut *conn)
    .await?;
    sqlx::query(
        "UPDATE engagements SET gate_mode = $3::gate_mode, trusted_action_kinds = $4::action_kind[] \
         WHERE id = $2 AND org_id = $1",
    )
    .bind(org)
    .bind(id)
    .bind(&req.gate_mode)
    .bind(&trusted)
    .execute(&mut *conn)
    .await?;
    if let Some(p) = &proposal {
        // The owner accepted the provider's proposal with this waiver.
        sqlx::query(
            "UPDATE approvals SET state = 'approved', decided_at = now(), decided_by_user_id = $3, \
               final_payload = proposed_payload, decision_note = $4 \
             WHERE id = $2 AND org_id = $1 AND state = 'pending'",
        )
        .bind(org)
        .bind(p.approval_id)
        .bind(user)
        .bind(format!("accepted with waiver {}", text.version))
        .execute(&mut *conn)
        .await?;
    }
    Ok(GateChange {
        provider_id: l.provider_id,
        before,
        after: json!({ "gate_mode": req.gate_mode, "trusted_action_kinds": trusted,
            "waiver": { "id": waiver_id, "version": text.version },
            "accepted_proposal": proposal.map(|p| p.approval_id) }),
        changed: true,
    })
}

/// Withdraws the current waiver; whether one was withdrawn.
async fn withdraw_waiver(
    conn: &mut PgConnection,
    id: Uuid,
    user: Uuid,
) -> Result<bool, EngagementError> {
    let n = sqlx::query(
        "UPDATE waiver_acceptances SET withdrawn_at = greatest(now(), accepted_at), withdrawn_by = $2 \
         WHERE engagement_id = $1 AND withdrawn_at IS NULL \
           /* tenancy: the engagement was locked in the caller's scope (RLS on the app pool) */",
    )
    .bind(id)
    .bind(user)
    .execute(&mut *conn)
    .await?
    .rows_affected();
    Ok(n > 0)
}

/// `PUT …/deploy-envs` — `{envs[]}`.
#[derive(Debug, Clone, Deserialize, Serialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct DeployEnvs {
    /// The environments the agent may deploy to ("agent may deploy to <env>"; default none):
    /// lower-case names, at most 10.
    pub envs: Vec<String>,
}

fn env_name_ok(env: &str) -> bool {
    let b = env.as_bytes();
    !b.is_empty()
        && b.len() <= 32
        && b[0].is_ascii_lowercase()
        && b.iter()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'-' || *c == b'_')
}

/// Sets the deploy environments; a consent for an environment no longer enabled is withdrawn.
pub async fn set_deploy_envs(
    conn: &mut PgConnection,
    org: Uuid,
    id: Uuid,
    user: Uuid,
    stepped_up: bool,
    req: &DeployEnvs,
) -> Result<GateChange, EngagementError> {
    if req.envs.len() > 10 {
        return Err(invalid("envs", "too_long", "at most 10 environments"));
    }
    let mut envs: Vec<String> = Vec::with_capacity(req.envs.len());
    for e in &req.envs {
        if !env_name_ok(e) {
            return Err(invalid(
                "envs",
                "invalid",
                "an environment is a lower-case name (a-z, 0-9, - and _; at most 32 characters)",
            ));
        }
        if envs.contains(e) {
            return Err(invalid(
                "envs",
                "duplicate",
                "an environment is named twice",
            ));
        }
        envs.push(e.clone());
    }
    envs.sort();
    let l = lock_for_customer(conn, org, id).await?;
    let mut before_envs = l.deploy_envs.clone();
    before_envs.sort();
    if before_envs == envs {
        let same = json!({ "deploy_envs": envs });
        return Ok(GateChange {
            provider_id: l.provider_id,
            before: same.clone(),
            after: same,
            changed: false,
        });
    }
    // Enabling an environment needs a recent sign-in; removing one only tightens the gate.
    if !stepped_up && envs.iter().any(|e| !before_envs.contains(e)) {
        return Err(EngagementError::ReauthRequired);
    }
    sqlx::query(
        "UPDATE deploy_consents SET withdrawn_at = greatest(now(), accepted_at), withdrawn_by = $3 \
         WHERE engagement_id = $2 AND org_id = $1 AND withdrawn_at IS NULL AND NOT (env = ANY ($4))",
    )
    .bind(org)
    .bind(id)
    .bind(user)
    .bind(&envs)
    .execute(&mut *conn)
    .await?;
    sqlx::query("UPDATE engagements SET deploy_envs = $3 WHERE id = $2 AND org_id = $1")
        .bind(org)
        .bind(id)
        .bind(&envs)
        .execute(&mut *conn)
        .await?;
    Ok(GateChange {
        provider_id: l.provider_id,
        before: json!({ "deploy_envs": before_envs }),
        after: json!({ "deploy_envs": envs }),
        changed: true,
    })
}

/// `POST …/deploy-consents` — `{env, consent_version}`.
#[derive(Debug, Clone, Deserialize, Serialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ConsentRequest {
    /// An enabled environment (`deploy_envs`).
    pub env: String,
    /// The current deploy-consent text version the owner read and accepts.
    pub consent_version: String,
}

/// Gives the standing production-deploy consent for `env` — only under `no_gate`, only when the
/// engagement has an automated agent, only for an enabled environment. A second identical
/// consent changes nothing; a newer text version replaces the old consent.
pub async fn give_consent(
    conn: &mut PgConnection,
    org: Uuid,
    id: Uuid,
    user: Uuid,
    req: &ConsentRequest,
) -> Result<GateChange, EngagementError> {
    let l = lock_for_customer(conn, org, id).await?;
    if l.gate_mode != "no_gate" {
        return Err(EngagementError::InvalidState(
            "a standing deploy consent exists only under no_gate".to_owned(),
        ));
    }
    let automated: bool = sqlx::query_scalar("SELECT engagement_has_automated_agent($1)")
        .bind(id)
        .fetch_one(&mut *conn)
        .await?;
    if !automated {
        return Err(EngagementError::InvalidState(
            "the engagement has no automated agent: operated agents ask for every deploy"
                .to_owned(),
        ));
    }
    if !l.deploy_envs.contains(&req.env) {
        return Err(EngagementError::DeployNotEnabled);
    }
    let Some((legal_id, text)) = current_text(conn, "deploy_consent").await? else {
        return Err(EngagementError::ConsentRequired(None));
    };
    if req.consent_version != text.version {
        return Err(EngagementError::ConsentRequired(Some(text.version)));
    }
    let existing: Option<(Uuid, Uuid)> = sqlx::query_as(
        "SELECT id, legal_version_id FROM deploy_consents \
         WHERE engagement_id = $2 AND org_id = $1 AND env = $3 AND withdrawn_at IS NULL",
    )
    .bind(org)
    .bind(id)
    .bind(&req.env)
    .fetch_optional(&mut *conn)
    .await?;
    if let Some((cid, lv)) = existing {
        if lv == legal_id {
            let same = json!({ "env": req.env, "consent_id": cid, "version": text.version });
            return Ok(GateChange {
                provider_id: l.provider_id,
                before: same.clone(),
                after: same,
                changed: false,
            });
        }
        sqlx::query(
            "UPDATE deploy_consents SET withdrawn_at = greatest(now(), accepted_at), withdrawn_by = $3 \
             WHERE id = $2 AND org_id = $1",
        )
        .bind(org)
        .bind(cid)
        .bind(user)
        .execute(&mut *conn)
        .await?;
    }
    let cid: Uuid = sqlx::query_scalar(
        "INSERT INTO deploy_consents (engagement_id, org_id, provider_id, env, gate_mode, legal_version_id, \
           consent_text_sha256, accepted_by) \
         VALUES ($2, $1, $3, $4, 'no_gate', $5, sha256(convert_to('deploy_consent ' || $6 || ' ' || (SELECT package_ref FROM legal_versions WHERE id = $5), 'UTF8')), $7) RETURNING id",
    )
    .bind(org)
    .bind(id)
    .bind(l.provider_id)
    .bind(&req.env)
    .bind(legal_id)
    .bind(&text.version)
    .bind(user)
    .fetch_one(&mut *conn)
    .await?;
    // A consent is a gate change for the runtime: the engagement's revision moves with it.
    touch(conn, org, id).await?;
    Ok(GateChange {
        provider_id: l.provider_id,
        before: json!({ "env": req.env, "consent": null }),
        after: json!({ "env": req.env, "consent_id": cid, "version": text.version }),
        changed: true,
    })
}

/// Withdraws the standing consent for `env` (`404` when there is none).
pub async fn withdraw_consent(
    conn: &mut PgConnection,
    org: Uuid,
    id: Uuid,
    user: Uuid,
    env: &str,
) -> Result<GateChange, EngagementError> {
    let l = lock_for_customer(conn, org, id).await?;
    let cid: Option<Uuid> = sqlx::query_scalar(
        "UPDATE deploy_consents SET withdrawn_at = greatest(now(), accepted_at), withdrawn_by = $4 \
         WHERE engagement_id = $2 AND org_id = $1 AND env = $3 AND withdrawn_at IS NULL RETURNING id",
    )
    .bind(org)
    .bind(id)
    .bind(env)
    .bind(user)
    .fetch_optional(&mut *conn)
    .await?;
    let Some(cid) = cid else {
        // Idempotent: a consent for this environment that is already withdrawn answers like the first
        // withdrawal (nothing changes); an environment that never had one is `404`.
        let had: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM deploy_consents WHERE engagement_id = $2 AND org_id = $1 AND env = $3)",
        )
        .bind(org)
        .bind(id)
        .bind(env)
        .fetch_one(&mut *conn)
        .await?;
        if !had {
            return Err(EngagementError::NotFound);
        }
        let same = json!({ "env": env, "consent": null });
        return Ok(GateChange {
            provider_id: l.provider_id,
            before: same.clone(),
            after: same,
            changed: false,
        });
    };
    touch(conn, org, id).await?;
    Ok(GateChange {
        provider_id: l.provider_id,
        before: json!({ "env": env, "consent_id": cid }),
        after: json!({ "env": env, "consent": null }),
        changed: true,
    })
}

async fn touch(conn: &mut PgConnection, org: Uuid, id: Uuid) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE engagements SET updated_at = now() WHERE id = $2 AND org_id = $1")
        .bind(org)
        .bind(id)
        .execute(conn)
        .await?;
    Ok(())
}

/// The engagement's retention (api-spec §5.2C).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct Retention {
    /// Days the verified workspace export is kept after offboarding (7–180, default 30).
    pub retention_days: i32,
    /// Set once the engagement ended: `ended_at + retention_days` (Ever One wipes 7 days after).
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(with = "time::serde::rfc3339::option")]
    #[schema(value_type = Option<String>, format = DateTime)]
    pub retention_until: Option<OffsetDateTime>,
}

/// `PUT …/retention` — `{retention_days}`.
#[derive(Debug, Clone, Deserialize, Serialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct RetentionChange {
    /// 7–180.
    pub retention_days: i32,
}

/// The retention of an engagement one side sees.
pub async fn retention(
    conn: &mut PgConnection,
    side: crate::Side,
    id: Uuid,
) -> Result<Retention, EngagementError> {
    let (scope, key) = side.filter("e");
    let row: Option<(i32, Option<OffsetDateTime>)> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "/* tenancy: {{scope}} is the side's tenant filter */ \
         SELECT e.retention_days, e.retention_until FROM engagements e WHERE {scope} AND e.id = $2"
    )))
    .bind(key)
    .bind(id)
    .fetch_optional(conn)
    .await?;
    let (retention_days, retention_until) = row.ok_or(EngagementError::NotFound)?;
    Ok(Retention {
        retention_days,
        retention_until,
    })
}

/// Sets the retention (7–180 days); refused once the engagement ended (the export's retention
/// was handed to Ever One at offboarding).
pub async fn set_retention(
    conn: &mut PgConnection,
    org: Uuid,
    id: Uuid,
    req: &RetentionChange,
) -> Result<GateChange, EngagementError> {
    if !(7..=180).contains(&req.retention_days) {
        return Err(invalid(
            "retention_days",
            "out_of_range",
            "retention is 7–180 days",
        ));
    }
    let l = lock_for_customer(conn, org, id).await?;
    let before = json!({ "retention_days": l.retention_days });
    let after = json!({ "retention_days": req.retention_days });
    if l.retention_days == req.retention_days {
        return Ok(GateChange {
            provider_id: l.provider_id,
            before,
            after,
            changed: false,
        });
    }
    sqlx::query("UPDATE engagements SET retention_days = $3 WHERE id = $2 AND org_id = $1")
        .bind(org)
        .bind(id)
        .bind(req.retention_days)
        .execute(&mut *conn)
        .await?;
    Ok(GateChange {
        provider_id: l.provider_id,
        before,
        after,
        changed: true,
    })
}

/// The engagement settings (data-model §4.3).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct EngagementSettings {
    /// Members (not only owners) may decide buyer approvals — never `deploy.production` or `pr.merge`.
    pub members_can_approve: bool,
    /// Hours-balance notification thresholds (percent used).
    pub notify_thresholds_pct: Vec<i32>,
    /// "Agent may merge" (read-only here; each merge is still approved by the client).
    pub merge_enabled: bool,
}

/// `PATCH …/settings` — `{members_can_approve?, notify_thresholds_pct[]?}`.
#[derive(Debug, Clone, Deserialize, Serialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct SettingsPatch {
    /// Members may decide buyer approvals.
    #[serde(default)]
    pub members_can_approve: Option<bool>,
    /// 1–5 thresholds, each 1–100 (percent of the hours balance used).
    #[serde(default)]
    pub notify_thresholds_pct: Option<Vec<i32>>,
}

/// The settings of an engagement one side sees.
pub async fn settings(
    conn: &mut PgConnection,
    side: crate::Side,
    id: Uuid,
) -> Result<EngagementSettings, EngagementError> {
    let (scope, key) = side.filter("e");
    let row: Option<(bool, Vec<i32>, bool)> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "/* tenancy: {{scope}} is the side's tenant filter */ \
         SELECT e.members_can_approve, e.notify_thresholds_pct, e.merge_enabled FROM engagements e \
         WHERE {scope} AND e.id = $2"
    )))
    .bind(key)
    .bind(id)
    .fetch_optional(conn)
    .await?;
    let (members_can_approve, notify_thresholds_pct, merge_enabled) =
        row.ok_or(EngagementError::NotFound)?;
    Ok(EngagementSettings {
        members_can_approve,
        notify_thresholds_pct,
        merge_enabled,
    })
}

/// Patches the settings (an owner).
pub async fn patch_settings(
    conn: &mut PgConnection,
    org: Uuid,
    id: Uuid,
    stepped_up: bool,
    p: &SettingsPatch,
) -> Result<GateChange, EngagementError> {
    let mut thresholds = p.notify_thresholds_pct.clone();
    if let Some(t) = thresholds.as_mut() {
        if t.is_empty() || t.len() > 5 || t.iter().any(|v| !(1..=100).contains(v)) {
            return Err(invalid(
                "notify_thresholds_pct",
                "out_of_range",
                "1–5 thresholds, each 1–100",
            ));
        }
        t.sort_unstable();
        t.dedup();
    }
    let l = lock_for_customer(conn, org, id).await?;
    let (mca, nt, _) = {
        let s = settings(conn, crate::Side::Customer(org), id).await?;
        (
            s.members_can_approve,
            s.notify_thresholds_pct,
            s.merge_enabled,
        )
    };
    let before = json!({ "members_can_approve": mca, "notify_thresholds_pct": nt });
    let new_mca = p.members_can_approve.unwrap_or(mca);
    let new_nt = thresholds.unwrap_or_else(|| nt.clone());
    let after = json!({ "members_can_approve": new_mca, "notify_thresholds_pct": new_nt });
    // Letting members decide widens who approves: a recent sign-in, as for the gate itself.
    if new_mca && !mca && !stepped_up {
        return Err(EngagementError::ReauthRequired);
    }
    if new_mca == mca && new_nt == nt {
        return Ok(GateChange {
            provider_id: l.provider_id,
            before,
            after,
            changed: false,
        });
    }
    sqlx::query(
        "UPDATE engagements SET members_can_approve = $3, notify_thresholds_pct = $4 \
         WHERE id = $2 AND org_id = $1",
    )
    .bind(org)
    .bind(id)
    .bind(new_mca)
    .bind(&new_nt)
    .execute(&mut *conn)
    .await?;
    Ok(GateChange {
        provider_id: l.provider_id,
        before,
        after,
        changed: true,
    })
}

// ── the provider's proposal ──────────────────────────────────────────────────────────────────────

/// `PUT …/trusted-actions` — `{action_kinds[]}`.
#[derive(Debug, Clone, Deserialize, Serialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct TrustedActions {
    /// The agent-repo §3.5 kinds the provider proposes to decide under `provider_decides`: class R / G
    /// only — never `deploy.*`, `pr.merge` or a forbidden kind.
    pub action_kinds: Vec<String>,
}

/// `202` of a proposal.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct ProposalAnswer {
    /// The approval the customer decides (`subject = trusted_actions`).
    pub approval_id: Uuid,
    /// `pending`.
    pub state: String,
    /// The kinds proposed (sorted, unique).
    pub action_kinds: Vec<String>,
    /// The proposal lapses then.
    #[serde(with = "time::serde::rfc3339")]
    #[schema(value_type = String, format = DateTime)]
    pub expires_at: OffsetDateTime,
}

/// The customer org of an engagement of `provider` (`404` for any other engagement).
pub async fn org_for_provider(
    conn: &mut PgConnection,
    provider: Uuid,
    id: Uuid,
) -> Result<Uuid, EngagementError> {
    sqlx::query_scalar(
        "SELECT org_id FROM engagements WHERE id = $2 AND provider_id = $1 AND provider_id = ANY (app_provider_ids())",
    )
    .bind(provider)
    .bind(id)
    .fetch_optional(conn)
    .await?
    .ok_or(EngagementError::NotFound)
}

/// Trusted-kinds proposals a provider may send per engagement per day (an inbox, not a stream).
pub const PROPOSALS_PER_DAY: i64 = 10;

/// The provider proposes the kinds it trusts. Nothing changes for the runtime until the customer
/// accepts a waiver listing them (`PUT …/gate` with `provider_decides`); an older pending proposal is
/// superseded. Returns the answer and the engagement's org (for the events).
pub async fn propose_trusted(
    conn: &mut PgConnection,
    provider: Uuid,
    id: Uuid,
    req: &TrustedActions,
    lifetime: time::Duration,
) -> Result<(ProposalAnswer, Uuid), EngagementError> {
    let mut kinds: Vec<String> = Vec::with_capacity(req.action_kinds.len());
    for k in &req.action_kinds {
        if action_class(k).is_none() {
            return Err(invalid(
                "action_kinds",
                "enum_invalid",
                "an action kind of the agent-repo §3.5 vocabulary",
            ));
        }
        if !trustable(k) {
            return Err(invalid(
                "action_kinds",
                "not_trustable",
                "only review (R) and gated (G) kinds may be trusted — never a deploy, a merge or a forbidden kind",
            ));
        }
        if !kinds.contains(k) {
            kinds.push(k.clone());
        }
    }
    kinds.sort();
    let row: Option<(Uuid, String)> = sqlx::query_as(
        "SELECT org_id, state::text FROM engagements \
         WHERE id = $2 AND provider_id = $1 AND provider_id = ANY (app_provider_ids()) FOR UPDATE",
    )
    .bind(provider)
    .bind(id)
    .fetch_optional(&mut *conn)
    .await?;
    let (org, state) = row.ok_or(EngagementError::NotFound)?;
    if state == "ended" {
        return Err(EngagementError::InvalidState(
            "the engagement has ended".to_owned(),
        ));
    }
    // The same list again changes nothing (no new approval, no new revision for the customer).
    if let Some(p) = pending_proposal(conn, id).await?
        && p.action_kinds == kinds
    {
        return Ok((
            ProposalAnswer {
                approval_id: p.approval_id,
                state: "pending".to_owned(),
                action_kinds: kinds,
                expires_at: p.expires_at,
            },
            org,
        ));
    }
    let today: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM approvals WHERE engagement_id = $2 AND provider_id = $1 \
           AND subject = 'trusted_actions' AND requested_at > now() - interval '1 day'",
    )
    .bind(provider)
    .bind(id)
    .fetch_one(&mut *conn)
    .await?;
    if today >= PROPOSALS_PER_DAY {
        return Err(EngagementError::RateLimited);
    }
    sqlx::query(
        "UPDATE approvals SET state = 'superseded', decided_at = now() \
         WHERE engagement_id = $2 AND provider_id = $1 AND subject = 'trusted_actions' AND state = 'pending'",
    )
    .bind(provider)
    .bind(id)
    .execute(&mut *conn)
    .await?;
    let (approval_id, expires_at): (Uuid, OffsetDateTime) = sqlx::query_as(
        "INSERT INTO approvals (engagement_id, org_id, provider_id, subject, proposed_payload, approver_kind, expires_at) \
         VALUES ($2, $3, $1, 'trusted_actions', $4, 'buyer', now() + $5) RETURNING id, expires_at",
    )
    .bind(provider)
    .bind(id)
    .bind(org)
    .bind(json!({ "action_kinds": kinds }))
    .bind(lifetime)
    .fetch_one(&mut *conn)
    .await?;
    // The customer's gate view changed: its revision moves (a concurrent `PUT …/gate` is `409 stale`).
    sqlx::query("UPDATE engagements SET updated_at = now() WHERE id = $2 AND provider_id = $1")
        .bind(provider)
        .bind(id)
        .execute(&mut *conn)
        .await?;
    Ok((
        ProposalAnswer {
            approval_id,
            state: "pending".to_owned(),
            action_kinds: kinds,
            expires_at,
        },
        org,
    ))
}

// ── the runtime's config ─────────────────────────────────────────────────────────────────────────

/// One `config.update` queued for an instance.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ConfigSent {
    /// The instance.
    pub instance_id: Uuid,
    /// Its new `config_version` (the sequence of `instance:<id>:config`).
    pub config_version: i64,
}

/// Builds the runtime's gate config for one instance from the engagement's `engagement_gate_config`
/// row (the same names the runtime receives): an operated instance never carries the standing
/// deploy consent — its deploys are approved one by one.
fn wire_config(managed: bool, row: &sqlx::postgres::PgRow) -> Result<ConfigUpdate, sqlx::Error> {
    let gate_mode: String = row.try_get("gate_mode")?;
    let trusted: Vec<String> = row.try_get("trusted")?;
    let deploy_envs: Vec<String> = row.try_get("deploy_envs")?;
    let waiver_ref: Option<Uuid> = row.try_get("waiver_ref")?;
    let production: bool = row.try_get("production_deploy_approved")?;
    let consents: Vec<(String, Uuid)> = {
        let envs: Vec<String> = row.try_get("consent_envs")?;
        let ids: Vec<Uuid> = row.try_get("consent_ids")?;
        envs.into_iter().zip(ids).collect()
    };
    let retention: i32 = row.try_get("retention_days")?;
    Ok(ConfigUpdate {
        config_version: 0,
        egress_allow: json!({}),
        budget_overrides: json!({}),
        allowed_models: None,
        toolchains: json!({}),
        managed,
        gate_mode,
        gate: WireGate {
            trusted_action_kinds: trusted,
            production_deploy_approved: production && !managed,
            deploy_envs,
            deploy_consents: if managed {
                Vec::new()
            } else {
                consents
                    .into_iter()
                    .map(|(env, id)| WireConsent {
                        env,
                        consent_ref: id.to_string(),
                    })
                    .collect()
            },
            waiver_ref: waiver_ref.map(|w| w.to_string()).unwrap_or_default(),
        },
        retention_days: u16::try_from(retention.clamp(7, 180)).unwrap_or(30),
        signature: None,
    })
}

/// Queues the runtime's `config.update` for every live instance of the engagement (api-spec §7):
/// the gate mode, the trusted kinds, the deploy environments and consents, the waiver and the
/// retention, applied at the next task boundary. Unsigned here: the link signs at delivery.
pub async fn publish_runtime_config(
    conn: &mut PgConnection,
    engagement: Uuid,
) -> Result<Vec<ConfigSent>, sqlx::Error> {
    let gate = sqlx::query(
        "SELECT g.gate_mode::text AS gate_mode, g.trusted_action_kinds::text[] AS trusted, g.deploy_envs, \
           g.waiver_ref, g.production_deploy_approved, g.retention_days, \
           ARRAY(SELECT d.env FROM deploy_consents d WHERE d.engagement_id = g.engagement_id AND d.withdrawn_at IS NULL \
                   AND g.gate_mode = 'no_gate' AND d.env = ANY (g.deploy_envs) ORDER BY d.env) AS consent_envs, \
           ARRAY(SELECT d.id FROM deploy_consents d WHERE d.engagement_id = g.engagement_id AND d.withdrawn_at IS NULL \
                   AND g.gate_mode = 'no_gate' AND d.env = ANY (g.deploy_envs) ORDER BY d.env) AS consent_ids \
         FROM engagement_gate_config g WHERE g.engagement_id = $1 \
           /* tenancy: the engagement was just written in the caller's scope (RLS on the app pool) */",
    )
    .bind(engagement)
    .fetch_optional(&mut *conn)
    .await?;
    let Some(gate) = gate else {
        return Ok(Vec::new());
    };
    // Versions follow the engagement's row lock: every writer of `instance:<id>:config` holds it, so
    // the frames are queued in the order the changes commit.
    sqlx::query(
        "SELECT 1 FROM engagements WHERE id = $1 \
           /* tenancy: the engagement was just written in the caller's scope (RLS on the app pool) */ FOR UPDATE",
    )
    .bind(engagement)
    .execute(&mut *conn)
    .await?;
    let instances: Vec<(Uuid, bool)> = sqlx::query_as(
        "SELECT id, managed FROM agent_instances WHERE engagement_id = $1 AND archived_at IS NULL \
           AND state NOT IN ('destroyed','failed') \
           /* tenancy: the engagement was just written in the caller's scope (RLS on the app pool) */ ORDER BY id",
    )
    .bind(engagement)
    .fetch_all(&mut *conn)
    .await?;
    let mut sent = Vec::with_capacity(instances.len());
    for (instance_id, managed) in instances {
        let mut cfg = wire_config(managed, &gate)?;
        let version = ever_ops_db::events::emit_versioned(
            conn,
            &format!("instance:{instance_id}:config"),
            "config.update",
            |seq| {
                cfg.config_version = u64::try_from(seq).unwrap_or_default();
                serde_json::to_value(&cfg).unwrap_or(Value::Null)
            },
        )
        .await?;
        sent.push(ConfigSent {
            instance_id,
            config_version: version,
        });
    }
    Ok(sent)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_vocabulary_and_the_trust_rule() {
        assert_eq!(ACTION_KINDS.len(), 37, "agent-repo §3.5 has 37 kinds");
        assert!(trustable("branch.delete") && trustable("pr.ready"));
        for k in [
            "deploy.preview",
            "deploy.production",
            "pr.merge",
            "repo.delete",
            "message.ack",
        ] {
            assert!(!trustable(k), "{k} is never trusted");
        }
        assert!(!trustable("rm.rf"));
        assert!(env_name_ok("production") && env_name_ok("eu-staging_2"));
        assert!(!env_name_ok("") && !env_name_ok("Prod") && !env_name_ok("1st"));
    }
}
