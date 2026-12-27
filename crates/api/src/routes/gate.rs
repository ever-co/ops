// SPDX-License-Identifier: Apache-2.0
//! The customer's gate and retention (api-spec §5.2B, §5.2C, §5.2 `settings`) and the provider's
//! trusted-kinds proposal (§5A.4 `PUT …/trusted-actions`).
//!
//! Gate mode, waivers, deploy environments, deploy consents and retention are **an owner's, in
//! person, stepped up** (`auth_time` ≤ 15 min → else `403 reauth_required`); keys are refused
//! (`key_not_allowed`), other roles `403`. Every change writes the audit row (customer and provider
//! see it), the outbox events (`org:<org>`, `provider:<provider>`, the realtime topic
//! `engagement:<id>:gate`) and queues the runtime's `config.update` for every live instance — all in
//! the request's transaction. The database re-checks every rule (waiver at commit, consents, trusted
//! kinds).

use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use ever_ops_db::events::{ActorKind, Audit, WebhookOwner};
use ever_ops_domain_engagements::gate::{
    self, ConsentRequest, DeployEnvs, EngagementSettings, GateChange, ModeChange, ProposalAnswer,
    Retention, RetentionChange, SettingsPatch, TrustedActions,
};
use ever_ops_domain_engagements::{GateSettings, Side};
use serde_json::json;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;

use crate::ApiState;
use crate::caller::{ClientCaller, ProviderCaller};
use crate::idempotency::{self, Claim, IdempotencyKey};
use crate::problem::Problem;
use crate::revision::IfMatch;
use crate::routes::Body;
use crate::routes::engagements::commit_refusal;

/// Who changed the gate, for the audit row.
struct Actor<'a> {
    kind: ActorKind,
    id: String,
    scope: Option<&'a str>,
    request_id: Option<&'a str>,
}

/// The audit row, the events and the runtime's `config.update` of one gate change.
#[allow(clippy::too_many_arguments)]
async fn record(
    tx: &mut sqlx::PgConnection,
    actor: &Actor<'_>,
    org: Uuid,
    engagement: Uuid,
    action: &str,
    realtime: &str,
    change: &GateChange,
    runtime: bool,
) -> Result<(), Problem> {
    let sent = if runtime {
        gate::publish_runtime_config(tx, engagement).await?
    } else {
        Vec::new()
    };
    let mut after = change.after.clone();
    if let Some(obj) = after.as_object_mut() {
        obj.insert("engagement_id".to_owned(), json!(engagement));
        if runtime {
            obj.insert("config_updates".to_owned(), json!(sent));
        }
    }
    ever_ops_db::events::audit(
        tx,
        &Audit {
            org_id: Some(org),
            provider_id: Some(change.provider_id),
            actor_kind: actor.kind,
            actor_id: actor.id.clone(),
            scope: actor.scope,
            action,
            target_kind: "engagement",
            target_id: engagement.to_string(),
            before: Some(change.before.clone()),
            after: Some(after.clone()),
            request_id: actor.request_id,
        },
    )
    .await?;
    ever_ops_db::events::emit(tx, &format!("org:{org}"), action, &after).await?;
    ever_ops_db::events::emit(
        tx,
        &format!("provider:{}", change.provider_id),
        action,
        &after,
    )
    .await?;
    ever_ops_db::events::emit(
        tx,
        &format!("engagement:{engagement}:gate"),
        realtime,
        &after,
    )
    .await?;
    Ok(())
}

fn customer(caller: &ClientCaller) -> Actor<'_> {
    Actor {
        kind: ActorKind::User,
        id: caller.principal_id(),
        scope: None,
        request_id: caller.request_id.as_deref(),
    }
}

// ── gate mode and waivers ────────────────────────────────────────────────────────────────────────

