//! The fake Inference control API v1: policies, registrations, usage (injected), statements and kill
//! switches, in memory.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration as StdDuration;

use axum::Router;
use axum::body::Bytes;
use axum::extract::{Path, Query, State as AxState};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post, put};
use ever_one_platform_api::ids::{mint, request_hash, valid_id, valid_slug};
use ever_one_platform_api::inference::{
    ActivityBatch, BudgetOverride, CaptureCreated, CaptureRequest, InferenceClientPolicy,
    InferenceClientPolicyView, InferenceGroupPolicy, InferenceGroupPolicyView, InferenceHealth,
    InferenceTenantPolicy, InferenceTenantPolicyView, InstanceRegistration, KillCreated,
    KillRequest, ModelProviderHealth, RegistrationResult, StatementLine, UsageHourlyPage,
    UsageHourlyRow, UsageRow, UsageStatement,
};
use ever_one_platform_api::problem::Code;
use ever_one_platform_api::provisioner::Event;
use ever_one_platform_api::server::{Caller, IdempotencyKey, json, parse_body};
use ever_one_platform_api::{CallerIdentity, Problem};
use rust_decimal::Decimal;
use serde::Deserialize;
use serde_json::{Value, json};
use time::OffsetDateTime;

use crate::prov::page;
use crate::{Fake, Outcome, Shared, emit, idempotent, wait_for_events};

type Layer<T> = (T, u64, OffsetDateTime);

/// Everything the fake Inference API holds.
#[derive(Debug, Default)]
pub(crate) struct State {
    tenants: BTreeMap<(String, String), Layer<InferenceTenantPolicy>>,
    clients: BTreeMap<(String, String, String), Layer<InferenceClientPolicy>>,
    groups: BTreeMap<(String, String, String), Layer<InferenceGroupPolicy>>,
    instances: BTreeMap<String, (String, InstanceRegistration)>,
    kills: BTreeMap<String, (String, KillRequest, bool)>,
    usage: Vec<(String, UsageHourlyRow)>,
    events: Vec<(String, Event)>,
    idem: BTreeMap<(String, String), (String, u16, Value)>,
}

/// Every Inference control API v1 route.
pub(crate) fn router(fake: Fake) -> Router {
    Router::new()
        .route(
            "/control/v1/openapi.json",
            get(|| async {
                json(
                    StatusCode::OK,
                    &ever_one_platform_api::openapi::inference_control_v1(),
                )
            }),
        )
        .route(
            "/control/v1/tenants/{tenant_id}/policy",
            get(get_tenant).put(put_tenant),
        )
        .route(
            "/control/v1/tenants/{tenant_id}/clients/{client_id}/policy",
            get(get_client).put(put_client),
        )
        .route(
            "/control/v1/tenants/{tenant_id}/groups/{group_id}/policy",
            get(get_group).put(put_group),
        )
        .route("/control/v1/tenants/{tenant_id}/statements", get(statement))
        .route(
            "/control/v1/instances/{instance_id}",
            put(register).delete(deregister),
        )
        .route(
            "/control/v1/instances/{instance_id}/budget-override",
            post(budget_override),
        )
        .route("/control/v1/instances/{instance_id}/capture", post(capture))
        .route("/control/v1/activity", post(activity))
        .route("/control/v1/kill", post(kill))
        .route("/control/v1/kill/{kill_id}", delete(lift))
        .route("/control/v1/usage", get(usage))
        .route("/control/v1/usage/hourly", get(usage_hourly))
        .route("/control/v1/health", get(health))
        .route("/control/v1/events", get(events))
        .with_state(fake)
}

fn registered(fake: &Shared, caller: &CallerIdentity) -> Result<(), Problem> {
    if fake.config.inference_callers.contains(&caller.caller) {
        Ok(())
    } else {
        Err(Problem::forbidden(format!(
            "caller `{}` is not registered with the inference gateway",
            caller.caller
        )))
    }
}

fn value<T: serde::Serialize>(body: &T) -> Result<Value, Problem> {
    serde_json::to_value(body).map_err(|_| Problem::internal())
}

fn no_tenant(tenant: &str) -> Problem {
    Problem::not_found(format!("no inference tenant `{tenant}` for this caller"))
}

fn now() -> OffsetDateTime {
    OffsetDateTime::now_utc()
}

