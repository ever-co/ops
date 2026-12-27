//! The Runtime API v1 documents (spec 014 decision 17): `openapi/runtime-v1.json` (the HTTP routes,
//! the link upgrade) and `openapi/frames-v1.json` (the frame catalogue and every payload's schema).
//! Both are generated from this crate and checked in; a test fails when they drift.

#![allow(dead_code, reason = "documentation-only path functions")]

use utoipa::OpenApi;

use crate::enroll::{EnrollRequest, EnrollResponse, EnrollmentRefused};
use crate::link::{
    Ack, ActionRequest, ActionResult, Alert, ConfigUpdate, DiaryRecord, FRAMES, Health, Hello,
    InstanceCommand, Ping, Pong, Question, SessionEvent, TaskAssign, TaskCancel, TaskMessage,
    TaskProgress, TaskState, Uack, UsageBatch, Welcome,
};
use crate::routes::{
    CertRenewRequest, CertRenewResponse, GithubToken, GithubTokenRequest, ItemNotAllowed, MeterAck,
    MeterBatch, SecretsLease, SecretsLeaseRequest, UploadGrant, UploadRequest,
};

#[utoipa::path(post, path = "/v1/instance/enroll", tag = "enrollment",
    request_body = EnrollRequest,
    responses((status = 200, description = "Signed by the controller (`Ever-Signature`: Ed25519 over the canonical JSON); the certificate, Tailscale key and secrets-edge role are Ever One's", body = EnrollResponse),
        (status = 401, description = "The one error: `enrollment_refused` with a reason code", body = EnrollmentRefused),
        (status = 429, description = "10 requests per minute per source IP; `Retry-After`")))]
fn enroll() {}

#[utoipa::path(post, path = "/v1/instance/cert/renew", tag = "identity",
    request_body = CertRenewRequest,
    responses((status = 200, description = "Relayed to Ever One's `:renew-identity`", body = CertRenewResponse)))]
fn cert_renew() {}

#[utoipa::path(get, path = "/v1/instance/link", tag = "link",
    params(("Sec-WebSocket-Protocol" = String, Header, description = "`ever-instance.v1`")),
    responses((status = 101, description = "The link: JSON text frames of the catalogue in frames-v1.json")))]
fn link() {}

#[utoipa::path(post, path = "/v1/instance/meter-events", tag = "metering",
    request_body = MeterBatch,
    responses((status = 200, description = "At most 500 events and 512 KB; `acked[boot_id]` is what the spool may drop", body = MeterAck),
        (status = 429, description = "Back off 1–60 s")))]
fn meter_events() {}

#[utoipa::path(post, path = "/v1/instance/uploads", tag = "uploads",
    request_body = UploadRequest,
    responses((status = 200, description = "A single-use presigned URL; the machine never holds bucket credentials", body = UploadGrant)))]
fn uploads() {}

#[utoipa::path(post, path = "/v1/instance/github/token", tag = "secrets",
    request_body = GithubTokenRequest,
    responses((status = 200, description = "Repo-scoped installation token, ≤ 1 h", body = GithubToken)))]
fn github_token() {}

#[utoipa::path(post, path = "/v1/instance/secrets/lease", tag = "secrets",
    request_body = SecretsLeaseRequest,
    responses((status = 200, description = "The controller's own items only (`mcp/<server>`); never the inference token (C8)", body = SecretsLease),
        (status = 403, description = "`item_not_allowed`", body = ItemNotAllowed)))]
fn secrets_lease() {}

/// The Runtime API v1 document.
#[derive(OpenApi)]
#[openapi(
    info(title = "Ever One Runtime API (instance-proto)", version = "1.0.0",
        description = "Defined by Ever One, implemented by each instance's controller (Ever Ops first): enrollment at the controller's public base (Ever Ops: https://ops-instance.ever.co), everything else over the tailnet with the instance certificate (URI SAN spiffe://one.ever.co/instance/<id>). A controller may not add or change a field (instance-agent spec §0A; spec 014 §2.4).",
        license(name = "Apache-2.0")),
    paths(enroll, cert_renew, link, meter_events, uploads, github_token, secrets_lease),
    tags((name = "enrollment"), (name = "identity"), (name = "link"), (name = "metering"), (name = "uploads"), (name = "secrets"))
)]
struct RuntimeV1;

/// The Runtime API v1 document.
#[must_use]
pub fn runtime_v1() -> utoipa::openapi::OpenApi {
    RuntimeV1::openapi()
}

#[derive(OpenApi)]
#[openapi(components(schemas(
    Hello,
    Welcome,
    Ack,
    Uack,
    Ping,
    Pong,
    TaskAssign,
    TaskMessage,
    TaskCancel,
    ActionResult,
    InstanceCommand,
    ConfigUpdate,
    TaskState,
    TaskProgress,
    ActionRequest,
    Question,
    DiaryRecord,
    UsageBatch,
    Alert,
    Health,
    SessionEvent
)))]
struct FrameSchemas;

/// The frame catalogue document: the envelope, every frame type with its direction and
/// durability, and every payload's JSON Schema.
#[must_use]
pub fn frames_v1() -> serde_json::Value {
    let schemas = FrameSchemas::openapi()
        .components
        .map(|c| serde_json::to_value(c.schemas).unwrap_or_default())
        .unwrap_or_default();
    serde_json::json!({
        "title": "Ever One Runtime API link frames (instance-proto)",
        "version": crate::PROTO_VERSION,
        "subprotocol": crate::link::SUBPROTOCOL,
        "max_frame_bytes": crate::link::MAX_FRAME_BYTES,
        "envelope": {
            "v": "envelope version (1)",
            "id": "down: the stream entry id; up: a ULID",
            "seq": "durable up frames: the outbox sequence",
            "type": "the frame type below",
            "ts": "RFC 3339",
            "payload": "the type's payload schema"
        },
        "frames": FRAMES,
        "schemas": schemas,
    })
}

#[cfg(test)]
mod tests {
    use super::{frames_v1, runtime_v1};

    fn golden(name: &str, fresh: &str) {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("openapi")
            .join(name);
        let fresh = format!("{fresh}\n");
        if std::env::var_os("UPDATE_GOLDEN").is_some() {
            std::fs::write(&path, &fresh).expect("write the document");
            return;
        }
        let stored = std::fs::read_to_string(&path)
            .unwrap_or_default()
            .replace("\r\n", "\n");
        assert!(
            stored == fresh,
            "{name} is not current: run `UPDATE_GOLDEN=1 cargo test -p ever-one-instance-proto` and commit it"
        );
    }

    /// Spec 014 A5-1, A5-6: the checked-in documents are what the code says.
    #[test]
    fn the_runtime_documents_are_current() {
        golden(
            "runtime-v1.json",
            &runtime_v1().to_pretty_json().expect("serialise"),
        );
        golden(
            "frames-v1.json",
            &serde_json::to_string_pretty(&frames_v1()).expect("serialise"),
        );
    }

    #[test]
    fn every_frame_payload_has_a_schema() {
        let doc = frames_v1();
        for frame in doc["frames"].as_array().expect("frames") {
            let payload = frame["payload"].as_str().expect("name");
            assert!(
                doc["schemas"].get(payload).is_some(),
                "{payload} has no schema"
            );
        }
    }
}