/// Chooses the gate mode (owner, session; 🔁; `If-Match` = the gate's `rev` — not needed to go back to
/// `buyer_approves`, which only tightens and needs no step-up either):
/// `provider_decides` and `no_gate` record the waiver of the current text version
/// (`waiver_version`, else `409 waiver_required {current_version}`) with the trusted list shown
/// (`provider_trusted_action_kinds`); `buyer_approves` withdraws the waiver and — leaving `no_gate` —
/// every standing deploy consent. Operated agents keep their operator gate in every mode.
#[utoipa::path(put, path = "/v1/client/engagements/{id}/gate", tag = "client", security(("session" = [])),
    params(("id" = Uuid, Path), ("If-Match" = String, Header, description = "the gate settings' `rev`"),
           ("Idempotency-Key" = String, Header, description = "16–64 url-safe characters")),
    request_body = ModeChange,
    responses((status = 200, body = GateSettings), (status = 401, body = Problem), (status = 403, body = Problem),
              (status = 404, body = Problem), (status = 409, body = Problem), (status = 422, body = Problem),
              (status = 428, body = Problem)))]
pub(crate) async fn put_gate(
    State(state): State<ApiState>,
    caller: ClientCaller,
    Path(id): Path<Uuid>,
    if_match: IfMatch,
    key: IdempotencyKey,
    Body(body): Body<ModeChange>,
) -> Result<Response, Problem> {
    let mut tx = ever_ops_db::tenant_tx(&state.inner.app, &caller.scope).await?;
    let org = ever_ops_domain_engagements::org_of(&mut tx, id).await?;
    let user = caller.require_owner(org)?.user_id;
    let principal = caller.principal_id();
    let op = format!("PUT /v1/client/engagements/{id}/gate");
    if let Claim::Replay(res) = idempotency::claim(&mut tx, &principal, &key, &op, &body).await? {
        return Ok(res);
    }
    let change = gate::set_mode(
        &mut tx,
        org,
        id,
        user,
        &if_match.0,
        caller.stepped_up(),
        &body,
    )
    .await?;
    if change.changed {
        record(
            &mut tx,
            &customer(&caller),
            org,
            id,
            "engagement.gate_mode_changed",
            "gate.mode_changed",
            &change,
            true,
        )
        .await?;
        ever_ops_db::events::webhook(
            &mut tx,
            WebhookOwner::Org(org),
            Some(change.provider_id),
            "engagement.gate_mode_changed",
            &json!({ "engagement_id": id, "gate_mode": change.after["gate_mode"],
                "trusted_action_kinds": change.after["trusted_action_kinds"] }),
        )
        .await?;
        if body.gate_mode != "buyer_approves" {
            let mut accepted = change.after.clone();
            if let Some(obj) = accepted.as_object_mut() {
                obj.insert("engagement_id".to_owned(), json!(id));
            }
            ever_ops_db::events::emit(
                &mut tx,
                &format!("engagement:{id}:gate"),
                "gate.waiver_accepted",
                &accepted,
            )
            .await?;
        }
    }
    let settings =
        ever_ops_domain_engagements::gate(&mut tx, Some(Side::Customer(org)), id).await?;
    idempotency::store(&mut tx, &principal, &key, StatusCode::OK, &settings).await?;
    tx.commit().await.map_err(commit_refusal)?;
    Ok((StatusCode::OK, Json(settings)).into_response())
}

/// Sets the environments the agent may deploy to (owner, session; default none). Enabling an
/// environment needs a recent sign-in (`403 reauth_required`); removing one does not, and withdraws its
/// standing consent.
#[utoipa::path(put, path = "/v1/client/engagements/{id}/deploy-envs", tag = "client", security(("session" = [])),
    params(("id" = Uuid, Path)), request_body = DeployEnvs,
    responses((status = 200, body = GateSettings), (status = 401, body = Problem), (status = 403, body = Problem),
              (status = 404, body = Problem), (status = 409, body = Problem), (status = 422, body = Problem)))]
pub(crate) async fn put_deploy_envs(
    State(state): State<ApiState>,
    caller: ClientCaller,
    Path(id): Path<Uuid>,
    Body(body): Body<DeployEnvs>,
) -> Result<Json<GateSettings>, Problem> {
    let mut tx = ever_ops_db::tenant_tx(&state.inner.app, &caller.scope).await?;
    let org = ever_ops_domain_engagements::org_of(&mut tx, id).await?;
    let user = caller.require_owner(org)?.user_id;
    let change = gate::set_deploy_envs(&mut tx, org, id, user, caller.stepped_up(), &body).await?;
    if change.changed {
        record(
            &mut tx,
            &customer(&caller),
            org,
            id,
            "engagement.deploy_envs_changed",
            "gate.deploy_envs_changed",
            &change,
            true,
        )
        .await?;
    }
    let settings =
        ever_ops_domain_engagements::gate(&mut tx, Some(Side::Customer(org)), id).await?;
    tx.commit().await.map_err(commit_refusal)?;
    Ok(Json(settings))
}

