//! The versioned `OpenAPI` documents (spec 014 decisions 16–17): the Provisioner API v1 (PS §2A.3)
//! and the Inference control API v1 (IG §3.2), generated from the types of this crate and checked
//! in as `openapi/provisioner-v1.json` and `openapi/inference-control-v1.json` (a test fails when
//! they drift). The path functions below exist only to carry the documentation.

#![allow(
    dead_code,
    clippy::needless_pass_by_value,
    reason = "documentation-only path functions"
)]

use utoipa::openapi::security::SecurityScheme;
use utoipa::{Modify, OpenApi};

use crate::inference::{
    ActivityBatch, BudgetOverride, CaptureCreated, CaptureRequest, InferenceClientPolicy,
    InferenceClientPolicyView, InferenceGroupPolicy, InferenceGroupPolicyView, InferenceHealth,
    InferenceTenantPolicy, InferenceTenantPolicyView, InstanceRegistration, KillCreated,
    KillRequest, RegistrationResult, UsageHourlyPage, UsageRow, UsageStatement,
};
use crate::problem::Problem;
use crate::provisioner::{
    BatchAccepted, BatchRequest, BatchView, CapacityResponse, CertBundle, CostReportRow,
    CostStatement, DestroyRequest, EgressUpdate, EventPage, ExportComplete, ExportCreated,
    ExportRequest, ExportView, HandoverRequest, HandoverView, HibernateRequest, IdentityMaterial,
    ImageView, IssueIdentityRequest, JobAccepted, JobView, LegalHoldRequest, LegalHoldView,
    MachineAccepted, MachinePage, MachineSpec, MachineView, ReasonRequest, RejoinRequest,
    RenewIdentityRequest, ResizeRequest, ResumeRequest, RotateIdentityResponse, RuntimeRelease,
    SnapshotRequest, StopRequest, TargetPolicy, TargetPolicyView, TargetSpec, TargetView,
    TenantQuota, TenantQuotaView, UpgradeImageRequest, VerifyReport, WipeRequest,
};

/// The version of both documents at spec 014.
pub const VERSION: &str = "1.0.0";

struct MutualTls;

impl Modify for MutualTls {
    fn modify(&self, openapi: &mut utoipa::openapi::OpenApi) {
        let components = openapi.components.get_or_insert_with(Default::default);
        components.add_security_scheme(
            "callerCertificate",
            SecurityScheme::MutualTls {
                description: Some(
                    "A client certificate from Ever One's caller CA with the URI SAN \
                     spiffe://one.ever.co/caller/<caller>/<env> (PS §2A.1)."
                        .to_owned(),
                ),
                extensions: None,
            },
        );
    }
}

// ── Provisioner API v1 ────────────────────────────────────────────────────────────────────────

#[utoipa::path(put, path = "/v1/tenants/{tenant_id}/quota", tag = "tenants",
    params(("tenant_id" = String, Path, description = "The caller's tenant id (caller-scoped)"),
        ("Idempotency-Key" = String, Header), ("X-Caller-Subject" = Option<String>, Header)),
    request_body = TenantQuota,
    responses((status = 200, description = "Created or replaced; missing fields take the installation's defaults", body = TenantQuotaView),
        (status = "default", description = "Problem", body = Problem, content_type = "application/problem+json")))]
fn put_tenant_quota() {}

#[utoipa::path(get, path = "/v1/tenants/{tenant_id}/quota", tag = "tenants",
    params(("tenant_id" = String, Path)),
    responses((status = 200, body = TenantQuotaView),
        (status = "default", description = "Problem (404 for a tenant this caller never created)", body = Problem, content_type = "application/problem+json")))]
fn get_tenant_quota() {}

#[utoipa::path(put, path = "/v1/tenants/{tenant_id}/target-policy", tag = "tenants",
    params(("tenant_id" = String, Path), ("Idempotency-Key" = String, Header), ("X-Caller-Subject" = Option<String>, Header)),
    request_body = TargetPolicy,
    responses((status = 200, description = "Versioned; a body `version` is a compare-and-set precondition", body = TargetPolicyView),
        (status = "default", description = "Problem", body = Problem, content_type = "application/problem+json")))]
