//! The fake Provisioner API v1: the same routes, bodies and problems as the real service, with
//! machines that live in memory.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration as StdDuration;

use axum::Router;
use axum::body::Bytes;
use axum::extract::{Path, Query, State as AxState};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use ever_one_platform_api::ids::{mint, request_hash, valid_id};
use ever_one_platform_api::policy::{
    Effective, Placement, PlacementRequest, PlatformTarget, TargetSnapshot,
    check_tenant_quota_total, effective, known_residencies, place, place_batch, validate_policy,
};
use ever_one_platform_api::problem::Code;
use ever_one_platform_api::provisioner::{
    BatchAccepted, BatchMember, BatchRequest, BatchView, CapacityResponse, CertBundle,
    CostReportRow, CostStatement, DestroyRequest, EgressUpdate, Event, EventPage, ExportComplete,
    ExportCreated, ExportRequest, ExportState, ExportView, HandoverRequest, HandoverView, Headroom,
    HibernateRequest, IdentityMaterial, IdentityView, Isolation, IssueIdentityRequest, JobAccepted,
    JobStep, JobView, LegalHoldRequest, LegalHoldView, MachineAccepted, MachineEndpoints,
    MachinePage, MachineSpec, MachineState, MachineView, QuotaUsage, ReasonRequest, RejoinRequest,
    RenewIdentityRequest, ResizeRequest, ResumeRequest, RotateIdentityResponse, SizeClass,
    SnapshotRequest, StopRequest, TailnetView, TargetPolicy, TargetPolicyView, TargetSpec,
    TargetState, TargetView, TenantQuota, TenantQuotaView, UpgradeImageRequest, UploadPlan,
    VerifyCheck, VerifyReport, VolumeEncryption, VolumeView, WipeRequest,
};
use ever_one_platform_api::server::{Caller, IdempotencyKey, json, parse_body};
use ever_one_platform_api::{CallerIdentity, Problem};
use rust_decimal::Decimal;
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use time::{Duration, OffsetDateTime};

use crate::{Fake, Outcome, Shared, emit, idempotent, wait_for_events};

/// One tenant of one caller.
#[derive(Debug, Clone)]
pub(crate) struct Tenant {
    quota: TenantQuotaView,
    policy: Option<(TargetPolicy, u64, OffsetDateTime)>,
    clients: BTreeMap<String, (TargetPolicy, u64, OffsetDateTime)>,
    targets: BTreeMap<String, PlatformTarget>,
}

/// One machine.
#[derive(Debug, Clone)]
pub(crate) struct Machine {
    caller: String,
    view: MachineView,
    vcpu: u32,
    identity_issued: bool,
    last_running_at: OffsetDateTime,
    egress_version: u64,
    group: Option<String>,
}

/// One export.
#[derive(Debug, Clone)]
pub(crate) struct Export {
    caller: String,
    view: ExportView,
}

/// Everything the fake Provisioner API holds.
#[derive(Debug, Default)]
pub(crate) struct State {
    tenants: BTreeMap<(String, String), Tenant>,
    machines: BTreeMap<String, Machine>,
    exports: BTreeMap<String, Export>,
    batches: BTreeMap<String, (String, BatchView)>,
    jobs: BTreeMap<String, (String, JobView)>,
    pub(crate) events: Vec<(String, Event)>,
    idem: BTreeMap<(String, String), (String, u16, Value)>,
    holds: BTreeMap<(String, String), LegalHoldView>,
}

/// Every Provisioner API v1 route.
pub(crate) fn router(fake: Fake) -> Router {
    Router::new()
        .route(
            "/v1/openapi.json",
            get(|| async {
                json(
                    StatusCode::OK,
                    &ever_one_platform_api::openapi::provisioner_v1(),
                )
            }),
        )
        .route(
            "/v1/tenants/{tenant_id}/quota",
            get(get_quota).put(put_quota),
        )
        .route(
            "/v1/tenants/{tenant_id}/target-policy",
            get(get_tenant_policy).put(put_tenant_policy),
        )
        .route(
            "/v1/tenants/{tenant_id}/clients/{client_id}/target-policy",
            get(get_client_policy).put(put_client_policy),
        )
        .route("/v1/tenants/{tenant_id}/targets", get(list_targets))
        .route(
            "/v1/tenants/{tenant_id}/targets/{target}",
            put(put_target).post(target_verb),
        )
        .route(
            "/v1/tenants/{tenant_id}/cost-statements",
            get(cost_statement),
        )
        .route("/v1/capacity", get(capacity))
        .route("/v1/machines", get(list_machines).post(create_machine))
        .route(
            "/v1/machines/{machine}",
            get(get_machine).post(machine_verb),
        )
        .route("/v1/machines/{machine}/egress", put(put_egress))
        .route("/v1/machines/{machine}/exports", post(create_export))
        .route("/v1/exports/{export}", get(get_export).post(export_verb))
        .route("/v1/instances/{instance}/exports", get(instance_exports))
        .route("/v1/instances/{instance}/legal-hold", put(legal_hold))
        .route("/v1/instances/{instance}", post(instance_verb))
        .route("/v1/batches", post(create_batch))
        .route("/v1/batches/{batch}", get(get_batch))
        .route("/v1/events", get(events))
        .route("/v1/jobs/{job}", get(get_job))
        .route("/v1/images", get(images))
        .route("/v1/runtime-releases", get(releases))
        .route("/v1/cost-report", get(cost_report))
        .with_state(fake)
}

// ── helpers ──────────────────────────────────────────────────────────────────────────────

fn registered<'a>(fake: &'a Shared, caller: &CallerIdentity) -> Result<&'a Vec<String>, Problem> {
    fake.config.callers.get(&caller.caller).ok_or_else(|| {
        Problem::forbidden(format!(
            "caller `{}` is not registered with the provisioner",
            caller.caller
        ))
    })
}

fn value<T: serde::Serialize>(body: &T) -> Result<Value, Problem> {
    serde_json::to_value(body).map_err(|_| Problem::internal())
}

fn no_tenant(tenant: &str) -> Problem {
    Problem::not_found(format!("no tenant `{tenant}` for this caller"))
}

fn now() -> OffsetDateTime {
    OffsetDateTime::now_utc()
}

/// Runs a write under the state lock with idempotency.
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
    let mut guard = fake.state();
    let state = &mut *guard;
    let mut idem = std::mem::take(&mut state.idem);
    let response = idempotent(&mut idem, caller, key, &hash, || op(state));
    state.idem = idem;
    response
}

fn parse<T: DeserializeOwned>(body: &[u8]) -> Result<T, Problem> {
    parse_body(body)
}

impl State {
    fn tenant(&self, caller: &str, tenant: &str) -> Result<&Tenant, Problem> {
        self.tenants
            .get(&(caller.to_owned(), tenant.to_owned()))
            .ok_or_else(|| no_tenant(tenant))
    }

    fn ensure_tenant(&mut self, fake: &Shared, caller: &str, tenant: &str) -> &mut Tenant {
        let [machines, running, vcpu, provisioning] = fake.config.default_quota;
        self.tenants
            .entry((caller.to_owned(), tenant.to_owned()))
            .or_insert_with(|| Tenant {
                quota: TenantQuotaView {
                    tenant_id: tenant.to_owned(),
                    max_machines: machines,
                    max_running: running,
                    max_vcpu: vcpu,
                    max_concurrent_provisioning: provisioning,
                    max_machine_eur_month: None,
                    direct_ssh: false,
                    used: QuotaUsage::default(),
                    version: 1,
                    updated_at: now(),
                },
                policy: None,
                clients: BTreeMap::new(),
                targets: BTreeMap::new(),
            })
    }

    fn usage(&self, caller: &str, tenant: &str) -> QuotaUsage {
        let mut usage = QuotaUsage::default();
        for m in self.machines.values().filter(|m| {
            m.caller == caller
                && m.view.tenant_id == tenant
                && m.view.state != MachineState::Deleted
        }) {
            usage.machines += 1;
            if matches!(m.view.state, MachineState::Running | MachineState::Creating) {
                usage.running += 1;
                usage.vcpu += m.vcpu;
            }
        }
        usage
    }

    fn quota_view(&self, caller: &str, tenant: &str) -> Result<TenantQuotaView, Problem> {
        let mut view = self.tenant(caller, tenant)?.quota.clone();
        view.used = self.usage(caller, tenant);
        Ok(view)
    }