/// Gives the standing production-deploy consent for one environment (owner, session, stepped up;
/// 🔁) — only under `no_gate`, only when the engagement has an automated agent, only for an enabled
/// environment; a separate opt-in, never implied by the waiver. `201` when recorded, `200` when
/// the same consent was already current.
#[utoipa::path(post, path = "/v1/client/engagements/{id}/deploy-consents", tag = "client", security(("session" = [])),
    params(("id" = Uuid, Path), ("Idempotency-Key" = String, Header, description = "16–64 url-safe characters")),
    request_body = ConsentRequest,
    responses((status = 201, body = GateSettings), (status = 200, body = GateSettings), (status = 401, body = Problem),
              (status = 403, body = Problem), (status = 404, body = Problem), (status = 409, body = Problem),
              (status = 422, body = Problem)))]
pub(crate) async fn post_deploy_consent(
    State(state): State<ApiState>,
    caller: ClientCaller,
    Path(id): Path<Uuid>,
    key: IdempotencyKey,
    Body(body): Body<ConsentRequest>,
) -> Result<Response, Problem> {
    let mut tx = ever_ops_db::tenant_tx(&state.inner.app, &caller.scope).await?;
    let org = ever_ops_domain_engagements::org_of(&mut tx, id).await?;
    let user = caller.require_owner_stepped_up(org)?.user_id;
    let principal = caller.principal_id();
    let op = format!("POST /v1/client/engagements/{id}/deploy-consents");
    if let Claim::Replay(res) = idempotency::claim(&mut tx, &principal, &key, &op, &body).await? {
        return Ok(res);
    }
    let change = gate::give_consent(&mut tx, org, id, user, &body).await?;
    if change.changed {
        record(
            &mut tx,
            &customer(&caller),
            org,
            id,
            "engagement.deploy_consent_given",
            "gate.deploy_consent_changed",
            &change,
            true,
        )
        .await?;
    }
    let status = if change.changed {
        StatusCode::CREATED
    } else {
        StatusCode::OK
    };
    let settings =
        ever_ops_domain_engagements::gate(&mut tx, Some(Side::Customer(org)), id).await?;
    idempotency::store(&mut tx, &principal, &key, status, &settings).await?;
    tx.commit().await.map_err(commit_refusal)?;
    Ok((status, Json(settings)).into_response())
}

/// Withdraws the standing deploy consent for an environment (owner, session; no step-up — it only
/// tightens the gate). Idempotent: an already withdrawn consent answers `204` again; an environment that
/// never had one `404`.
#[utoipa::path(delete, path = "/v1/client/engagements/{id}/deploy-consents/{env}", tag = "client",
    security(("session" = [])), params(("id" = Uuid, Path), ("env" = String, Path)),
    responses((status = 204), (status = 401, body = Problem), (status = 403, body = Problem),
              (status = 404, body = Problem), (status = 409, body = Problem)))]
pub(crate) async fn delete_deploy_consent(
    State(state): State<ApiState>,
    caller: ClientCaller,
    Path((id, env)): Path<(Uuid, String)>,
) -> Result<StatusCode, Problem> {
    let mut tx = ever_ops_db::tenant_tx(&state.inner.app, &caller.scope).await?;
    let org = ever_ops_domain_engagements::org_of(&mut tx, id).await?;
    let user = caller.require_owner(org)?.user_id;
    let change = gate::withdraw_consent(&mut tx, org, id, user, &env).await?;
    if change.changed {
        record(
            &mut tx,
            &customer(&caller),
            org,
            id,
            "engagement.deploy_consent_withdrawn",
            "gate.deploy_consent_changed",
            &change,
            true,
        )
        .await?;
    }
    tx.commit().await.map_err(commit_refusal)?;
    Ok(StatusCode::NO_CONTENT)
}

// ── retention and settings ───────────────────────────────────────────────────────────────────────

/// The engagement's retention (any member; key: `engagements:read`).
#[utoipa::path(get, path = "/v1/client/engagements/{id}/retention", tag = "client",
    security(("session" = []), ("customer_key" = [])), params(("id" = Uuid, Path)),
    responses((status = 200, body = Retention), (status = 401, body = Problem), (status = 403, body = Problem),
              (status = 404, body = Problem)))]