fn put_target_policy() {}

#[utoipa::path(get, path = "/v1/tenants/{tenant_id}/target-policy", tag = "tenants",
    params(("tenant_id" = String, Path)),
    responses((status = 200, body = TargetPolicyView),
        (status = "default", description = "Problem", body = Problem, content_type = "application/problem+json")))]
fn get_target_policy() {}

#[utoipa::path(put, path = "/v1/tenants/{tenant_id}/clients/{client_id}/target-policy", tag = "tenants",
    params(("tenant_id" = String, Path), ("client_id" = String, Path), ("Idempotency-Key" = String, Header), ("X-Caller-Subject" = Option<String>, Header)),
    request_body = TargetPolicy,
    responses((status = 200, description = "A client policy only narrows the tenant's", body = TargetPolicyView),
        (status = "default", description = "Problem", body = Problem, content_type = "application/problem+json")))]
fn put_client_target_policy() {}

#[utoipa::path(get, path = "/v1/tenants/{tenant_id}/clients/{client_id}/target-policy", tag = "tenants",
    params(("tenant_id" = String, Path), ("client_id" = String, Path)),
    responses((status = 200, body = TargetPolicyView),
        (status = "default", description = "Problem", body = Problem, content_type = "application/problem+json")))]
fn get_client_target_policy() {}

#[utoipa::path(get, path = "/v1/tenants/{tenant_id}/targets", tag = "targets",
    params(("tenant_id" = String, Path)),
    responses((status = 200, description = "Platform targets that admit the tenant, and its own", body = Vec<TargetView>),
        (status = "default", description = "Problem", body = Problem, content_type = "application/problem+json")))]
fn list_targets() {}

#[utoipa::path(put, path = "/v1/tenants/{tenant_id}/targets/{target_id}", tag = "targets",
    params(("tenant_id" = String, Path), ("target_id" = String, Path), ("Idempotency-Key" = String, Header)),
    request_body = TargetSpec,
    responses((status = 200, description = "A tenant-owned target; credentials are write-only", body = TargetView),
        (status = "default", description = "Problem", body = Problem, content_type = "application/problem+json")))]
fn put_target() {}

#[utoipa::path(post, path = "/v1/tenants/{tenant_id}/targets/{target_id}:verify", tag = "targets",
    params(("tenant_id" = String, Path), ("target_id" = String, Path), ("Idempotency-Key" = String, Header)),
    responses((status = 200, body = VerifyReport),
        (status = "default", description = "Problem", body = Problem, content_type = "application/problem+json")))]
fn verify_target() {}

#[utoipa::path(post, path = "/v1/tenants/{tenant_id}/targets/{target_id}:drain", tag = "targets",
    params(("tenant_id" = String, Path), ("target_id" = String, Path), ("Idempotency-Key" = String, Header)),
    responses((status = 200, body = TargetView),
        (status = "default", description = "Problem", body = Problem, content_type = "application/problem+json")))]
fn drain_target() {}

#[utoipa::path(post, path = "/v1/tenants/{tenant_id}/targets/{target_id}:disable", tag = "targets",
    params(("tenant_id" = String, Path), ("target_id" = String, Path), ("Idempotency-Key" = String, Header)),
    responses((status = 200, body = TargetView),
        (status = "default", description = "Problem (423 machines_on_target while machines exist)", body = Problem, content_type = "application/problem+json")))]
fn disable_target() {}

#[utoipa::path(get, path = "/v1/capacity", tag = "placement",
    params(("tenant_id" = String, Query), ("client_id" = Option<String>, Query), ("mode" = Option<String>, Query),
        ("residency" = String, Query), ("size_class" = Option<String>, Query), ("backend" = Option<String>, Query),
        ("target_id" = Option<String>, Query), ("isolation" = Option<String>, Query)),
    responses((status = 200, body = CapacityResponse),
        (status = "default", description = "Problem (422 policy_denied with the reason)", body = Problem, content_type = "application/problem+json")))]