    fn machine(&self, caller: &str, id: &str) -> Result<&Machine, Problem> {
        self.machines
            .get(id)
            .filter(|m| m.caller == caller)
            .ok_or_else(|| Problem::not_found(format!("no machine `{id}` for this caller")))
    }

    fn live_machine(&mut self, caller: &str, id: &str) -> Result<&mut Machine, Problem> {
        match self.machines.get_mut(id) {
            Some(m) if m.caller == caller && m.view.state != MachineState::Deleted => Ok(m),
            Some(m) if m.caller == caller => {
                Err(Problem::not_found(format!("machine `{id}` is deleted")))
            }
            _ => Err(Problem::not_found(format!(
                "no machine `{id}` for this caller"
            ))),
        }
    }

    fn targets_for(&self, fake: &Shared, caller: &str, tenant: &str) -> Vec<PlatformTarget> {
        let mut all: Vec<PlatformTarget> = fake
            .config
            .platform_targets
            .iter()
            .filter(|t| t.admits(caller, tenant))
            .cloned()
            .collect();
        if let Ok(t) = self.tenant(caller, tenant) {
            all.extend(t.targets.values().cloned());
        }
        all
    }

    fn job(&mut self, caller: &str, kind: &str, machine: &str) -> String {
        let id = mint("pjob");
        self.jobs.insert(
            id.clone(),
            (
                caller.to_owned(),
                JobView {
                    pjob_id: id.clone(),
                    kind: kind.to_owned(),
                    state: "succeeded".to_owned(),
                    machine_id: Some(machine.to_owned()),
                    steps: vec![JobStep {
                        step: kind.to_owned(),
                        state: "succeeded".to_owned(),
                        attempts: 1,
                        last_error: None,
                    }],
                },
            ),
        );
        id
    }
}

fn event(kind: &str, m: &MachineView, data: Value) -> Event {
    Event {
        id: mint("evt"),
        kind: kind.to_owned(),
        at: now(),
        machine_id: Some(m.machine_id.clone()),
        instance_id: Some(m.instance_id.clone()),
        tenant_id: m.tenant_id.clone(),
        client_id: m.client_id.clone(),
        target_id: Some(m.target_id.clone()),
        pjob_id: None,
        batch_id: None,
        labels: m.labels.clone(),
        data,
    }
}

// ── tenants, quotas, policy ────────────────────────────────────────────────────────────────

async fn get_quota(
    AxState(fake): AxState<Fake>,
    Caller(c): Caller,
    Path(tenant): Path<String>,
) -> Result<Response, Problem> {
    registered(&fake, &c)?;
    let view = fake.state().quota_view(&c.caller, &tenant)?;
    Ok(json(StatusCode::OK, &view))
}

async fn put_quota(
    AxState(fake): AxState<Fake>,
    Caller(c): Caller,
    IdempotencyKey(key): IdempotencyKey,
    Path(tenant): Path<String>,
    body: Bytes,
) -> Response {
    if let Err(p) = registered(&fake, &c) {
        return p.into_response();
    }
    // Body validation comes before the idempotency key (spec 014 decision 9).
    let checked = if valid_id(&tenant) {
        parse::<TenantQuota>(&body)
            .and_then(|wanted| wanted.validate().map(|()| wanted).map_err(Problem::invalid))
    } else {
        Err(Problem::invalid(
            "tenant_id must match [A-Za-z0-9._-]{1,64}",
        ))
    };
    let wanted = match checked {
        Ok(wanted) => wanted,
        Err(p) => return p.into_response(),
    };
    let path = format!("/v1/tenants/{tenant}/quota");
    write(&fake, &c.caller, &key, "PUT", &path, &body, |state| {
        let [machines, running, vcpu, provisioning] = fake.config.default_quota;
        let t = state.ensure_tenant(&fake, &c.caller, &tenant);
        if let Some(v) = wanted.version
            && v != t.quota.version
        {
            return Err(Problem::new(
                Code::Conflict,
                format!("the quota is at version {}, not {v}", t.quota.version),
            )
            .reason("version_mismatch"));
        }
        t.quota.max_machines = wanted.max_machines.unwrap_or(machines);
        t.quota.max_running = wanted.max_running.unwrap_or(running);
        t.quota.max_vcpu = wanted.max_vcpu.unwrap_or(vcpu);
        t.quota.max_concurrent_provisioning =
            wanted.max_concurrent_provisioning.unwrap_or(provisioning);
        t.quota.max_machine_eur_month = wanted.max_machine_eur_month;
        t.quota.direct_ssh = wanted.direct_ssh.unwrap_or(false);
        t.quota.version += 1;
        t.quota.updated_at = now();
        let view = state.quota_view(&c.caller, &tenant)?;
        Ok((StatusCode::OK, value(&view)?))
    })
}

fn policy_view(
    tenant: &str,
    client: Option<String>,
    (mut policy, version, updated_at): (TargetPolicy, u64, OffsetDateTime),
) -> TargetPolicyView {
    policy.version = Some(version);
    TargetPolicyView {
        tenant_id: tenant.to_owned(),
        client_id: client,
        policy,
        version,
        updated_at,
    }
}

async fn get_tenant_policy(
    AxState(fake): AxState<Fake>,
    Caller(c): Caller,
    Path(tenant): Path<String>,
) -> Result<Response, Problem> {
    registered(&fake, &c)?;
    let state = fake.state();
    let stored = state
        .tenant(&c.caller, &tenant)?
        .policy
        .clone()
        .ok_or_else(|| {
            Problem::not_found("no target policy for this tenant; the platform default applies")
        })?;
    Ok(json(StatusCode::OK, &policy_view(&tenant, None, stored)))
}

async fn get_client_policy(
    AxState(fake): AxState<Fake>,
    Caller(c): Caller,
    Path((tenant, client)): Path<(String, String)>,
) -> Result<Response, Problem> {
    registered(&fake, &c)?;
    let state = fake.state();
    let stored = state
        .tenant(&c.caller, &tenant)?
        .clients
        .get(&client)
        .cloned()
        .ok_or_else(|| {
            Problem::not_found(format!(
                "no target policy for client `{client}`; the tenant's applies"
            ))
        })?;
    Ok(json(
        StatusCode::OK,
        &policy_view(&tenant, Some(client), stored),
    ))
}

async fn put_tenant_policy(
    AxState(fake): AxState<Fake>,
    Caller(c): Caller,
    IdempotencyKey(key): IdempotencyKey,
    Path(tenant): Path<String>,
    body: Bytes,
) -> Response {
    put_policy(&fake, &c, &key, &tenant, None, &body)
}

async fn put_client_policy(
    AxState(fake): AxState<Fake>,
    Caller(c): Caller,
    IdempotencyKey(key): IdempotencyKey,
    Path((tenant, client)): Path<(String, String)>,
    body: Bytes,
) -> Response {
    put_policy(&fake, &c, &key, &tenant, Some(client), &body)
}

fn put_policy(
    fake: &Shared,
    c: &CallerIdentity,
    key: &str,
    tenant: &str,
    client: Option<String>,
    body: &[u8],
) -> Response {
    if let Err(p) = registered(fake, c) {
        return p.into_response();
    }
    let path = match &client {
        Some(client) => format!("/v1/tenants/{tenant}/clients/{client}/target-policy"),
        None => format!("/v1/tenants/{tenant}/target-policy"),
    };
    // Body validation comes before the idempotency key (spec 014 decision 9).
    let checked = if !valid_id(tenant) || client.as_deref().is_some_and(|x| !valid_id(x)) {
        Err(Problem::invalid(
            "tenant_id and client_id must match [A-Za-z0-9._-]{1,64}",
        ))
    } else {
        parse::<TargetPolicy>(body).and_then(|policy| {
            validate_policy(&policy, &known_residencies(&fake.config.platform_targets))
                .map(|()| policy)
                .map_err(Problem::invalid)
        })
    };
    let policy = match checked {
        Ok(policy) => policy,
        Err(p) => return p.into_response(),
    };
    write(fake, &c.caller, key, "PUT", &path, body, |state| {
        if client.is_some() && state.tenant(&c.caller, tenant).is_err() {
            return Err(no_tenant(tenant));
        }
        let t = state.ensure_tenant(fake, &c.caller, tenant);
        let slot = match &client {
            Some(client) => t.clients.get(client),
            None => t.policy.as_ref(),
        };
        let have = slot.map_or(0, |(_, v, _)| *v);
        if let Some(wanted) = policy.version
            && wanted != have
        {
            return Err(Problem::new(
                Code::Conflict,
                format!("the policy is at version {have}, not {wanted}"),
            )
            .reason("version_mismatch"));
        }
        let mut stored = policy;
        stored.version = None;
        let entry = (stored, have + 1, now());
        match &client {
            Some(client) => {
                t.clients.insert(client.clone(), entry.clone());
            }
            None => t.policy = Some(entry.clone()),
        }
        Ok((StatusCode::OK, value(&policy_view(tenant, client, entry))?))
    })
}