pub(crate) async fn get_retention(
    State(state): State<ApiState>,
    caller: ClientCaller,
    Path(id): Path<Uuid>,
) -> Result<Json<Retention>, Problem> {
    caller.require_key_scope("engagements:read")?;
    let mut tx = ever_ops_db::tenant_tx(&state.inner.app, &caller.scope).await?;
    let org = ever_ops_domain_engagements::org_of(&mut tx, id).await?;
    if caller.role_in(org).is_none() {
        return Err(Problem::not_found());
    }
    let r = gate::retention(&mut tx, Side::Customer(org), id).await?;
    tx.commit().await?;
    Ok(Json(r))
}

/// Sets the retention: 7–180 days, default 30 (owner, session, stepped up). The value travels to
/// the runtime (`config.update`) and, at offboarding, to Ever One's export.
#[utoipa::path(put, path = "/v1/client/engagements/{id}/retention", tag = "client", security(("session" = [])),
    params(("id" = Uuid, Path)), request_body = RetentionChange,
    responses((status = 200, body = Retention), (status = 401, body = Problem), (status = 403, body = Problem),
              (status = 404, body = Problem), (status = 409, body = Problem), (status = 422, body = Problem)))]
pub(crate) async fn put_retention(
    State(state): State<ApiState>,
    caller: ClientCaller,
    Path(id): Path<Uuid>,
    Body(body): Body<RetentionChange>,
) -> Result<Json<Retention>, Problem> {
    let mut tx = ever_ops_db::tenant_tx(&state.inner.app, &caller.scope).await?;
    let org = ever_ops_domain_engagements::org_of(&mut tx, id).await?;
    caller.require_owner_stepped_up(org)?;
    let change = gate::set_retention(&mut tx, org, id, &body).await?;
    if change.changed {
        record(
            &mut tx,
            &customer(&caller),
            org,
            id,
            "engagement.retention_changed",
            "retention.changed",
            &change,
            true,
        )
        .await?;
    }
    let r = gate::retention(&mut tx, Side::Customer(org), id).await?;
    tx.commit().await.map_err(commit_refusal)?;
    Ok(Json(r))
}

/// The engagement settings (any member; key: `engagements:read`).
#[utoipa::path(get, path = "/v1/client/engagements/{id}/settings", tag = "client",
    security(("session" = []), ("customer_key" = [])), params(("id" = Uuid, Path)),
    responses((status = 200, body = EngagementSettings), (status = 401, body = Problem), (status = 403, body = Problem),
              (status = 404, body = Problem)))]
pub(crate) async fn get_settings(
    State(state): State<ApiState>,
    caller: ClientCaller,
    Path(id): Path<Uuid>,
) -> Result<Json<EngagementSettings>, Problem> {
    caller.require_key_scope("engagements:read")?;
    let mut tx = ever_ops_db::tenant_tx(&state.inner.app, &caller.scope).await?;
    let org = ever_ops_domain_engagements::org_of(&mut tx, id).await?;
    if caller.role_in(org).is_none() {
        return Err(Problem::not_found());
    }
    let s = gate::settings(&mut tx, Side::Customer(org), id).await?;
    tx.commit().await?;
    Ok(Json(s))
}

/// Changes the engagement settings (owner): whether members may decide buyer approvals (never a
/// production deploy or a merge; turning it on needs a recent sign-in) and the hours-balance
/// notification thresholds.
#[utoipa::path(patch, path = "/v1/client/engagements/{id}/settings", tag = "client", security(("session" = [])),
    params(("id" = Uuid, Path)), request_body = SettingsPatch,
    responses((status = 200, body = EngagementSettings), (status = 401, body = Problem), (status = 403, body = Problem),
              (status = 404, body = Problem), (status = 409, body = Problem), (status = 422, body = Problem)))]