fn capacity() {}

#[utoipa::path(post, path = "/v1/machines", tag = "machines",
    params(("Idempotency-Key" = String, Header)),
    request_body = MachineSpec,
    responses((status = 202, body = MachineAccepted),
        (status = "default", description = "Problem: 422 invalid_request / policy_denied, 429 quota_exceeded (tenant, target, global), 501 not_implemented, 503 capacity_unavailable", body = Problem, content_type = "application/problem+json")))]
fn create_machine() {}

#[utoipa::path(get, path = "/v1/machines", tag = "machines",
    params(("instance_id" = Option<String>, Query), ("tenant_id" = Option<String>, Query), ("client_id" = Option<String>, Query),
        ("group_id" = Option<String>, Query), ("label" = Option<String>, Query, description = "`<key>:<value>`"),
        ("target_id" = Option<String>, Query), ("state" = Option<String>, Query), ("cursor" = Option<String>, Query)),
    responses((status = 200, body = MachinePage),
        (status = "default", description = "Problem", body = Problem, content_type = "application/problem+json")))]
fn list_machines() {}

#[utoipa::path(get, path = "/v1/machines/{machine_id}", tag = "machines",
    params(("machine_id" = String, Path)),
    responses((status = 200, body = MachineView),
        (status = "default", description = "Problem", body = Problem, content_type = "application/problem+json")))]
fn get_machine() {}

macro_rules! verb {
    ($name:ident, $path:literal, $body:ty, $ok:ty, $desc:literal) => {
        #[utoipa::path(post, path = $path, tag = "machines",
            params(("machine_id" = String, Path), ("Idempotency-Key" = String, Header)),
            request_body = $body,
            responses((status = 202, description = $desc, body = $ok),
                (status = "default", description = "Problem", body = Problem, content_type = "application/problem+json")))]
        fn $name() {}
    };
}

verb!(
    start_machine,
    "/v1/machines/{machine_id}:start",
    serde_json::Value,
    JobAccepted,
    "Power on a stopped machine"
);
verb!(
    stop_machine,
    "/v1/machines/{machine_id}:stop",
    StopRequest,
    JobAccepted,
    "Power off after the caller drained the runtime"
);
verb!(
    hibernate_machine,
    "/v1/machines/{machine_id}:hibernate",
    HibernateRequest,
    JobAccepted,
    "VM backends: delete the server, keep the volume (423 without a verified export); Kubernetes: stop"
);
verb!(
    resume_machine,
    "/v1/machines/{machine_id}:resume",
    ResumeRequest,
    JobAccepted,
    "Start, or recreate a hibernated machine (new machine id)"
);
verb!(
    snapshot_machine,
    "/v1/machines/{machine_id}:snapshot",
    SnapshotRequest,
    JobAccepted,
    "A provider snapshot (root or forensic)"
);
verb!(
    upgrade_image,
    "/v1/machines/{machine_id}:upgrade-image",
    UpgradeImageRequest,
    JobAccepted,
    "Blue/green image move"
);
verb!(
    cutover,
    "/v1/machines/{machine_id}:cutover",
    serde_json::Value,
    JobAccepted,
    "Confirm the new machine"
);
verb!(
    resize_machine,
    "/v1/machines/{machine_id}:resize",
    ResizeRequest,
    JobAccepted,
    "Size class or volume growth"
);
verb!(
    quarantine_machine,
    "/v1/machines/{machine_id}:quarantine",
    ReasonRequest,
    JobAccepted,
    "The isolate kill switch"
);
verb!(
    revoke_machine,
    "/v1/machines/{machine_id}:revoke",
    ReasonRequest,
    JobAccepted,
    "The identity-level kill switch"
);
verb!(
    rejoin_machine,
    "/v1/machines/{machine_id}:rejoin",
    RejoinRequest,
    JobAccepted,
    "Deliver a fresh enrollment token"
);
verb!(
    destroy_machine,
    "/v1/machines/{machine_id}:destroy",
    DestroyRequest,
    JobAccepted,
    "Archive (verified export, two approvals in prod) or destroy_now"
);