// ── targets ────────────────────────────────────────────────────────────────────────────────

async fn list_targets(
    AxState(fake): AxState<Fake>,
    Caller(c): Caller,
    Path(tenant): Path<String>,
) -> Result<Response, Problem> {
    registered(&fake, &c)?;
    let state = fake.state();
    state.tenant(&c.caller, &tenant)?;
    let views: Vec<TargetView> = state
        .targets_for(&fake, &c.caller, &tenant)
        .iter()
        .map(|t| t.view(true))
        .collect();
    Ok(json(StatusCode::OK, &views))
}

async fn put_target(
    AxState(fake): AxState<Fake>,
    Caller(c): Caller,
    IdempotencyKey(key): IdempotencyKey,
    Path((tenant, target)): Path<(String, String)>,
    body: Bytes,
) -> Response {
    if let Err(p) = registered(&fake, &c) {
        return p.into_response();
    }
    let path = format!("/v1/tenants/{tenant}/targets/{target}");
    write(&fake, &c.caller, &key, "PUT", &path, &body, |state| {
        let spec: TargetSpec = parse(&body)?;
        if !spec.credentials.is_object() {
            return Err(Problem::invalid("credentials are required (write-only)"));
        }
        if fake
            .config
            .platform_targets
            .iter()
            .any(|t| t.target_id == target)
        {
            return Err(Problem::forbidden(format!(
                "`{target}` is a platform target"
            )));
        }
        let candidate = PlatformTarget {
            target_id: target.clone(),
            backend: spec.backend,
            display_name: Some(spec.display_name),
            locations: spec.locations,
            regions: spec.regions,
            residency_codes: spec.residency_codes,
            isolation_modes: None,
            admits: ever_one_platform_api::policy::Admits::default(),
            limits: spec.limits,
            cost_model: spec.cost_model,
            state: TargetState::Active,
            owner_tenant: Some(format!("{}/{tenant}", c.caller)),
            config: spec.config,
        };
        candidate.validate().map_err(Problem::invalid)?;
        let t = state
            .tenants
            .get_mut(&(c.caller.clone(), tenant.clone()))
            .ok_or_else(|| no_tenant(&tenant))?;
        let view = candidate.view(true);
        t.targets.insert(target.clone(), candidate);
        Ok((StatusCode::OK, value(&view)?))
    })
}

async fn target_verb(
    AxState(fake): AxState<Fake>,
    Caller(c): Caller,
    IdempotencyKey(key): IdempotencyKey,
    Path((tenant, target)): Path<(String, String)>,
    body: Bytes,
) -> Response {
    if let Err(p) = registered(&fake, &c) {
        return p.into_response();
    }
    let Some((id, verb)) = target.split_once(':') else {
        return Problem::not_found("no such route").into_response();
    };
    let (id, verb) = (id.to_owned(), verb.to_owned());
    let path = format!("/v1/tenants/{tenant}/targets/{target}");
    write(&fake, &c.caller, &key, "POST", &path, &body, |state| {
        let in_use = state
            .machines
            .values()
            .any(|m| m.view.target_id == id && m.view.state != MachineState::Deleted);
        let t = state
            .tenants
            .get_mut(&(c.caller.clone(), tenant.clone()))
            .ok_or_else(|| no_tenant(&tenant))?;
        let target = t
            .targets
            .get_mut(&id)
            .ok_or_else(|| Problem::not_found(format!("no tenant-owned target `{id}`")))?;
        match verb.as_str() {
            "verify" => Ok((
                StatusCode::OK,
                value(&VerifyReport {
                    target_id: id.clone(),
                    backend: target.backend.clone(),
                    verified_at: now(),
                    ok: true,
                    checks: vec![VerifyCheck {
                        check: "reachability".into(),
                        class: "reachability".into(),
                        required: true,
                        ok: true,
                        detail: "platform-fake".into(),
                        duration_ms: 0,
                    }],
                    isolation_modes: target.isolation_modes(),
                    credential_scope: "minimal".into(),
                    locations_observed: target.locations.clone(),
                    residency_ok: true,
                    next_verify_at: Some(now() + Duration::days(1)),
                })?,
            )),
            "drain" => {
                target.state = TargetState::Draining;
                Ok((StatusCode::OK, value(&target.view(true))?))
            }
            "disable" if in_use => Err(Problem::new(
                Code::Protected,
                "machines exist on this target",
            )
            .reason("machines_on_target")),
            "disable" => {
                target.state = TargetState::Disabled;
                Ok((StatusCode::OK, value(&target.view(true))?))
            }
            other => Err(Problem::not_found(format!("no target verb `{other}`"))),
        }
    })
}

// ── placement ──────────────────────────────────────────────────────────────────────────────

fn effective_for(
    fake: &Shared,
    state: &State,
    caller: &str,
    tenant: &str,
    client: Option<&str>,
    mode: ever_one_platform_api::provisioner::Mode,
) -> Result<Effective, Problem> {
    let t = state.tenant(caller, tenant)?;
    let tenant_layer = t.policy.as_ref().map(|(p, _, _)| p.clone());
    let client_layer = client
        .and_then(|c| t.clients.get(c))
        .map(|(p, _, _)| p.clone());
    Ok(effective(
        &fake.config.default_policy,
        tenant_layer.as_ref(),
        client_layer.as_ref(),
        mode,
    ))
}

fn snapshots<'a>(state: &State, targets: &'a [PlatformTarget]) -> Vec<TargetSnapshot<'a>> {
    targets
        .iter()
        .map(|t| {
            let on: Vec<&Machine> = state
                .machines
                .values()
                .filter(|m| {
                    m.view.target_id == t.target_id && m.view.state != MachineState::Deleted
                })
                .collect();
            let running: Vec<&&Machine> = on
                .iter()
                .filter(|m| matches!(m.view.state, MachineState::Running | MachineState::Creating))
                .collect();
            TargetSnapshot {
                target: t,
                backend_available: true,
                machines: u32::try_from(on.len()).unwrap_or(u32::MAX),
                running: u32::try_from(running.len()).unwrap_or(u32::MAX),
                vcpu: running.iter().map(|m| m.vcpu).sum(),
                capacity: None,
            }
        })
        .collect()
}

#[derive(Debug, Deserialize)]
struct CapacityQuery {
    tenant_id: String,
    client_id: Option<String>,
    mode: Option<ever_one_platform_api::provisioner::Mode>,
    residency: String,
    size_class: Option<SizeClass>,
    backend: Option<String>,
    target_id: Option<String>,
    isolation: Option<Isolation>,
}

async fn capacity(
    AxState(fake): AxState<Fake>,
    Caller(c): Caller,
    query: Result<Query<CapacityQuery>, axum::extract::rejection::QueryRejection>,
) -> Result<Response, Problem> {
    registered(&fake, &c)?;
    let Query(q) = query.map_err(|e| Problem::invalid(e.body_text()))?;
    let state = fake.state();
    let quota = state.quota_view(&c.caller, &q.tenant_id)?;
    let eff = effective_for(
        &fake,
        &state,
        &c.caller,
        &q.tenant_id,
        q.client_id.as_deref(),
        q.mode
            .unwrap_or(ever_one_platform_api::provisioner::Mode::Production),
    )?;
    let targets = state.targets_for(&fake, &c.caller, &q.tenant_id);
    let snaps = snapshots(&state, &targets);
    let request = PlacementRequest {
        caller: &c.caller,
        tenant_id: &q.tenant_id,
        residency: &q.residency,
        backend: q.backend.as_deref().filter(|b| *b != "auto"),
        target_id: q.target_id.as_deref(),
        isolation: q.isolation.unwrap_or_default(),
        size: q.size_class.unwrap_or(SizeClass::Standard),
        disk_gb: 80,
    };
    let placement = place(&eff, &request, &snaps)?;
    Ok(json(
        StatusCode::OK,
        &CapacityResponse {
            candidates: placement.candidates,
            chosen_target_id: placement.chosen,
            tenant_quota: Headroom {
                limit: quota.max_machines,
                used: quota.used.machines,
            },
        },
    ))
}