fn write(
    fake: &Shared,
    caller: &str,
    key: &str,
    method: &str,
    path: &str,
    body: &[u8],
    op: impl FnOnce(&mut State) -> Outcome,
) -> Response {
    let hash = request_hash(method, path, body);
    let mut guard = fake.inference();
    let state = &mut *guard;
    let mut idem = std::mem::take(&mut state.idem);
    let response = idempotent(&mut idem, caller, key, &hash, || op(state));
    state.idem = idem;
    response
}

fn non_negative(name: &str, value: Option<Decimal>) -> Result<(), Problem> {
    if value.is_some_and(|v| v.is_sign_negative()) {
        return Err(Problem::invalid(format!("{name} cannot be negative")));
    }
    Ok(())
}

fn version_check(have: u64, wanted: Option<u64>) -> Result<(), Problem> {
    match wanted {
        Some(w) if w != have => Err(Problem::new(
            Code::Conflict,
            format!("the policy is at version {have}, not {w}"),
        )
        .reason("version_mismatch")),
        _ => Ok(()),
    }
}

impl State {
    fn has_tenant(&self, caller: &str, tenant: &str) -> bool {
        self.tenants
            .contains_key(&(caller.to_owned(), tenant.to_owned()))
    }
}

fn inference_event(kind: &str, tenant: &str, data: Value) -> Event {
    Event {
        id: mint("evt"),
        kind: kind.to_owned(),
        at: now(),
        machine_id: None,
        instance_id: data
            .get("instance_id")
            .and_then(Value::as_str)
            .map(str::to_owned),
        tenant_id: tenant.to_owned(),
        client_id: None,
        target_id: None,
        pjob_id: None,
        batch_id: None,
        labels: BTreeMap::new(),
        data,
    }
}

// ── policies ───────────────────────────────────────────────────────────────────────────────

async fn get_tenant(
    AxState(fake): AxState<Fake>,
    Caller(c): Caller,
    Path(tenant): Path<String>,
) -> Result<Response, Problem> {
    registered(&fake, &c)?;
    let state = fake.inference();
    let (mut policy, version, updated_at) = state
        .tenants
        .get(&(c.caller.clone(), tenant.clone()))
        .cloned()
        .ok_or_else(|| no_tenant(&tenant))?;
    policy.version = Some(version);
    Ok(json(
        StatusCode::OK,
        &InferenceTenantPolicyView {
            tenant_id: tenant,
            policy,
            version,
            updated_at,
        },
    ))
}

async fn put_tenant(
    AxState(fake): AxState<Fake>,
    Caller(c): Caller,
    IdempotencyKey(key): IdempotencyKey,
    Path(tenant): Path<String>,
    body: Bytes,
) -> Response {
    if let Err(p) = registered(&fake, &c) {
        return p.into_response();
    }
    let path = format!("/control/v1/tenants/{tenant}/policy");
    write(&fake, &c.caller, &key, "PUT", &path, &body, |state| {
        if !valid_id(&tenant) {
            return Err(Problem::invalid(
                "tenant_id must match [A-Za-z0-9._-]{1,64}",
            ));
        }
        let mut policy: InferenceTenantPolicy = parse_body(&body)?;
        non_negative(
            "max_list_price_usd_per_mtok",
            policy.max_list_price_usd_per_mtok,
        )?;
        non_negative("daily_cap_usd", policy.daily_cap_usd)?;
        non_negative("monthly_cap_usd", policy.monthly_cap_usd)?;
        if policy.max_concurrent_requests == Some(0) {
            return Err(Problem::invalid(
                "max_concurrent_requests must be at least 1",
            ));
        }
        let slot = (c.caller.clone(), tenant.clone());
        let have = state.tenants.get(&slot).map_or(0, |(_, v, _)| *v);
        version_check(have, policy.version)?;
        policy.version = None;
        let entry = (policy, have + 1, now());
        state.tenants.insert(slot, entry.clone());
        let (mut policy, version, updated_at) = entry;
        policy.version = Some(version);
        Ok((
            StatusCode::OK,
            value(&InferenceTenantPolicyView {
                tenant_id: tenant.clone(),
                policy,
                version,
                updated_at,
            })?,
        ))
    })
}