#[utoipa::path(put, path = "/v1/machines/{machine_id}/egress", tag = "machines",
    params(("machine_id" = String, Path), ("Idempotency-Key" = String, Header)),
    request_body = EgressUpdate,
    responses((status = 202, body = JobAccepted),
        (status = "default", description = "Problem", body = Problem, content_type = "application/problem+json")))]
fn put_egress() {}

#[utoipa::path(post, path = "/v1/machines/{machine_id}:issue-identity", tag = "identity",
    params(("machine_id" = String, Path), ("Idempotency-Key" = String, Header)),
    request_body = IssueIdentityRequest,
    responses((status = 200, description = "Called by the caller's enroll handler after it consumed the token", body = IdentityMaterial),
        (status = "default", description = "Problem", body = Problem, content_type = "application/problem+json")))]
fn issue_identity() {}

#[utoipa::path(post, path = "/v1/machines/{machine_id}:renew-identity", tag = "identity",
    params(("machine_id" = String, Path), ("Idempotency-Key" = String, Header)),
    request_body = RenewIdentityRequest,
    responses((status = 200, body = CertBundle),
        (status = "default", description = "Problem", body = Problem, content_type = "application/problem+json")))]
fn renew_identity() {}

#[utoipa::path(post, path = "/v1/machines/{machine_id}:rotate-identity", tag = "identity",
    params(("machine_id" = String, Path), ("Idempotency-Key" = String, Header)),
    request_body = ReasonRequest,
    responses((status = 200, body = RotateIdentityResponse),
        (status = "default", description = "Problem", body = Problem, content_type = "application/problem+json")))]
fn rotate_identity() {}

#[utoipa::path(post, path = "/v1/machines/{machine_id}/exports", tag = "exports",
    params(("machine_id" = String, Path), ("Idempotency-Key" = String, Header)),
    request_body = ExportRequest,
    responses((status = 201, body = ExportCreated),
        (status = "default", description = "Problem", body = Problem, content_type = "application/problem+json")))]
fn create_export() {}

#[utoipa::path(post, path = "/v1/exports/{export_id}:complete", tag = "exports",
    params(("export_id" = String, Path), ("Idempotency-Key" = String, Header)),
    request_body = ExportComplete,
    responses((status = 202, description = "Verification runs; `export.verified` or `export.failed` follows", body = ExportView),
        (status = "default", description = "Problem", body = Problem, content_type = "application/problem+json")))]
fn complete_export() {}

#[utoipa::path(get, path = "/v1/exports/{export_id}", tag = "exports",
    params(("export_id" = String, Path)),
    responses((status = 200, body = ExportView),
        (status = "default", description = "Problem", body = Problem, content_type = "application/problem+json")))]
fn get_export() {}

#[utoipa::path(post, path = "/v1/exports/{export_id}:handover", tag = "exports",
    params(("export_id" = String, Path), ("Idempotency-Key" = String, Header)),
    request_body = HandoverRequest,
    responses((status = 200, body = HandoverView),
        (status = "default", description = "Problem", body = Problem, content_type = "application/problem+json")))]
fn handover_export() {}

#[utoipa::path(get, path = "/v1/instances/{instance_id}/exports", tag = "exports",
    params(("instance_id" = String, Path), ("state" = Option<String>, Query)),
    responses((status = 200, body = Vec<ExportView>),
        (status = "default", description = "Problem", body = Problem, content_type = "application/problem+json")))]
fn list_exports() {}