/// Quota for all `members`, then each member's placement under its own policy (PS §7.10), as the
/// real service admits them.
fn admit(
    fake: &Shared,
    state: &State,
    caller: &str,
    members: &[MachineSpec],
    same_target: bool,
) -> Result<Vec<Placement>, Problem> {
    let Some(first) = members.first() else {
        return Err(Problem::invalid("nothing to place"));
    };
    let quota = state.quota_view(caller, &first.tenant_id)?;
    let count = u32::try_from(members.len()).unwrap_or(u32::MAX);
    let vcpu = members
        .iter()
        .fold(0_u32, |sum, m| sum.saturating_add(m.size_class().shape().0));
    check_tenant_quota_total(&quota, count, vcpu)?;
    let total = state
        .machines
        .values()
        .filter(|m| m.view.state != MachineState::Deleted)
        .count();
    if u32::try_from(total)
        .unwrap_or(u32::MAX)
        .saturating_add(count)
        > fake.config.global_max_machines
    {
        return Err(Problem::quota(
            "global",
            "the installation's machine cap is reached",
        ));
    }
    let targets = state.targets_for(fake, caller, &first.tenant_id);
    let snaps = snapshots(state, &targets);
    let mut placed = Vec::with_capacity(members.len());
    for member in members {
        let eff = effective_for(
            fake,
            state,
            caller,
            &member.tenant_id,
            member.client_id.as_deref(),
            member.mode,
        )?;
        let request = PlacementRequest {
            caller,
            tenant_id: &member.tenant_id,
            residency: &member.residency,
            backend: Some(member.backend.as_str()).filter(|b| *b != "auto"),
            target_id: member.target_id.as_deref(),
            isolation: member.machine.isolation,
            size: member.size_class(),
            disk_gb: member.machine.disk_gb.unwrap_or(80),
        };
        placed.push((eff, request));
    }
    place_batch(&placed, &snaps, same_target)
}

/// Creates one machine record (state `creating`, or `running` without a boot delay).
fn spawn_machine(
    fake: &Shared,
    state: &mut State,
    caller: &str,
    spec: &MachineSpec,
    placement: &Placement,
    group: Option<String>,
) -> MachineAccepted {
    let chosen = placement.chosen.clone().unwrap_or_default();
    let candidate = placement.candidates.iter().find(|c| c.target_id == chosen);
    let backend = candidate.map_or_else(String::new, |c| c.backend.clone());
    let target = state
        .targets_for(fake, caller, &spec.tenant_id)
        .into_iter()
        .find(|t| t.target_id == chosen);
    let isolation = if backend == "k8s" {
        placement.isolation
    } else {
        Isolation::Vm
    };
    let machine_id = mint("mch");
    let instant = fake.config.boot_delay_ms == 0;
    let view = MachineView {
        machine_id: machine_id.clone(),
        instance_id: spec.instance_id.clone(),
        tenant_id: spec.tenant_id.clone(),
        client_id: spec.client_id.clone(),
        labels: spec.labels.clone(),
        managed: spec.managed,
        mode: spec.mode,
        target_id: chosen,
        backend,
        isolation,
        provider_server_id: Some(format!("fake-{}", &machine_id[4..])),
        location: target.as_ref().and_then(|t| t.locations.first().cloned()),
        size_name: Some(format!("{:?}", spec.size_class()).to_lowercase()),
        image_version: Some(
            spec.image
                .version
                .clone()
                .unwrap_or_else(|| "2026.10".to_owned()),
        ),
        state: if instant {
            MachineState::Running
        } else {
            MachineState::Creating
        },
        tailnet: TailnetView::default(),
        volume: VolumeView {
            id: Some(format!("agv-{}", &machine_id[machine_id.len() - 10..])),
            size_gb: spec.machine.disk_gb.unwrap_or(80),
        },
        identity: IdentityView::default(),
        created_at: now(),
        est_cost_eur_hour: candidate.and_then(|c| c.est_cost_eur_hour),
    };
    let (vcpu, _) = spec.size_class().shape();
    let pjob = state.job(caller, "machine.provision", &machine_id);
    emit(
        fake,
        &mut state.events,
        caller,
        event("machine.creating", &view, json!({})),
    );
    if instant {
        emit(
            fake,
            &mut state.events,
            caller,
            event(
                "machine.running",
                &view,
                json!({ "provider_server_id": view.provider_server_id, "ipv4": "203.0.113.10" }),
            ),
        );
    }
    let accepted = MachineAccepted {
        machine_id: machine_id.clone(),
        pjob_id: pjob,
        state: MachineState::Creating,
    };
    state.machines.insert(
        machine_id,
        Machine {
            caller: caller.to_owned(),
            view,
            vcpu,
            identity_issued: false,
            last_running_at: now(),
            egress_version: spec.egress_allow.as_ref().map_or(0, |e| e.version),
            group,
        },
    );
    accepted
}

/// After the boot delay: `creating` → `running`.
fn finish_boot(fake: Fake, ids: Vec<String>) {
    let delay = StdDuration::from_millis(fake.config.boot_delay_ms);
    if delay.is_zero() {
        return;
    }
    tokio::spawn(async move {
        tokio::time::sleep(delay).await;
        let mut guard = fake.state();
        let state = &mut *guard;
        for id in ids {
            let Some(m) = state.machines.get_mut(&id) else {
                continue;
            };
            if m.view.state != MachineState::Creating {
                continue;
            }
            m.view.state = MachineState::Running;
            m.last_running_at = now();
            let (caller, view) = (m.caller.clone(), m.view.clone());
            emit(
                &fake,
                &mut state.events,
                &caller,
                event(
                    "machine.running",
                    &view,
                    json!({ "provider_server_id": view.provider_server_id, "ipv4": "203.0.113.10" }),
                ),
            );
        }
    });
}

async fn create_machine(
    AxState(fake): AxState<Fake>,
    Caller(c): Caller,
    IdempotencyKey(key): IdempotencyKey,
    body: Bytes,
) -> Response {
    let required = match registered(&fake, &c) {
        Ok(r) => r.clone(),
        Err(p) => return p.into_response(),
    };
    // Body validation comes before the idempotency key (spec 014 decision 9).
    let spec = match parse::<MachineSpec>(&body).and_then(|spec| {
        spec.validate(&required).map_err(Problem::invalid)?;
        Ok(spec)
    }) {
        Ok(spec) => spec,
        Err(p) => return p.into_response(),
    };
    let mut created = Vec::new();
    let response = write(
        &fake,
        &c.caller,
        &key,
        "POST",
        "/v1/machines",
        &body,
        |state| {
            let placed = admit(&fake, state, &c.caller, std::slice::from_ref(&spec), true)?;
            let placement = placed.first().ok_or_else(Problem::internal)?;
            let accepted = spawn_machine(&fake, state, &c.caller, &spec, placement, None);
            created.push(accepted.machine_id.clone());
            Ok((StatusCode::ACCEPTED, value(&accepted)?))
        },
    );
    finish_boot(fake, created);
    response
}

async fn create_batch(
    AxState(fake): AxState<Fake>,
    Caller(c): Caller,
    IdempotencyKey(key): IdempotencyKey,
    body: Bytes,
) -> Response {
    let required = match registered(&fake, &c) {
        Ok(r) => r.clone(),
        Err(p) => return p.into_response(),
    };
    // Body validation comes before the idempotency key (spec 014 decision 9).
    let batch = match parse::<BatchRequest>(&body).and_then(|batch| {
        batch.validate(&required).map_err(Problem::invalid)?;
        Ok(batch)
    }) {
        Ok(batch) => batch,
        Err(p) => return p.into_response(),
    };
    let mut created = Vec::new();
    let response = write(
        &fake,
        &c.caller,
        &key,
        "POST",
        "/v1/batches",
        &body,
        |state| {
            let placed = admit(&fake, state, &c.caller, &batch.items, batch.same_target)?;
            let batch_id = mint("bat");
            let mut machines = Vec::new();
            let mut members = Vec::new();
            for (item, placement) in batch.items.iter().zip(&placed) {
                let accepted = spawn_machine(
                    &fake,
                    state,
                    &c.caller,
                    item,
                    placement,
                    Some(batch.group_id.clone()),
                );
                created.push(accepted.machine_id.clone());
                members.push(BatchMember {
                    instance_id: item.instance_id.clone(),
                    machine_id: accepted.machine_id.clone(),
                    state: MachineState::Creating,
                    step: None,
                    error: None,
                });
                machines.push(accepted);
            }
            state.batches.insert(
                batch_id.clone(),
                (
                    c.caller.clone(),
                    BatchView {
                        batch_id: batch_id.clone(),
                        group_id: batch.group_id.clone(),
                        state: "provisioning".into(),
                        members,
                    },
                ),
            );
            Ok((
                StatusCode::ACCEPTED,
                value(&BatchAccepted { batch_id, machines })?,
            ))
        },
    );
    finish_boot(fake, created);
    response
}