async fn get_client(
    AxState(fake): AxState<Fake>,
    Caller(c): Caller,
    Path((tenant, client)): Path<(String, String)>,
) -> Result<Response, Problem> {
    registered(&fake, &c)?;
    let state = fake.inference();
    if !state.has_tenant(&c.caller, &tenant) {
        return Err(no_tenant(&tenant));
    }
    let (mut policy, version, updated_at) = state
        .clients
        .get(&(c.caller.clone(), tenant.clone(), client.clone()))
        .cloned()
        .ok_or_else(|| Problem::not_found(format!("no inference policy for client `{client}`")))?;
    policy.version = Some(version);
    Ok(json(
        StatusCode::OK,
        &InferenceClientPolicyView {
            tenant_id: tenant,
            client_id: client,
            policy,
            version,
            updated_at,
        },
    ))
}

async fn put_client(
    AxState(fake): AxState<Fake>,
    Caller(c): Caller,
    IdempotencyKey(key): IdempotencyKey,
    Path((tenant, client)): Path<(String, String)>,
    body: Bytes,
) -> Response {
    if let Err(p) = registered(&fake, &c) {
        return p.into_response();
    }
    let path = format!("/control/v1/tenants/{tenant}/clients/{client}/policy");
    write(&fake, &c.caller, &key, "PUT", &path, &body, |state| {
        if !valid_id(&tenant) || !valid_id(&client) {
            return Err(Problem::invalid(
                "tenant_id and client_id must match [A-Za-z0-9._-]{1,64}",
            ));
        }
        let mut policy: InferenceClientPolicy = parse_body(&body)?;
        if let Some(bad) = policy
            .allowed_regions
            .iter()
            .flatten()
            .find(|r| !valid_slug(r))
        {
            return Err(Problem::invalid(format!(
                "allowed_regions: `{bad}` is not a region"
            )));
        }
        non_negative("monthly_cap_usd", policy.monthly_cap_usd)?;
        if !state.has_tenant(&c.caller, &tenant) {
            return Err(no_tenant(&tenant));
        }
        let slot = (c.caller.clone(), tenant.clone(), client.clone());
        let have = state.clients.get(&slot).map_or(0, |(_, v, _)| *v);
        version_check(have, policy.version)?;
        policy.version = None;
        let entry = (policy, have + 1, now());
        state.clients.insert(slot, entry.clone());
        let (mut policy, version, updated_at) = entry;
        policy.version = Some(version);
        Ok((
            StatusCode::OK,
            value(&InferenceClientPolicyView {
                tenant_id: tenant.clone(),
                client_id: client.clone(),
                policy,
                version,
                updated_at,
            })?,
        ))
    })
}

async fn get_group(
    AxState(fake): AxState<Fake>,
    Caller(c): Caller,
    Path((tenant, group)): Path<(String, String)>,
) -> Result<Response, Problem> {
    registered(&fake, &c)?;
    let state = fake.inference();
    if !state.has_tenant(&c.caller, &tenant) {
        return Err(no_tenant(&tenant));
    }
    let (mut policy, version, updated_at) = state
        .groups
        .get(&(c.caller.clone(), tenant.clone(), group.clone()))
        .cloned()
        .ok_or_else(|| Problem::not_found(format!("no inference policy for group `{group}`")))?;
    policy.version = Some(version);
    Ok(json(
        StatusCode::OK,
        &InferenceGroupPolicyView {
            tenant_id: tenant,
            group_id: group,
            policy,
            version,
            updated_at,
        },
    ))
}

async fn put_group(
    AxState(fake): AxState<Fake>,
    Caller(c): Caller,
    IdempotencyKey(key): IdempotencyKey,
    Path((tenant, group)): Path<(String, String)>,
    body: Bytes,
) -> Response {
    if let Err(p) = registered(&fake, &c) {
        return p.into_response();
    }
    let path = format!("/control/v1/tenants/{tenant}/groups/{group}/policy");
    write(&fake, &c.caller, &key, "PUT", &path, &body, |state| {
        if !valid_id(&tenant) || !valid_id(&group) {
            return Err(Problem::invalid(
                "tenant_id and group_id must match [A-Za-z0-9._-]{1,64}",
            ));
        }
        let mut policy: InferenceGroupPolicy = parse_body(&body)?;
        non_negative("monthly_cap_usd", policy.monthly_cap_usd)?;
        if !state.has_tenant(&c.caller, &tenant) {
            return Err(no_tenant(&tenant));
        }
        let slot = (c.caller.clone(), tenant.clone(), group.clone());
        let have = state.groups.get(&slot).map_or(0, |(_, v, _)| *v);
        version_check(have, policy.version)?;
        policy.version = None;
        let entry = (policy, have + 1, now());
        state.groups.insert(slot, entry.clone());
        let (mut policy, version, updated_at) = entry;
        policy.version = Some(version);
        Ok((
            StatusCode::OK,
            value(&InferenceGroupPolicyView {
                tenant_id: tenant.clone(),
                group_id: group.clone(),
                policy,
                version,
                updated_at,
            })?,
        ))
    })
}