pub(crate) async fn patch_settings(
    State(state): State<ApiState>,
    caller: ClientCaller,
    Path(id): Path<Uuid>,
    Body(body): Body<SettingsPatch>,
) -> Result<Json<EngagementSettings>, Problem> {
    let mut tx = ever_ops_db::tenant_tx(&state.inner.app, &caller.scope).await?;
    let org = ever_ops_domain_engagements::org_of(&mut tx, id).await?;
    caller.require_owner(org)?;
    let change = gate::patch_settings(&mut tx, org, id, caller.stepped_up(), &body).await?;
    if change.changed {
        record(
            &mut tx,
            &customer(&caller),
            org,
            id,
            "engagement.settings_changed",
            "settings.changed",
            &change,
            false,
        )
        .await?;
    }
    let s = gate::settings(&mut tx, Side::Customer(org), id).await?;
    tx.commit().await.map_err(commit_refusal)?;
    Ok(Json(s))
}

// ── the provider's proposal ──────────────────────────────────────────────────────────────────────

/// Proposes the kinds the provider decides under `provider_decides` (owner / admin in person with a
/// factor presented in the last 5 minutes; `provider.engagements.write`): class R / G only — never
/// `deploy.*`, `pr.merge` or a forbidden kind (`422`). The customer must accept a waiver listing them
/// (`PUT …/gate`) before they apply: `202` with the pending approval (`subject = trusted_actions`).
#[utoipa::path(put, path = "/v1/provider/{provider}/engagements/{id}/trusted-actions", tag = "provider",
    security(("session" = [])), params(("provider" = String, Path), ("id" = Uuid, Path)),
    request_body = TrustedActions,
    responses((status = 202, body = ProposalAnswer), (status = 403, body = Problem), (status = 404, body = Problem),
              (status = 409, body = Problem), (status = 422, body = Problem), (status = 429, body = Problem)))]
pub(crate) async fn put_trusted_actions(
    State(state): State<ApiState>,
    caller: ProviderCaller,
    Path((_p, id)): Path<(String, Uuid)>,
    Body(body): Body<TrustedActions>,
) -> Result<Response, Problem> {
    caller.require("provider.engagements.write")?;
    caller.require_writable()?;
    let (_, plan_lifetime) = gate::approval_expiry(&state.inner.sys).await;
    let mut tx = ever_ops_db::tenant_tx(&state.inner.app, &caller.scope).await?;
    // Another provider's engagement answers 404 before anything about the caller's factor.
    gate::org_for_provider(&mut tx, caller.provider_id, id).await?;
    caller.require_fresh_factor()?;
    let (answer, org) =
        gate::propose_trusted(&mut tx, caller.provider_id, id, &body, plan_lifetime).await?;
    let change = GateChange {
        provider_id: caller.provider_id,
        before: json!({}),
        after: json!({ "approval_id": answer.approval_id, "action_kinds": answer.action_kinds,
            "expires_at": answer.expires_at.to_string() }),
        changed: true,
    };
    record(
        &mut tx,
        &Actor {
            kind: ActorKind::ProviderMember,
            id: caller.principal_id(),
            scope: Some("provider.engagements.write"),
            request_id: caller.request_id.as_deref(),
        },
        org,
        id,
        "engagement.trusted_actions_proposed",
        "gate.trusted_actions_proposed",
        &change,
        false,
    )
    .await?;
    // The customer's approvals inbox (subject = trusted_actions).
    ever_ops_db::events::emit(
        &mut tx,
        &format!("org:{org}:approvals"),
        "approval.created",
        &json!({ "id": answer.approval_id, "subject": "trusted_actions", "engagement_id": id }),
    )
    .await?;
    ever_ops_db::events::webhook(
        &mut tx,
        WebhookOwner::Org(org),
        Some(caller.provider_id),
        "approval.requested",
        &json!({ "approval_id": answer.approval_id, "engagement_id": id, "subject": "trusted_actions",
            "action_kinds": answer.action_kinds }),
    )
    .await?;
    tx.commit().await.map_err(commit_refusal)?;
    Ok((StatusCode::ACCEPTED, Json(answer)).into_response())
}

/// The operations of this module.
pub(crate) fn routes() -> OpenApiRouter<ApiState> {
    OpenApiRouter::new()
        .routes(routes!(super::engagements::client_gate, put_gate))
        .routes(routes!(put_deploy_envs))
        .routes(routes!(post_deploy_consent))
        .routes(routes!(delete_deploy_consent))
        .routes(routes!(get_retention, put_retention))
        .routes(routes!(get_settings, patch_settings))
        .routes(routes!(put_trusted_actions))
}