#[utoipa::path(put, path = "/v1/instances/{instance_id}/legal-hold", tag = "exports",
    params(("instance_id" = String, Path), ("Idempotency-Key" = String, Header), ("X-Caller-Subject" = Option<String>, Header)),
    request_body = LegalHoldRequest,
    responses((status = 200, body = LegalHoldView),
        (status = "default", description = "Problem", body = Problem, content_type = "application/problem+json")))]
fn legal_hold() {}

#[utoipa::path(post, path = "/v1/instances/{instance_id}:wipe", tag = "exports",
    params(("instance_id" = String, Path), ("Idempotency-Key" = String, Header)),
    request_body = WipeRequest,
    responses((status = 202, body = JobAccepted),
        (status = "default", description = "Problem (423 legal_hold, second_approval_required)", body = Problem, content_type = "application/problem+json")))]
fn wipe_instance() {}

#[utoipa::path(post, path = "/v1/batches", tag = "batches",
    params(("Idempotency-Key" = String, Header)),
    request_body = BatchRequest,
    responses((status = 202, body = BatchAccepted),
        (status = "default", description = "Problem", body = Problem, content_type = "application/problem+json")))]
fn create_batch() {}

#[utoipa::path(get, path = "/v1/batches/{batch_id}", tag = "batches",
    params(("batch_id" = String, Path)),
    responses((status = 200, body = BatchView),
        (status = "default", description = "Problem", body = Problem, content_type = "application/problem+json")))]
fn get_batch() {}

#[utoipa::path(get, path = "/v1/events", tag = "events",
    params(("after" = Option<String>, Query), ("wait" = Option<u32>, Query, description = "Long-poll seconds, at most 30")),
    responses((status = 200, body = EventPage),
        (status = "default", description = "Problem", body = Problem, content_type = "application/problem+json")))]
fn events() {}

#[utoipa::path(get, path = "/v1/jobs/{pjob_id}", tag = "events",
    params(("pjob_id" = String, Path)),
    responses((status = 200, body = JobView),
        (status = "default", description = "Problem", body = Problem, content_type = "application/problem+json")))]
fn get_job() {}

#[utoipa::path(get, path = "/v1/images", tag = "catalogue",
    params(("channel" = Option<String>, Query)),
    responses((status = 200, body = Vec<ImageView>),
        (status = "default", description = "Problem", body = Problem, content_type = "application/problem+json")))]
fn images() {}

#[utoipa::path(get, path = "/v1/runtime-releases", tag = "catalogue",
    responses((status = 200, body = Vec<RuntimeRelease>),
        (status = "default", description = "Problem", body = Problem, content_type = "application/problem+json")))]
fn runtime_releases() {}

#[utoipa::path(get, path = "/v1/cost-report", tag = "costs",
    params(("from" = String, Query), ("to" = String, Query), ("period" = Option<String>, Query),
        ("group_by" = Option<String>, Query), ("tenant_id" = Option<String>, Query), ("format" = Option<String>, Query)),
    responses((status = 200, body = Vec<CostReportRow>),
        (status = "default", description = "Problem", body = Problem, content_type = "application/problem+json")))]
fn cost_report() {}

#[utoipa::path(get, path = "/v1/tenants/{tenant_id}/cost-statements", tag = "costs",
    params(("tenant_id" = String, Path), ("period" = String, Query, description = "`YYYY-MM`")),
    responses((status = 200, description = "The only Ever One document a caller books (I7)", body = CostStatement),
        (status = "default", description = "Problem", body = Problem, content_type = "application/problem+json")))]
fn cost_statement() {}