async fn get_batch(
    AxState(fake): AxState<Fake>,
    Caller(c): Caller,
    Path(batch): Path<String>,
) -> Result<Response, Problem> {
    registered(&fake, &c)?;
    let state = fake.state();
    let (owner, view) = state
        .batches
        .get(&batch)
        .ok_or_else(|| Problem::not_found(format!("no batch `{batch}` for this caller")))?;
    if *owner != c.caller {
        return Err(Problem::not_found(format!(
            "no batch `{batch}` for this caller"
        )));
    }
    let mut view = view.clone();
    for member in &mut view.members {
        if let Some(m) = state.machines.get(&member.machine_id) {
            member.state = m.view.state;
        }
    }
    let ready = view
        .members
        .iter()
        .all(|m| m.state == MachineState::Running);
    view.state.clear();
    view.state
        .push_str(if ready { "ready" } else { "provisioning" });
    Ok(json(StatusCode::OK, &view))
}

// ── machines ───────────────────────────────────────────────────────────────────────────────

#[derive(Debug, Deserialize)]
struct MachineQuery {
    instance_id: Option<String>,
    tenant_id: Option<String>,
    client_id: Option<String>,
    group_id: Option<String>,
    label: Option<String>,
    state: Option<MachineState>,
}

async fn list_machines(
    AxState(fake): AxState<Fake>,
    Caller(c): Caller,
    query: Result<Query<MachineQuery>, axum::extract::rejection::QueryRejection>,
) -> Result<Response, Problem> {
    registered(&fake, &c)?;
    let Query(q) = query.map_err(|e| Problem::invalid(e.body_text()))?;
    let state = fake.state();
    let label = q.label.as_deref().and_then(|l| l.split_once(':'));
    let items = state
        .machines
        .values()
        .filter(|m| m.caller == c.caller)
        .filter(|m| {
            q.instance_id
                .as_ref()
                .is_none_or(|x| *x == m.view.instance_id)
        })
        .filter(|m| q.tenant_id.as_ref().is_none_or(|x| *x == m.view.tenant_id))
        .filter(|m| {
            q.client_id
                .as_ref()
                .is_none_or(|x| Some(x) == m.view.client_id.as_ref())
        })
        .filter(|m| {
            q.group_id
                .as_ref()
                .is_none_or(|x| Some(x) == m.group.as_ref())
        })
        .filter(|m| q.state.is_none_or(|s| s == m.view.state))
        .filter(|m| {
            label.is_none_or(|(k, v)| m.view.labels.get(k).and_then(Option::as_deref) == Some(v))
        })
        .map(|m| m.view.clone())
        .collect();
    Ok(json(
        StatusCode::OK,
        &MachinePage {
            items,
            next_cursor: None,
        },
    ))
}

async fn get_machine(
    AxState(fake): AxState<Fake>,
    Caller(c): Caller,
    Path(machine): Path<String>,
) -> Result<Response, Problem> {
    registered(&fake, &c)?;
    if machine.contains(':') {
        return Err(Problem::not_found("verbs are POST"));
    }
    let state = fake.state();
    Ok(json(
        StatusCode::OK,
        &state.machine(&c.caller, &machine)?.view,
    ))
}

fn accepted(
    state: &mut State,
    caller: &str,
    kind: &str,
    machine: &str,
    new_machine_id: Option<String>,
) -> Outcome {
    let pjob_id = state.job(caller, kind, machine);
    Ok((
        StatusCode::ACCEPTED,
        value(&JobAccepted {
            pjob_id,
            machine_id: machine.to_owned(),
            new_machine_id,
        })?,
    ))
}

/// Every `POST /v1/machines/{id}:<verb>`.
async fn machine_verb(
    AxState(fake): AxState<Fake>,
    Caller(c): Caller,
    IdempotencyKey(key): IdempotencyKey,
    Path(machine): Path<String>,
    body: Bytes,
) -> Response {
    if let Err(p) = registered(&fake, &c) {
        return p.into_response();
    }
    let Some((id, verb)) = machine.split_once(':') else {
        return Problem::not_found("POST a verb: /v1/machines/{id}:<verb>").into_response();
    };
    let (id, verb) = (id.to_owned(), verb.to_owned());
    let path = format!("/v1/machines/{machine}");
    write(&fake, &c.caller, &key, "POST", &path, &body, |state| {
        verb_op(&fake, state, &c.caller, &id, &verb, &body)
    })
}