// ── instances ──────────────────────────────────────────────────────────────────────────────

const RUNTIMES: [&str; 5] = ["claude-code", "codex", "openclaw", "openhands", "ever-zero"];

async fn register(
    AxState(fake): AxState<Fake>,
    Caller(c): Caller,
    IdempotencyKey(key): IdempotencyKey,
    Path(instance): Path<String>,
    body: Bytes,
) -> Response {
    if let Err(p) = registered(&fake, &c) {
        return p.into_response();
    }
    let path = format!("/control/v1/instances/{instance}");
    write(&fake, &c.caller, &key, "PUT", &path, &body, |state| {
        let registration: InstanceRegistration = parse_body(&body)?;
        if !valid_id(&instance) {
            return Err(Problem::invalid(
                "instance_id must match [A-Za-z0-9._-]{1,64}",
            ));
        }
        if !RUNTIMES.contains(&registration.runtime.as_str()) {
            return Err(Problem::invalid(
                "runtime is claude-code, codex, openclaw, openhands or ever-zero",
            ));
        }
        if registration.labels.len() > 16 {
            return Err(Problem::invalid("at most 16 labels"));
        }
        if registration.models.is_empty() {
            return Err(Problem::new(
                Code::ClassUnusable,
                "the release names no task class",
            ));
        }
        if let Some((owner, _)) = state.instances.get(&instance)
            && *owner != c.caller
        {
            return Err(Problem::new(
                Code::Conflict,
                "the instance is registered by another caller",
            ));
        }
        let version = state
            .tenants
            .get(&(c.caller.clone(), registration.tenant_id.clone()))
            .map(|(_, v, _)| *v)
            .ok_or_else(|| no_tenant(&registration.tenant_id))?;
        state
            .instances
            .insert(instance.clone(), (c.caller.clone(), registration));
        Ok((
            StatusCode::OK,
            value(&RegistrationResult {
                token_kv_path: format!("kv-instances/{instance}/llm"),
                policy_version: version,
            })?,
        ))
    })
}

async fn deregister(
    AxState(fake): AxState<Fake>,
    Caller(c): Caller,
    IdempotencyKey(key): IdempotencyKey,
    Path(instance): Path<String>,
) -> Response {
    if let Err(p) = registered(&fake, &c) {
        return p.into_response();
    }
    let path = format!("/control/v1/instances/{instance}");
    write(
        &fake,
        &c.caller,
        &key,
        "DELETE",
        &path,
        b"",
        |state| match state.instances.get(&instance) {
            Some((owner, _)) if *owner == c.caller => {
                state.instances.remove(&instance);
                Ok((StatusCode::NO_CONTENT, Value::Null))
            }
            _ => Err(Problem::not_found(format!(
                "no instance `{instance}` registered by this caller"
            ))),
        },
    )
}

async fn activity(
    AxState(fake): AxState<Fake>,
    Caller(c): Caller,
    IdempotencyKey(key): IdempotencyKey,
    body: Bytes,
) -> Response {
    if let Err(p) = registered(&fake, &c) {
        return p.into_response();
    }
    write(
        &fake,
        &c.caller,
        &key,
        "POST",
        "/control/v1/activity",
        &body,
        |state| {
            let batch: ActivityBatch = parse_body(&body)?;
            for e in &batch.events {
                if !matches!(e.state.as_str(), "working" | "waiting" | "paused") {
                    return Err(Problem::invalid("state is working, waiting or paused"));
                }
                if state
                    .instances
                    .get(&e.instance_id)
                    .is_none_or(|(owner, _)| *owner != c.caller)
                {
                    return Err(Problem::not_found(format!(
                        "no instance `{}` registered by this caller",
                        e.instance_id
                    )));
                }
            }
            Ok((
                StatusCode::ACCEPTED,
                json!({ "accepted": batch.events.len() }),
            ))
        },
    )
}