/// The Provisioner API v1 document.
#[derive(OpenApi)]
#[openapi(
    info(title = "Ever One Provisioner API", version = "1.0.0",
        description = "Machines for callers' instances on pluggable targets chosen by per-tenant target policy (provisioning spec §2A.3; spec 014). mTLS with a caller certificate; every mutating request carries an Idempotency-Key; errors are application/problem+json.",
        license(name = "Apache-2.0")),
    security(("callerCertificate" = [])),
    modifiers(&MutualTls),
    paths(put_tenant_quota, get_tenant_quota, put_target_policy, get_target_policy, put_client_target_policy,
        get_client_target_policy, list_targets, put_target, verify_target, drain_target, disable_target, capacity,
        create_machine, list_machines, get_machine, start_machine, stop_machine, hibernate_machine, resume_machine,
        snapshot_machine, upgrade_image, cutover, resize_machine, quarantine_machine, revoke_machine, rejoin_machine,
        destroy_machine, put_egress, issue_identity, renew_identity, rotate_identity, create_export, complete_export,
        get_export, handover_export, list_exports, legal_hold, wipe_instance, create_batch, get_batch, events, get_job,
        images, runtime_releases, cost_report, cost_statement),
    tags((name = "tenants", description = "Tenants, quotas and target policy (first-class, caller-scoped)"),
        (name = "targets"), (name = "placement"), (name = "machines"), (name = "identity"), (name = "exports"),
        (name = "batches"), (name = "events"), (name = "catalogue"), (name = "costs"))
)]
struct ProvisionerV1;

/// The Provisioner API v1 document.
#[must_use]
pub fn provisioner_v1() -> utoipa::openapi::OpenApi {
    ProvisionerV1::openapi()
}

// ── Inference control API v1 ──────────────────────────────────────────────────────────────────

#[utoipa::path(put, path = "/control/v1/tenants/{tenant_id}/policy", tag = "policy",
    params(("tenant_id" = String, Path), ("Idempotency-Key" = String, Header), ("X-Caller-Subject" = Option<String>, Header)),
    request_body = InferenceTenantPolicy,
    responses((status = 200, description = "The tenant layer; the first PUT creates the tenant for this caller", body = InferenceTenantPolicyView),
        (status = "default", description = "Problem", body = Problem, content_type = "application/problem+json")))]
fn put_inference_tenant_policy() {}

#[utoipa::path(get, path = "/control/v1/tenants/{tenant_id}/policy", tag = "policy",
    params(("tenant_id" = String, Path)),
    responses((status = 200, body = InferenceTenantPolicyView),
        (status = "default", description = "Problem", body = Problem, content_type = "application/problem+json")))]
fn get_inference_tenant_policy() {}

#[utoipa::path(put, path = "/control/v1/tenants/{tenant_id}/clients/{client_id}/policy", tag = "policy",
    params(("tenant_id" = String, Path), ("client_id" = String, Path), ("Idempotency-Key" = String, Header), ("X-Caller-Subject" = Option<String>, Header)),
    request_body = InferenceClientPolicy,
    responses((status = 200, body = InferenceClientPolicyView),
        (status = "default", description = "Problem", body = Problem, content_type = "application/problem+json")))]
fn put_inference_client_policy() {}

#[utoipa::path(get, path = "/control/v1/tenants/{tenant_id}/clients/{client_id}/policy", tag = "policy",
    params(("tenant_id" = String, Path), ("client_id" = String, Path)),
    responses((status = 200, body = InferenceClientPolicyView),
        (status = "default", description = "Problem", body = Problem, content_type = "application/problem+json")))]
fn get_inference_client_policy() {}

#[utoipa::path(put, path = "/control/v1/tenants/{tenant_id}/groups/{group_id}/policy", tag = "policy",
    params(("tenant_id" = String, Path), ("group_id" = String, Path), ("Idempotency-Key" = String, Header), ("X-Caller-Subject" = Option<String>, Header)),
    request_body = InferenceGroupPolicy,
    responses((status = 200, body = InferenceGroupPolicyView),
        (status = "default", description = "Problem", body = Problem, content_type = "application/problem+json")))]
fn put_inference_group_policy() {}

#[utoipa::path(get, path = "/control/v1/tenants/{tenant_id}/groups/{group_id}/policy", tag = "policy",
    params(("tenant_id" = String, Path), ("group_id" = String, Path)),
    responses((status = 200, body = InferenceGroupPolicyView),
        (status = "default", description = "Problem", body = Problem, content_type = "application/problem+json")))]