#[allow(clippy::too_many_lines, reason = "one arm per PS §2A.3 verb")]
fn verb_op(
    fake: &Shared,
    state: &mut State,
    caller: &str,
    id: &str,
    verb: &str,
    body: &[u8],
) -> Outcome {
    let prod = fake.config.env == "prod";
    match verb {
        "start" => {
            let m = state.live_machine(caller, id)?;
            match m.view.state {
                MachineState::Running => {}
                MachineState::Stopped => {
                    m.view.state = MachineState::Running;
                    m.last_running_at = now();
                    let v = m.view.clone();
                    emit(
                        fake,
                        &mut state.events,
                        caller,
                        event("machine.started", &v, json!({})),
                    );
                }
                other => {
                    return Err(Problem::new(
                        Code::Conflict,
                        format!("cannot start a {other:?} machine"),
                    ));
                }
            }
            accepted(state, caller, "machine.start", id, None)
        }
        "stop" => {
            let request: StopRequest = parse(body)?;
            if !matches!(request.mode.as_str(), "graceful" | "force") {
                return Err(Problem::invalid("mode is graceful or force"));
            }
            let m = state.live_machine(caller, id)?;
            if m.view.state == MachineState::Running {
                m.view.state = MachineState::Stopped;
                let v = m.view.clone();
                emit(
                    fake,
                    &mut state.events,
                    caller,
                    event("machine.stopped", &v, json!({})),
                );
            }
            accepted(state, caller, "machine.stop", id, None)
        }
        "hibernate" => {
            let request: HibernateRequest = parse(body)?;
            let (instance, backend, since) = {
                let m = state.live_machine(caller, id)?;
                (
                    m.view.instance_id.clone(),
                    m.view.backend.clone(),
                    m.last_running_at,
                )
            };
            if backend != "k8s" {
                let verified = request
                    .export_id
                    .as_ref()
                    .and_then(|e| state.exports.get(e))
                    .is_some_and(|e| {
                        e.caller == caller
                            && e.view.instance_id == instance
                            && e.view.state == ExportState::Verified
                            && e.view.created_at >= since - Duration::seconds(1)
                    });
                if !verified {
                    return Err(Problem::new(Code::Protected, "hibernating a VM machine deletes its server: a verified export newer than its last running period is required").reason("export_not_verified"));
                }
            }
            let m = state.live_machine(caller, id)?;
            m.view.state = MachineState::Hibernated;
            let v = m.view.clone();
            emit(
                fake,
                &mut state.events,
                caller,
                event("machine.hibernated", &v, json!({})),
            );
            accepted(state, caller, "machine.hibernate", id, None)
        }
        "resume" => {
            let request: ResumeRequest = parse(body)?;
            let m = state.live_machine(caller, id)?;
            match (m.view.state, m.view.backend.as_str()) {
                (MachineState::Stopped, _) | (MachineState::Hibernated, "k8s") => {
                    m.view.state = MachineState::Running;
                    m.last_running_at = now();
                    let v = m.view.clone();
                    emit(
                        fake,
                        &mut state.events,
                        caller,
                        event("machine.started", &v, json!({})),
                    );
                    accepted(state, caller, "machine.resume", id, None)
                }
                (MachineState::Hibernated, _) => {
                    if request.enrollment.is_none() {
                        return Err(Problem::invalid(
                            "resuming a hibernated machine needs a fresh enrollment token",
                        ));
                    }
                    let mut fresh = m.clone();
                    m.view.state = MachineState::Deleted;
                    let new_id = mint("mch");
                    fresh.view.machine_id.clone_from(&new_id);
                    fresh.view.state = MachineState::Running;
                    fresh.identity_issued = false;
                    fresh.last_running_at = now();
                    let v = fresh.view.clone();
                    state.machines.insert(new_id.clone(), fresh);
                    emit(
                        fake,
                        &mut state.events,
                        caller,
                        event("machine.resumed", &v, json!({ "previous_machine_id": id })),
                    );
                    accepted(state, caller, "machine.resume", id, Some(new_id))
                }
                (MachineState::Running, _) => accepted(state, caller, "machine.resume", id, None),
                (other, _) => Err(Problem::new(
                    Code::Conflict,
                    format!("cannot resume a {other:?} machine"),
                )),
            }
        }
        "snapshot" => {
            let request: SnapshotRequest = parse(body)?;
            if !matches!(request.kind.as_str(), "root" | "forensic") {
                return Err(Problem::invalid("kind is root or forensic"));
            }
            state.live_machine(caller, id)?;
            accepted(state, caller, "machine.snapshot", id, None)
        }
        "upgrade-image" => {
            let _request: UpgradeImageRequest = parse(body)?;
            let fresh = {
                let m = state.live_machine(caller, id)?;
                let mut fresh = m.clone();
                fresh.view.machine_id = mint("mch");
                fresh.identity_issued = false;
                fresh
            };
            let new_id = fresh.view.machine_id.clone();
            state.machines.insert(new_id.clone(), fresh);
            accepted(state, caller, "machine.upgrade_image", id, Some(new_id))
        }
        "cutover" => {
            state.live_machine(caller, id)?;
            accepted(state, caller, "machine.cutover", id, None)
        }
        "resize" => {
            let request: ResizeRequest = parse(body)?;
            if request.size_class.is_none() && request.volume_gb.is_none() {
                return Err(Problem::invalid("size_class or volume_gb is required"));
            }
            let m = state.live_machine(caller, id)?;
            if let Some(gb) = request.volume_gb {
                if gb < m.view.volume.size_gb {
                    return Err(Problem::invalid("a volume can only grow"));
                }
                m.view.volume.size_gb = gb;
            }
            accepted(state, caller, "machine.resize", id, None)
        }
        "quarantine" | "revoke" => {
            let _request: ReasonRequest = parse(body)?;
            let m = state.live_machine(caller, id)?;
            m.view.state = MachineState::Quarantined;
            let v = m.view.clone();
            emit(
                fake,
                &mut state.events,
                caller,
                event("machine.quarantined", &v, json!({ "kill": verb })),
            );
            accepted(state, caller, &format!("machine.{verb}"), id, None)
        }
        "rejoin" => {
            let _request: RejoinRequest = parse(body)?;
            state.live_machine(caller, id)?;
            accepted(state, caller, "machine.rejoin", id, None)
        }
        "destroy" => destroy(fake, state, caller, id, body, prod),
        "issue-identity" => {
            let request: IssueIdentityRequest = parse(body)?;
            let m = state.live_machine(caller, id)?;
            if m.view.state != MachineState::Running {
                return Err(Problem::new(
                    Code::Conflict,
                    "the machine is not running yet",
                ));
            }
            if m.view.provider_server_id.as_deref() != Some(request.provider_server_id.as_str()) {
                return Err(Problem::invalid(
                    "provider_server_id does not match the machine (binding_mismatch)",
                )
                .reason("binding_mismatch"));
            }
            let (cert, serial) = fake
                .ca
                .sign(&request.csr, &m.view.instance_id)
                .map_err(Problem::invalid)?;
            m.identity_issued = true;
            m.view.identity = IdentityView {
                serial: Some(serial),
                expires_at: Some(now() + Duration::days(7)),
            };
            m.view.tailnet = TailnetView {
                device_id: Some(format!("dev-{}", &id[4..])),
                ip: Some("100.64.0.10".into()),
                tags: vec!["tag:agent-instance".into()],
            };
            let encryption = if m.view.isolation == Isolation::Sandbox {
                "csi"
            } else {
                "luks"
            };
            let material = IdentityMaterial {
                client_cert: cert,
                ca_chain: fake.ca.pem(),
                tailscale_auth_key: format!("tskey-fake-{}", mint("k")),
                bao_role: format!("instance-{}", m.view.instance_id),
                volume: VolumeEncryption {
                    encryption: encryption.into(),
                    device_hint: (encryption == "luks").then(|| "/dev/sdb".to_owned()),
                },
                endpoints: MachineEndpoints {
                    bao_edge: "https://bao-edge.fake.invalid".into(),
                    inference: "https://llm.fake.invalid".into(),
                    loki: "https://loki.fake.invalid".into(),
                },
                telemetry: json!({}),
            };
            let v = m.view.clone();
            emit(
                fake,
                &mut state.events,
                caller,
                event("machine.identity_issued", &v, json!({})),
            );
            emit(
                fake,
                &mut state.events,
                caller,
                event("machine.ready", &v, json!({})),
            );
            Ok((StatusCode::OK, value(&material)?))
        }
        "renew-identity" => {
            let request: RenewIdentityRequest = parse(body)?;
            let m = state.live_machine(caller, id)?;
            if m.view.identity.serial.as_deref() != Some(request.current_serial.as_str()) {
                return Err(Problem::invalid("current_serial is not the machine's"));
            }
            let (cert, serial) = fake
                .ca
                .sign(&request.csr, &m.view.instance_id)
                .map_err(Problem::invalid)?;
            m.view.identity = IdentityView {
                serial: Some(serial),
                expires_at: Some(now() + Duration::days(7)),
            };
            Ok((
                StatusCode::OK,
                value(&CertBundle {
                    client_cert: cert,
                    ca_chain: fake.ca.pem(),
                })?,
            ))
        }
        "rotate-identity" => {
            let _request: ReasonRequest = parse(body)?;
            state.live_machine(caller, id)?;
            Ok((
                StatusCode::OK,
                value(&RotateIdentityResponse {
                    rotate_nonce: mint("rot"),
                })?,
            ))
        }
        other => Err(Problem::not_found(format!("no machine verb `{other}`"))),
    }
}

/// PS §3.2 destroy rules: archive needs a verified export newer than the last running period;
/// prod archive destroys need two distinct approvals; `destroy_now` only before any workspace.
fn destroy(
    fake: &Shared,
    state: &mut State,
    caller: &str,
    id: &str,
    body: &[u8],
    prod: bool,
) -> Outcome {
    let request: DestroyRequest = parse(body)?;
    let (instance, issued, since) = {
        let m = state.live_machine(caller, id)?;
        (
            m.view.instance_id.clone(),
            m.identity_issued,
            m.last_running_at,
        )
    };
    match request.mode.as_str() {
        "archive" => {
            let verified = request
                .export_id
                .as_ref()
                .and_then(|e| state.exports.get(e))
                .is_some_and(|e| {
                    e.caller == caller
                        && e.view.instance_id == instance
                        && e.view.state == ExportState::Verified
                        && e.view.created_at >= since - Duration::seconds(1)
                });
            if !verified {
                return Err(Problem::new(Code::Protected, "an archive destroy needs a verified export of the instance newer than its last running period").reason("export_not_verified"));
            }
            let distinct: BTreeSet<&String> = request.approval_refs.iter().collect();
            if prod
                && matches!(
                    request.reason.as_str(),
                    "offboarding" | "trial" | "incident"
                )
                && distinct.len() < 2
            {
                return Err(Problem::new(
                    Code::Protected,
                    "a production archive destroy needs two distinct approval_refs",
                )
                .reason("second_approval_required"));
            }
        }
        "destroy_now" => {
            if issued || !matches!(request.reason.as_str(), "provision_failed" | "eval_runner") {
                return Err(Problem::new(Code::Protected, "destroy_now is only for a machine that never held a client workspace (provision_failed, eval_runner)").reason("export_not_verified"));
            }
        }
        _ => return Err(Problem::invalid("mode is archive or destroy_now")),
    }
    let m = state.live_machine(caller, id)?;
    m.view.state = MachineState::Deleted;
    let v = m.view.clone();
    emit(
        fake,
        &mut state.events,
        caller,
        event(
            "machine.destroyed",
            &v,
            json!({ "export_id": request.export_id, "audit_id": mint("aud") }),
        ),
    );
    accepted(state, caller, "machine.destroy", id, None)
}