async fn budget_override(
    AxState(fake): AxState<Fake>,
    Caller(c): Caller,
    IdempotencyKey(key): IdempotencyKey,
    Path(instance): Path<String>,
    body: Bytes,
) -> Response {
    if let Err(p) = registered(&fake, &c) {
        return p.into_response();
    }
    let path = format!("/control/v1/instances/{instance}/budget-override");
    write(&fake, &c.caller, &key, "POST", &path, &body, |state| {
        let request: BudgetOverride = parse_body(&body)?;
        if !matches!(
            request.approver_role.as_str(),
            "operator" | "buyer" | "provider_admin"
        ) {
            return Err(Problem::invalid(
                "approver_role is operator, buyer or provider_admin",
            ));
        }
        let (_, registration) = state
            .instances
            .get(&instance)
            .filter(|(o, _)| *o == c.caller)
            .ok_or_else(|| {
                Problem::not_found(format!(
                    "no instance `{instance}` registered by this caller"
                ))
            })?;
        let tenant = registration.tenant_id.clone();
        emit(
            &fake,
            &mut state.events,
            &c.caller,
            inference_event(
                "budget.override_applied",
                &tenant,
                json!({ "instance_id": instance, "hour_bucket": request.hour_bucket }),
            ),
        );
        Ok((StatusCode::OK, value(&request)?))
    })
}

async fn capture(
    AxState(fake): AxState<Fake>,
    Caller(c): Caller,
    IdempotencyKey(key): IdempotencyKey,
    Path(instance): Path<String>,
    body: Bytes,
) -> Response {
    if let Err(p) = registered(&fake, &c) {
        return p.into_response();
    }
    let path = format!("/control/v1/instances/{instance}/capture");
    write(&fake, &c.caller, &key, "POST", &path, &body, |state| {
        let request: CaptureRequest = parse_body(&body)?;
        if request.hours == 0 || request.hours > 24 {
            return Err(Problem::invalid("hours is 1–24"));
        }
        if state
            .instances
            .get(&instance)
            .is_none_or(|(o, _)| *o != c.caller)
        {
            return Err(Problem::not_found(format!(
                "no instance `{instance}` registered by this caller"
            )));
        }
        Ok((
            StatusCode::OK,
            value(&CaptureCreated {
                capture_id: mint("cap"),
            })?,
        ))
    })
}

// ── kill switches ──────────────────────────────────────────────────────────────────────────

async fn kill(
    AxState(fake): AxState<Fake>,
    Caller(c): Caller,
    IdempotencyKey(key): IdempotencyKey,
    body: Bytes,
) -> Response {
    if let Err(p) = registered(&fake, &c) {
        return p.into_response();
    }
    write(
        &fake,
        &c.caller,
        &key,
        "POST",
        "/control/v1/kill",
        &body,
        |state| {
            let request: KillRequest = parse_body(&body)?;
            match request.scope.as_str() {
                "global" => {
                    return Err(Problem::forbidden(
                        "the global kill switch is Ever One staff's",
                    ));
                }
                "instance" | "group" | "client" | "tenant" | "label" | "model_provider" => {}
                _ => {
                    return Err(Problem::invalid(
                        "scope is instance, group, client, tenant, label or model_provider",
                    ));
                }
            }
            let tenant = request.tenant_id.clone().unwrap_or_default();
            if request.scope != "model_provider" && !state.has_tenant(&c.caller, &tenant) {
                return Err(no_tenant(&tenant));
            }
            let kill_id = mint("kill");
            emit(
                &fake,
                &mut state.events,
                &c.caller,
                inference_event(
                    "kill.applied",
                    &tenant,
                    json!({ "kill_id": kill_id, "scope": request.scope, "id": request.id }),
                ),
            );
            state
                .kills
                .insert(kill_id.clone(), (c.caller.clone(), request, true));
            Ok((StatusCode::OK, value(&KillCreated { kill_id })?))
        },
    )
}