fn get_inference_group_policy() {}

#[utoipa::path(put, path = "/control/v1/instances/{instance_id}", tag = "instances",
    params(("instance_id" = String, Path), ("Idempotency-Key" = String, Header)),
    request_body = InstanceRegistration,
    responses((status = 200, description = "The gateway mints the token into the secrets backend; it is never returned", body = RegistrationResult),
        (status = "default", description = "Problem (422 class_unusable)", body = Problem, content_type = "application/problem+json")))]
fn register_instance() {}

#[utoipa::path(delete, path = "/control/v1/instances/{instance_id}", tag = "instances",
    params(("instance_id" = String, Path), ("Idempotency-Key" = String, Header)),
    responses((status = 204, description = "Tokens revoked, usage kept"),
        (status = "default", description = "Problem", body = Problem, content_type = "application/problem+json")))]
fn deregister_instance() {}

#[utoipa::path(post, path = "/control/v1/activity", tag = "instances",
    params(("Idempotency-Key" = String, Header)),
    request_body = ActivityBatch,
    responses((status = 202, description = "Accepted"),
        (status = "default", description = "Problem", body = Problem, content_type = "application/problem+json")))]
fn activity() {}

#[utoipa::path(post, path = "/control/v1/instances/{instance_id}/budget-override", tag = "instances",
    params(("instance_id" = String, Path), ("Idempotency-Key" = String, Header)),
    request_body = BudgetOverride,
    responses((status = 200, description = "Applied and audited", body = BudgetOverride),
        (status = "default", description = "Problem", body = Problem, content_type = "application/problem+json")))]
fn budget_override() {}

#[utoipa::path(get, path = "/control/v1/usage", tag = "usage",
    params(("tenant_id" = Option<String>, Query, description = "Mandatory unless instance_id is given"), ("client_id" = Option<String>, Query),
        ("group_id" = Option<String>, Query), ("instance_id" = Option<String>, Query), ("label" = Option<String>, Query),
        ("runtime" = Option<String>, Query), ("from" = Option<String>, Query), ("to" = Option<String>, Query), ("group_by" = Option<String>, Query)),
    responses((status = 200, body = Vec<UsageRow>),
        (status = "default", description = "Problem", body = Problem, content_type = "application/problem+json")))]
fn usage() {}

#[utoipa::path(get, path = "/control/v1/usage/hourly", tag = "usage",
    params(("tenant_id" = String, Query), ("after" = Option<String>, Query)),
    responses((status = 200, description = "For live views — never to book (I7)", body = UsageHourlyPage),
        (status = "default", description = "Problem", body = Problem, content_type = "application/problem+json")))]
fn usage_hourly() {}

#[utoipa::path(get, path = "/control/v1/tenants/{tenant_id}/statements", tag = "usage",
    params(("tenant_id" = String, Path), ("period" = String, Query)),
    responses((status = 200, description = "Evidence behind the CostStatement's inference_usd, never booked (I7)", body = UsageStatement),
        (status = "default", description = "Problem", body = Problem, content_type = "application/problem+json")))]
fn usage_statement() {}

#[utoipa::path(post, path = "/control/v1/kill", tag = "kill-switches",
    params(("Idempotency-Key" = String, Header)),
    request_body = KillRequest,
    responses((status = 200, description = "Effect within 5 s", body = KillCreated),
        (status = "default", description = "Problem", body = Problem, content_type = "application/problem+json")))]
fn kill() {}

#[utoipa::path(delete, path = "/control/v1/kill/{kill_id}", tag = "kill-switches",
    params(("kill_id" = String, Path), ("Idempotency-Key" = String, Header)),
    responses((status = 204, description = "Lifted (audited)"),
        (status = "default", description = "Problem", body = Problem, content_type = "application/problem+json")))]
fn lift_kill() {}