async fn put_egress(
    AxState(fake): AxState<Fake>,
    Caller(c): Caller,
    IdempotencyKey(key): IdempotencyKey,
    Path(machine): Path<String>,
    body: Bytes,
) -> Response {
    if let Err(p) = registered(&fake, &c) {
        return p.into_response();
    }
    let path = format!("/v1/machines/{machine}/egress");
    write(&fake, &c.caller, &key, "PUT", &path, &body, |state| {
        let update: EgressUpdate = parse(&body)?;
        let m = state.live_machine(&c.caller, &machine)?;
        if update.egress_allow.version <= m.egress_version {
            return Err(Problem::new(
                Code::Conflict,
                "an egress allowlist older than the applied one is refused",
            )
            .reason("version_mismatch"));
        }
        m.egress_version = update.egress_allow.version;
        accepted(state, &c.caller, "machine.egress", &machine, None)
    })
}

// ── exports ────────────────────────────────────────────────────────────────────────────────

async fn create_export(
    AxState(fake): AxState<Fake>,
    Caller(c): Caller,
    IdempotencyKey(key): IdempotencyKey,
    Path(machine): Path<String>,
    body: Bytes,
) -> Response {
    if let Err(p) = registered(&fake, &c) {
        return p.into_response();
    }
    let path = format!("/v1/machines/{machine}/exports");
    write(&fake, &c.caller, &key, "POST", &path, &body, |state| {
        let request: ExportRequest = parse(&body)?;
        if !matches!(
            request.reason.as_str(),
            "offboarding" | "hibernate" | "safety" | "incident" | "trial_end"
        ) {
            return Err(Problem::invalid(
                "reason is offboarding, hibernate, safety, incident or trial_end",
            ));
        }
        if !(7..=180).contains(&request.retention_days) {
            return Err(Problem::invalid("retention_days is 7–180 (Q8)"));
        }
        let instance = state
            .live_machine(&c.caller, &machine)?
            .view
            .instance_id
            .clone();
        let export_id = mint("exp");
        let retention_until = now() + Duration::days(i64::from(request.retention_days));
        state.exports.insert(
            export_id.clone(),
            Export {
                caller: c.caller.clone(),
                view: ExportView {
                    export_id: export_id.clone(),
                    instance_id: instance,
                    machine_id: machine.clone(),
                    reason: request.reason,
                    state: ExportState::Pending,
                    file_count: None,
                    bytes: None,
                    sha256_ciphertext: None,
                    sha256_tar: None,
                    failed_check: None,
                    retention_until,
                    legal_hold: false,
                    created_at: now(),
                },
            },
        );
        Ok((
            StatusCode::CREATED,
            value(&ExportCreated {
                export_id: export_id.clone(),
                upload: UploadPlan {
                    urls: vec![format!("http://platform-fake.invalid/upload/{export_id}/1")],
                    part_size: 64 * 1024 * 1024,
                    expires_at: now() + Duration::hours(6),
                },
                retention_until,
            })?,
        ))
    })
}

async fn get_export(
    AxState(fake): AxState<Fake>,
    Caller(c): Caller,
    Path(export): Path<String>,
) -> Result<Response, Problem> {
    registered(&fake, &c)?;
    let state = fake.state();
    let e = state
        .exports
        .get(&export)
        .filter(|e| e.caller == c.caller)
        .ok_or_else(|| Problem::not_found(format!("no export `{export}` for this caller")))?;
    Ok(json(StatusCode::OK, &e.view))
}

#[allow(clippy::too_many_lines, reason = "the two export verbs, inline")]
async fn export_verb(
    AxState(fake): AxState<Fake>,
    Caller(c): Caller,
    IdempotencyKey(key): IdempotencyKey,
    Path(export): Path<String>,
    body: Bytes,
) -> Response {
    if let Err(p) = registered(&fake, &c) {
        return p.into_response();
    }
    let Some((id, verb)) = export.split_once(':') else {
        return Problem::not_found("POST a verb: /v1/exports/{id}:<verb>").into_response();
    };
    let (id, verb) = (id.to_owned(), verb.to_owned());
    let path = format!("/v1/exports/{export}");
    write(&fake, &c.caller, &key, "POST", &path, &body, |state| {
        let mut e = state
            .exports
            .get(&id)
            .filter(|e| e.caller == c.caller)
            .cloned()
            .ok_or_else(|| Problem::not_found(format!("no export `{id}` for this caller")))?;
        let machine = state
            .machines
            .get(&e.view.machine_id)
            .map(|m| m.view.clone());
        match verb.as_str() {
            "complete" => {
                let request: ExportComplete = parse(&body)?;
                if e.view.state != ExportState::Pending {
                    return Err(Problem::new(
                        Code::Conflict,
                        "this export was already completed",
                    ));
                }
                let corrupt = request.manifest.sha256_tar == "corrupt";
                if corrupt {
                    e.view.state = ExportState::Failed;
                    e.view.failed_check = Some("decrypt".into());
                } else {
                    e.view.state = ExportState::Verified;
                    e.view.file_count = Some(request.manifest.file_count);
                    e.view.bytes = Some(request.manifest.bytes);
                    e.view.sha256_tar = Some(request.manifest.sha256_tar.clone());
                    e.view.sha256_ciphertext =
                        Some(format!("fake-{}", request.manifest.sha256_tar));
                }
                state.exports.insert(id.clone(), e.clone());
                if let Some(v) = machine {
                    let (kind, data) = if corrupt {
                        (
                            "export.failed",
                            json!({ "export_id": id, "check": "decrypt" }),
                        )
                    } else {
                        (
                            "export.verified",
                            json!({ "export_id": id, "file_count": e.view.file_count, "bytes": e.view.bytes, "sha256_ciphertext": e.view.sha256_ciphertext, "sha256_tar": e.view.sha256_tar, "retention_until": e.view.retention_until }),
                        )
                    };
                    emit(&fake, &mut state.events, &c.caller, event(kind, &v, data));
                }
                Ok((StatusCode::ACCEPTED, value(&e.view)?))
            }
            "handover" => {
                let request: HandoverRequest = parse(&body)?;
                if e.view.state != ExportState::Verified {
                    return Err(Problem::new(
                        Code::Protected,
                        "only a verified export is handed over",
                    )
                    .reason("export_not_verified"));
                }
                if !matches!(request.recipient_kind.as_str(), "customer" | "caller_held")
                    || !request.age_recipient.starts_with("age1")
                {
                    return Err(Problem::invalid(
                        "recipient_kind is customer or caller_held, age_recipient an age public key",
                    ));
                }
                let handover_id = mint("hnd");
                let expires_at = now() + Duration::hours(i64::from(request.ttl_h.min(72)));
                if let Some(v) = machine {
                    emit(
                        &fake,
                        &mut state.events,
                        &c.caller,
                        event(
                            "export.handover_ready",
                            &v,
                            json!({ "export_id": id, "handover_id": handover_id, "recipient_kind": request.recipient_kind, "expires_at": expires_at }),
                        ),
                    );
                }
                Ok((
                    StatusCode::OK,
                    value(&HandoverView {
                        url: format!("http://platform-fake.invalid/handover/{handover_id}"),
                        handover_id,
                        expires_at,
                    })?,
                ))
            }
            other => Err(Problem::not_found(format!("no export verb `{other}`"))),
        }
    })
}

async fn instance_exports(
    AxState(fake): AxState<Fake>,
    Caller(c): Caller,
    Path(instance): Path<String>,
) -> Result<Response, Problem> {
    registered(&fake, &c)?;
    let state = fake.state();
    let mut list: Vec<ExportView> = state
        .exports
        .values()
        .filter(|e| e.caller == c.caller && e.view.instance_id == instance)
        .map(|e| e.view.clone())
        .collect();
    list.sort_by_key(|a| std::cmp::Reverse(a.created_at));
    Ok(json(StatusCode::OK, &list))
}

async fn legal_hold(
    AxState(fake): AxState<Fake>,
    Caller(c): Caller,
    IdempotencyKey(key): IdempotencyKey,
    Path(instance): Path<String>,
    body: Bytes,
) -> Response {
    if let Err(p) = registered(&fake, &c) {
        return p.into_response();
    }
    let path = format!("/v1/instances/{instance}/legal-hold");
    write(&fake, &c.caller, &key, "PUT", &path, &body, |state| {
        let request: LegalHoldRequest = parse(&body)?;
        if !state
            .machines
            .values()
            .any(|m| m.caller == c.caller && m.view.instance_id == instance)
        {
            return Err(Problem::not_found(format!(
                "no instance `{instance}` with machines or exports for this caller"
            )));
        }
        let view = LegalHoldView {
            legal_hold: request.legal_hold,
            set_by: c.caller.clone(),
            set_at: now(),
        };
        for e in state
            .exports
            .values_mut()
            .filter(|e| e.caller == c.caller && e.view.instance_id == instance)
        {
            e.view.legal_hold = request.legal_hold;
        }
        state
            .holds
            .insert((c.caller.clone(), instance.clone()), view.clone());
        Ok((StatusCode::OK, value(&view)?))
    })
}