async fn lift(
    AxState(fake): AxState<Fake>,
    Caller(c): Caller,
    IdempotencyKey(key): IdempotencyKey,
    Path(kill_id): Path<String>,
) -> Response {
    if let Err(p) = registered(&fake, &c) {
        return p.into_response();
    }
    let path = format!("/control/v1/kill/{kill_id}");
    write(&fake, &c.caller, &key, "DELETE", &path, b"", |state| {
        let Some((owner, request, active)) = state.kills.get_mut(&kill_id) else {
            return Err(Problem::not_found(format!(
                "no kill switch `{kill_id}` for this caller"
            )));
        };
        if *owner != c.caller {
            return Err(Problem::not_found(format!(
                "no kill switch `{kill_id}` for this caller"
            )));
        }
        *active = false;
        let tenant = request.tenant_id.clone().unwrap_or_default();
        emit(
            &fake,
            &mut state.events,
            &c.caller,
            inference_event("kill.lifted", &tenant, json!({ "kill_id": kill_id })),
        );
        Ok((StatusCode::NO_CONTENT, Value::Null))
    })
}

// ── usage, statements, health, events ──────────────────────────────────────────────────────

#[derive(Debug, Deserialize)]
struct UsageQuery {
    tenant_id: Option<String>,
    instance_id: Option<String>,
    group_by: Option<String>,
    after: Option<String>,
    period: Option<String>,
    wait: Option<u64>,
}

async fn usage(
    AxState(fake): AxState<Fake>,
    Caller(c): Caller,
    query: Result<Query<UsageQuery>, axum::extract::rejection::QueryRejection>,
) -> Result<Response, Problem> {
    registered(&fake, &c)?;
    let Query(q) = query.map_err(|e| Problem::invalid(e.body_text()))?;
    let state = fake.inference();
    match (&q.tenant_id, &q.instance_id) {
        (Some(t), _) if !state.has_tenant(&c.caller, t) => return Err(no_tenant(t)),
        (None, None) => {
            return Err(Problem::invalid(
                "tenant_id is mandatory unless instance_id is given",
            ));
        }
        _ => {}
    }
    let mut rows: BTreeMap<String, UsageRow> = BTreeMap::new();
    let key_of = |r: &UsageHourlyRow| match q.group_by.as_deref() {
        Some("model") => r.model.clone(),
        Some("runtime") => r.runtime.clone(),
        Some("client") => r.client_id.clone(),
        _ => r.instance_id.clone(),
    };
    for (_, r) in state.usage.iter().filter(|(owner, r)| {
        *owner == c.caller
            && q.tenant_id.as_ref().is_none_or(|t| *t == r.tenant_id)
            && q.instance_id.as_ref().is_none_or(|i| *i == r.instance_id)
    }) {
        let key = key_of(r);
        let row = rows.entry(key.clone()).or_insert_with(|| UsageRow {
            group: BTreeMap::from([(
                q.group_by.clone().unwrap_or_else(|| "instance".to_owned()),
                key,
            )]),
            input_tokens: 0,
            output_tokens: 0,
            cache_read_tokens: 0,
            cache_write_tokens: 0,
            cost_usd: Decimal::ZERO,
            requests: 0,
            fallbacks: 0,
        });
        row.input_tokens += r.input_tokens;
        row.output_tokens += r.output_tokens;
        row.cost_usd += r.cost_usd;
        row.requests += r.requests;
    }
    Ok(json(
        StatusCode::OK,
        &rows.into_values().collect::<Vec<_>>(),
    ))
}

async fn usage_hourly(
    AxState(fake): AxState<Fake>,
    Caller(c): Caller,
    query: Result<Query<UsageQuery>, axum::extract::rejection::QueryRejection>,
) -> Result<Response, Problem> {
    registered(&fake, &c)?;
    let Query(q) = query.map_err(|e| Problem::invalid(e.body_text()))?;
    let tenant = q
        .tenant_id
        .ok_or_else(|| Problem::invalid("tenant_id is required"))?;
    let state = fake.inference();
    if !state.has_tenant(&c.caller, &tenant) {
        return Err(no_tenant(&tenant));
    }
    let after: usize = q
        .after
        .as_deref()
        .unwrap_or("0")
        .parse()
        .map_err(|_| Problem::invalid("after is a cursor"))?;
    let rows = state
        .usage
        .iter()
        .skip(after)
        .filter(|(o, r)| *o == c.caller && r.tenant_id == tenant)
        .map(|(_, r)| r.clone())
        .collect();
    Ok(json(
        StatusCode::OK,
        &UsageHourlyPage {
            rows,
            cursor: state.usage.len().to_string(),
        },
    ))
}