#[utoipa::path(post, path = "/control/v1/instances/{instance_id}/capture", tag = "instances",
    params(("instance_id" = String, Path), ("Idempotency-Key" = String, Header)),
    request_body = CaptureRequest,
    responses((status = 200, body = CaptureCreated),
        (status = "default", description = "Problem", body = Problem, content_type = "application/problem+json")))]
fn capture() {}

#[utoipa::path(get, path = "/control/v1/health", tag = "health",
    responses((status = 200, body = InferenceHealth),
        (status = "default", description = "Problem", body = Problem, content_type = "application/problem+json")))]
fn health() {}

#[utoipa::path(get, path = "/control/v1/events", tag = "health",
    params(("after" = Option<String>, Query), ("wait" = Option<u32>, Query)),
    responses((status = 200, body = EventPage),
        (status = "default", description = "Problem", body = Problem, content_type = "application/problem+json")))]
fn inference_events() {}

/// The Inference control API v1 document.
#[derive(OpenApi)]
#[openapi(
    info(title = "Ever One Inference control API", version = "1.0.0",
        description = "Policies, instance registration, usage, statements and kill switches of the inference gateway (inference-gateway spec §3.2; spec 014). mTLS with a caller certificate; caller-scoped tenants; application/problem+json errors.",
        license(name = "Apache-2.0")),
    security(("callerCertificate" = [])),
    modifiers(&MutualTls),
    paths(put_inference_tenant_policy, get_inference_tenant_policy, put_inference_client_policy,
        get_inference_client_policy, put_inference_group_policy, get_inference_group_policy, register_instance,
        deregister_instance, activity, budget_override, usage, usage_hourly, usage_statement, kill, lift_kill,
        capture, health, inference_events),
    tags((name = "policy", description = "Tenant, client and group layers (IG §4.1)"), (name = "instances"),
        (name = "usage"), (name = "kill-switches"), (name = "health"))
)]
struct InferenceControlV1;

/// The Inference control API v1 document.
#[must_use]
pub fn inference_control_v1() -> utoipa::openapi::OpenApi {
    InferenceControlV1::openapi()
}

#[cfg(test)]
mod tests {
    use super::{inference_control_v1, provisioner_v1};

    fn golden(name: &str, doc: &utoipa::openapi::OpenApi) {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("openapi")
            .join(name);
        let fresh = format!("{}\n", doc.to_pretty_json().expect("serialise"));
        if std::env::var_os("UPDATE_GOLDEN").is_some() {
            std::fs::write(&path, &fresh).expect("write the document");
            return;
        }
        let stored = std::fs::read_to_string(&path)
            .unwrap_or_default()
            .replace("\r\n", "\n");
        assert!(
            stored == fresh,
            "{name} is not current: run `UPDATE_GOLDEN=1 cargo test -p ever-one-platform-api` and commit it"
        );
    }

    /// Spec 014 A5-1: the checked-in documents are what the code says.
    #[test]
    fn the_openapi_documents_are_current() {
        golden("provisioner-v1.json", &provisioner_v1());
        golden("inference-control-v1.json", &inference_control_v1());
    }

    /// Tenants, quotas and target policy are resources with their own paths.
    #[test]
    fn tenants_quotas_and_policy_are_first_class() {
        let doc = provisioner_v1();
        for path in [
            "/v1/tenants/{tenant_id}/quota",
            "/v1/tenants/{tenant_id}/target-policy",
            "/v1/tenants/{tenant_id}/clients/{client_id}/target-policy",
            "/v1/tenants/{tenant_id}/targets",
            "/v1/capacity",
            "/v1/machines",
        ] {
            assert!(doc.paths.paths.contains_key(path), "{path}");
        }
        assert_eq!(doc.info.version, "1.0.0");
        let inference = inference_control_v1();
        assert!(
            inference
                .paths
                .paths
                .contains_key("/control/v1/tenants/{tenant_id}/policy")
        );
    }
}