async fn instance_verb(
    AxState(fake): AxState<Fake>,
    Caller(c): Caller,
    IdempotencyKey(key): IdempotencyKey,
    Path(instance): Path<String>,
    body: Bytes,
) -> Response {
    if let Err(p) = registered(&fake, &c) {
        return p.into_response();
    }
    let Some((id, "wipe")) = instance.split_once(':') else {
        return Problem::not_found("POST /v1/instances/{id}:wipe").into_response();
    };
    let id = id.to_owned();
    let path = format!("/v1/instances/{instance}");
    let prod = fake.config.env == "prod";
    write(&fake, &c.caller, &key, "POST", &path, &body, |state| {
        let request: WipeRequest = parse(&body)?;
        let machines: Vec<MachineView> = state
            .machines
            .values()
            .filter(|m| m.caller == c.caller && m.view.instance_id == id)
            .map(|m| m.view.clone())
            .collect();
        let Some(last) = machines.last().cloned() else {
            return Err(Problem::not_found(format!(
                "no instance `{id}` with machines or exports for this caller"
            )));
        };
        if state
            .holds
            .get(&(c.caller.clone(), id.clone()))
            .is_some_and(|h| h.legal_hold)
        {
            return Err(
                Problem::new(Code::Protected, "the instance is under legal hold")
                    .reason("legal_hold"),
            );
        }
        if machines.iter().any(|m| m.state != MachineState::Deleted) {
            return Err(Problem::new(
                Code::Conflict,
                "destroy every machine of the instance before wiping it",
            ));
        }
        let early = state.exports.values().any(|e| {
            e.caller == c.caller && e.view.instance_id == id && e.view.retention_until > now()
        });
        let distinct: BTreeSet<&String> = request.approval_refs.iter().collect();
        if prod && early && distinct.len() < 2 {
            return Err(Problem::new(
                Code::Protected,
                "an early wipe in production needs two distinct approval_refs",
            )
            .reason("second_approval_required"));
        }
        for e in state
            .exports
            .values_mut()
            .filter(|e| e.caller == c.caller && e.view.instance_id == id)
        {
            e.view.state = ExportState::Wiped;
        }
        emit(
            &fake,
            &mut state.events,
            &c.caller,
            event(
                "wipe.completed",
                &last,
                json!({ "report": { "keys_deleted": true, "objects_absent": true }, "initiated_by": "caller" }),
            ),
        );
        accepted(state, &c.caller, "instance.wipe", &last.machine_id, None)
    })
}

// ── events, jobs, catalogue, costs ─────────────────────────────────────────────────────────

#[derive(Debug, Deserialize)]
struct EventsQuery {
    after: Option<String>,
    wait: Option<u64>,
}

pub(crate) fn page(events: &[(String, Event)], caller: &str, after: usize) -> EventPage {
    let picked: Vec<Event> = events
        .iter()
        .enumerate()
        .skip(after)
        .filter(|(_, (c, _))| c == caller)
        .map(|(_, (_, e))| e.clone())
        .collect();
    EventPage {
        events: picked,
        cursor: events.len().to_string(),
    }
}

async fn events(
    AxState(fake): AxState<Fake>,
    Caller(c): Caller,
    query: Result<Query<EventsQuery>, axum::extract::rejection::QueryRejection>,
) -> Result<Response, Problem> {
    registered(&fake, &c)?;
    let Query(q) = query.map_err(|e| Problem::invalid(e.body_text()))?;
    let after: usize = q
        .after
        .as_deref()
        .unwrap_or("0")
        .parse()
        .map_err(|_| Problem::invalid("after is a cursor from an earlier page"))?;
    let first = page(&fake.state().events, &c.caller, after);
    if !first.events.is_empty() || q.wait.unwrap_or(0) == 0 {
        return Ok(json(StatusCode::OK, &first));
    }
    wait_for_events(&fake, StdDuration::from_secs(q.wait.unwrap_or(0).min(30))).await;
    Ok(json(
        StatusCode::OK,
        &page(&fake.state().events, &c.caller, after),
    ))
}

async fn get_job(
    AxState(fake): AxState<Fake>,
    Caller(c): Caller,
    Path(job): Path<String>,
) -> Result<Response, Problem> {
    registered(&fake, &c)?;
    let state = fake.state();
    let (owner, view) = state
        .jobs
        .get(&job)
        .ok_or_else(|| Problem::not_found(format!("no job `{job}` for this caller")))?;
    if *owner != c.caller {
        return Err(Problem::not_found(format!(
            "no job `{job}` for this caller"
        )));
    }
    Ok(json(StatusCode::OK, view))
}

async fn images(AxState(fake): AxState<Fake>, Caller(c): Caller) -> Result<Response, Problem> {
    registered(&fake, &c)?;
    Ok(json(StatusCode::OK, &fake.config.images))
}

async fn releases(AxState(fake): AxState<Fake>, Caller(_c): Caller) -> Response {
    json(StatusCode::OK, &fake.config.releases)
}

fn cost_row(caller: &str, m: &Machine) -> CostReportRow {
    let z = Decimal::ZERO;
    CostReportRow {
        period_start: m.view.created_at,
        period_end: now(),
        caller: caller.to_owned(),
        tenant_id: m.view.tenant_id.clone(),
        client_id: m.view.client_id.clone(),
        group_id: m.group.clone(),
        labels: m.view.labels.clone(),
        instance_id: Some(m.view.instance_id.clone()),
        machine_ids: vec![m.view.machine_id.clone()],
        managed: m.view.managed,
        mode: Some(m.view.mode),
        target_id: Some(m.view.target_id.clone()),
        backend: Some(m.view.backend.clone()),
        location: m.view.location.clone(),
        running_hours: z,
        stopped_hours: z,
        hibernated_hours: z,
        compute_eur: z,
        volume_eur: z,
        ipv4_eur: z,
        object_storage_eur: z,
        traffic_eur: z,
        machine_eur: z,
        fx_eur_usd: Decimal::ONE,
        machine_usd: z,
        inference_usd: z,
        total_usd: z,
        cost_basis: "rate_card".to_owned(),
        basis_state: "estimated".to_owned(),
        adjustment_of: None,
    }
}

#[derive(Debug, Deserialize)]
struct CostQuery {
    tenant_id: Option<String>,
    period: Option<String>,
}

async fn cost_report(
    AxState(fake): AxState<Fake>,
    Caller(c): Caller,
    query: Result<Query<CostQuery>, axum::extract::rejection::QueryRejection>,
) -> Result<Response, Problem> {
    registered(&fake, &c)?;
    let Query(q) = query.map_err(|e| Problem::invalid(e.body_text()))?;
    let state = fake.state();
    let rows: Vec<CostReportRow> = state
        .machines
        .values()
        .filter(|m| {
            m.caller == c.caller && q.tenant_id.as_ref().is_none_or(|t| *t == m.view.tenant_id)
        })
        .map(|m| cost_row(&c.caller, m))
        .collect();
    Ok(json(StatusCode::OK, &rows))
}

async fn cost_statement(
    AxState(fake): AxState<Fake>,
    Caller(c): Caller,
    Path(tenant): Path<String>,
    query: Result<Query<CostQuery>, axum::extract::rejection::QueryRejection>,
) -> Result<Response, Problem> {
    registered(&fake, &c)?;
    let Query(q) = query.map_err(|e| Problem::invalid(e.body_text()))?;
    let period = q
        .period
        .ok_or_else(|| Problem::invalid("period (YYYY-MM) is required"))?;
    let state = fake.state();
    state.tenant(&c.caller, &tenant)?;
    let rows: Vec<CostReportRow> = state
        .machines
        .values()
        .filter(|m| m.caller == c.caller && m.view.tenant_id == tenant)
        .map(|m| cost_row(&c.caller, m))
        .collect();
    Ok(json(
        StatusCode::OK,
        &CostStatement {
            statement_id: mint("cst"),
            caller: c.caller.clone(),
            tenant_id: tenant,
            period,
            revision: 1,
            status: "open".to_owned(),
            rows,
            totals: json!({ "machine_usd": "0", "inference_usd": "0", "total_usd": "0" }),
            adjustments: Vec::new(),
            signature: "fake".to_owned(),
        },
    ))
}