async fn statement(
    AxState(fake): AxState<Fake>,
    Caller(c): Caller,
    Path(tenant): Path<String>,
    query: Result<Query<UsageQuery>, axum::extract::rejection::QueryRejection>,
) -> Result<Response, Problem> {
    registered(&fake, &c)?;
    let Query(q) = query.map_err(|e| Problem::invalid(e.body_text()))?;
    let period = q
        .period
        .ok_or_else(|| Problem::invalid("period (YYYY-MM) is required"))?;
    let state = fake.inference();
    if !state.has_tenant(&c.caller, &tenant) {
        return Err(no_tenant(&tenant));
    }
    let lines: Vec<StatementLine> = state
        .usage
        .iter()
        .filter(|(o, r)| *o == c.caller && r.tenant_id == tenant)
        .map(|(_, r)| StatementLine {
            client_id: r.client_id.clone(),
            group_id: r.group_id.clone(),
            instance_id: r.instance_id.clone(),
            managed: true,
            runtime: r.runtime.clone(),
            model_provider: r.model.split('/').next().unwrap_or_default().to_owned(),
            model: r.model.clone(),
            cost_centre: "production".to_owned(),
            requests: r.requests,
            input_tokens: r.input_tokens,
            output_tokens: r.output_tokens,
            cost_usd: r.cost_usd,
        })
        .collect();
    let total_usd = lines.iter().map(|l| l.cost_usd).sum();
    Ok(json(
        StatusCode::OK,
        &UsageStatement {
            statement_id: mint("ust"),
            caller: c.caller.clone(),
            tenant_id: tenant,
            period,
            revision: 1,
            status: "open".to_owned(),
            currency: "USD".to_owned(),
            lines,
            total_usd,
            basis: "computed".to_owned(),
            signature: "fake".to_owned(),
        },
    ))
}

async fn health(AxState(fake): AxState<Fake>, Caller(c): Caller) -> Result<Response, Problem> {
    registered(&fake, &c)?;
    Ok(json(
        StatusCode::OK,
        &InferenceHealth {
            status: "ok".to_owned(),
            model_providers: vec![ModelProviderHealth {
                name: "fake".to_owned(),
                ok: true,
            }],
        },
    ))
}

async fn events(
    AxState(fake): AxState<Fake>,
    Caller(c): Caller,
    query: Result<Query<UsageQuery>, axum::extract::rejection::QueryRejection>,
) -> Result<Response, Problem> {
    registered(&fake, &c)?;
    let Query(q) = query.map_err(|e| Problem::invalid(e.body_text()))?;
    let after: usize = q
        .after
        .as_deref()
        .unwrap_or("0")
        .parse()
        .map_err(|_| Problem::invalid("after is a cursor"))?;
    let first = page(&fake.inference().events, &c.caller, after);
    if !first.events.is_empty() || q.wait.unwrap_or(0) == 0 {
        return Ok(json(StatusCode::OK, &first));
    }
    wait_for_events(&fake, StdDuration::from_secs(q.wait.unwrap_or(0).min(30))).await;
    Ok(json(
        StatusCode::OK,
        &page(&fake.inference().events, &c.caller, after),
    ))
}

/// `POST /_fake/inference/usage`: `{ "caller": "...", "row": UsageHourlyRow }` (test control).
#[derive(Debug, Deserialize)]
pub(crate) struct InjectUsage {
    caller: String,
    row: UsageHourlyRow,
}

pub(crate) async fn inject_usage(
    AxState(fake): AxState<Fake>,
    body: Bytes,
) -> Result<StatusCode, Problem> {
    let inject: InjectUsage = parse_body(&body)?;
    let tenants: BTreeSet<String> = fake
        .inference()
        .tenants
        .keys()
        .filter(|(c, _)| *c == inject.caller)
        .map(|(_, t)| t.clone())
        .collect();
    if !tenants.contains(&inject.row.tenant_id) {
        return Err(no_tenant(&inject.row.tenant_id));
    }
    fake.inference().usage.push((inject.caller, inject.row));
    Ok(StatusCode::NO_CONTENT)
}
