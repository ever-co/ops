//! `ever-one-instance-proto` — the Runtime API (spec 014 §2.4; instance-agent spec §0A;
//! reconciliation I1, J20).
//!
//! **Ever One owns this contract; the instance's controller implements it** (Ever Ops for every Ever Ops
//! instance; later Ever Apps hosting and Ever Zero agents). It is the only definition of
//! `/v1/instance/*`:
//!
//! | Route | Module | Notes |
//! |---|---|---|
//! | `POST /v1/instance/enroll` | [`enroll`] | public, the token in the body; one error set (`enrollment_refused` + reason codes); Ever Ops at `https://ops-instance.ever.co` |
//! | `GET /v1/instance/link` (WebSocket) | [`link`] | mTLS, subprotocol `ever-instance.v1`, **one frame catalogue** ([`link::FRAMES`]) |
//! | `POST /v1/instance/meter-events` | [`routes`] | meter events `ever-tech.meter.v1`, not link frames |
//! | `POST /v1/instance/uploads` | [`routes`] | presigned URLs |
//! | `POST /v1/instance/github/token` | [`routes`] | repo-scoped installation tokens |
//! | `POST /v1/instance/cert/renew` | [`routes`] | relayed to Ever One's `:renew-identity` |
//! | `POST /v1/instance/secrets/lease` | [`routes`] | the controller's own items (`mcp/<server>`) only |
//!
//! Instance certificates are issued by **Ever One** (URI SAN `spiffe://one.ever.co/instance/<id>`,
//! 7 days, renewed at ⅔; [`spiffe`]). A controller may not add or change a field: a change ships here
//! first, as a new version of this crate, then in the runtime, then in the controller (IA §0A.4).
//! The documents are checked in under `openapi/` (`runtime-v1.json`, `frames-v1.json`).
//!
//! No I/O: types, constants and checks only. Wire names that start with `ever` keep their working
//! names until provisioning spec Q-NEW-P13's single rename.

#![cfg_attr(
    test,
    allow(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        reason = "assertions in tests are the point; a failed expect IS the test failing"
    )
)]

pub mod enroll;
pub mod link;
pub mod openapi;
pub mod routes;
pub mod spiffe;

/// This crate's protocol version (`hello.instance_proto_version`, `welcome.instance_proto_version`).
pub const PROTO_VERSION: &str = "1.0.0";

/// The header carrying the controller's signature of an enrollment response.
pub const SIGNATURE_HEADER: &str = "Ever-Signature";

/// Ever Ops's public enrollment host (each controller publishes its own).
pub const EVER_OPS_ENROLLMENT_HOST: &str = "ops-instance.ever.co";

/// The Runtime API's routes.
pub mod paths {
    /// Public enrollment.
    pub const ENROLL: &str = "/v1/instance/enroll";
    /// The WebSocket link.
    pub const LINK: &str = "/v1/instance/link";
    /// Meter events.
    pub const METER_EVENTS: &str = "/v1/instance/meter-events";
    /// Presigned uploads.
    pub const UPLOADS: &str = "/v1/instance/uploads";
    /// GitHub installation tokens.
    pub const GITHUB_TOKEN: &str = "/v1/instance/github/token";
    /// Certificate renewal.
    pub const CERT_RENEW: &str = "/v1/instance/cert/renew";
    /// The controller's secret lease.
    pub const SECRETS_LEASE: &str = "/v1/instance/secrets/lease";
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use serde_json::json;

    use crate::link::{Body, Direction, FRAMES, Frame, spec_of};

    /// One catalogue: every type exactly once.
    #[test]
    fn the_frame_catalogue_lists_every_type_once() {
        let kinds: BTreeSet<&str> = FRAMES.iter().map(|f| f.kind).collect();
        assert_eq!(kinds.len(), FRAMES.len(), "a type appears twice");
        for down in [
            "task.assign",
            "task.message",
            "task.cancel",
            "action.result",
            "instance.command",
            "config.update",
        ] {
            let spec = spec_of(down).expect(down);
            assert_eq!(
                (spec.direction, spec.durable),
                (Direction::Down, true),
                "{down}"
            );
        }
        for up in [
            "task.state",
            "action.request",
            "question",
            "diary.upsert",
            "usage.batch",
            "alert",
            "session.event",
        ] {
            let spec = spec_of(up).expect(up);
            assert_eq!(
                (spec.direction, spec.durable),
                (Direction::Up, true),
                "{up}"
            );
        }
        for up in ["health", "task.progress"] {
            assert!(!spec_of(up).expect(up).durable, "{up} is not durable");
        }
    }

    fn samples() -> Vec<serde_json::Value> {
        let ts = "2026-10-23T10:15:00Z";
        vec![
            json!({"type": "hello", "payload": {"instance_id": "i", "boot_id": "b", "agent_version": "0.3.1", "instance_proto_version": "1.0.0", "release": "juno-caldris@1.4.0", "state": "ready", "outbox_head_seq": 0, "last_down_id": null, "t0": ts}}),
            json!({"type": "welcome", "payload": {"server_ts": ts, "t1": ts, "resume_down_from": null, "ack_up_to_seq": 0, "config_version": 1, "pending_commands": 0, "instance_proto_version": "1.0.0"}}),
            json!({"type": "ack", "payload": {"ids": ["1-0"]}}),
            json!({"type": "uack", "payload": {"up_to_seq": 7}}),
            json!({"type": "ping", "payload": {"t0": ts}}),
            json!({"type": "pong", "payload": {"t0": ts, "server_ts": ts}}),
            json!({"type": "task.assign", "payload": {"task_id": "t", "engagement_id": "e", "priority": "normal", "class": "code", "title": "x", "body": "y", "source": {"kind": "linear", "ref": "ENG-1", "url": null, "thread_id": null}, "repos": [{"full_name": "acme/web", "default_branch": "main"}], "branch_hint": null, "definition_of_done": null, "deadline": null, "attachments": [], "thread": []}}),
            json!({"type": "task.message", "payload": {"task_id": "t", "thread_id": "th", "actor": {"kind": "client", "display": "Ana"}, "text": "hi", "ts": ts}}),
            json!({"type": "task.cancel", "payload": {"task_id": "t", "reason": "dup"}}),
            json!({"type": "action.result", "payload": {"action_id": "a", "task_id": "t", "status": "approved", "note": null, "result": null}}),
            json!({"type": "instance.command", "payload": {"command": "pause", "args": {}, "issued_by": "op", "nonce": "n"}}),
            json!({"type": "config.update", "payload": {"config_version": 2, "egress_allow": {}, "budget_overrides": {}, "allowed_models": null, "toolchains": {}, "managed": true, "gate_mode": "buyer_approves", "gate": {"trusted_action_kinds": [], "production_deploy_approved": false, "deploy_envs": [], "deploy_consents": [], "waiver_ref": ""}, "retention_days": 30, "signature": null}}),
            json!({"type": "task.state", "payload": {"task_id": "t", "from": "queued", "to": "briefing", "reason": "slot", "ts": ts, "mono_ms": 5, "run_id": null}}),
            json!({"type": "task.progress", "payload": {"task_id": "t", "text": null, "files_changed": 1, "commits": 0, "turn": 2}}),
            json!({"type": "action.request", "payload": {"action_id": "a", "task_id": "t", "kind": "pr.ready", "mode": "approve", "approver": "operator", "managed": true, "gate_mode": "buyer_approves", "auto_decision": null, "waiver_ref": null, "consent_ref": null, "target": {}, "payload": {}, "reason": "done", "policy_class": "review"}}),
            json!({"type": "question", "payload": {"task_id": "t", "to": "client", "text": "?", "severity": "blocking"}}),
            json!({"type": "diary.upsert", "payload": {"diary_id": "dia_1", "instance_id": "i", "hour_start": ts, "revision": 7, "final": false, "release": "r@1", "working_seconds": 2840, "waiting_seconds": 610, "tasks": [], "commits": [], "prs": [], "actions": {"executed": 3, "queued": 1, "refused": 0, "by_kind": {}}, "messages": {"in": 4, "out": 3, "by_channel": {"slack": {"in": 3, "out": 2}}}, "files_touched": {"count": 6, "by_ext": {"php": 4}}, "summary": "s", "operator_notes": [], "screenshots": [], "tokens_internal": []}}),
            json!({"type": "usage.batch", "payload": [{"at": ts, "task_id": "t", "run_id": null, "model": "anthropic/claude-sonnet-5-5", "input": 1, "output": 2, "cache_read": 0, "cache_write": 0, "cost_usd_micros": 10}]}),
            json!({"type": "alert", "payload": {"code": "budget.80", "severity": "info", "task_id": null, "detail": {}}}),
            json!({"type": "health", "payload": {"state": "working", "tasks": {"working": 1, "waiting_client": 0, "waiting_operator": 0, "review": 1, "queued": 0}, "release": "r@1", "agent_version": "0.3.1", "image": "ever-agent-base-2026.10", "runtime": {"kind": "claude-code", "version": "2.3.4", "ok": true}, "load1": 1.8, "mem_used_pct": 61, "disk_free_pct": 47, "inodes_free_pct": 88, "clock_offset_ms": -14, "outbox_depth": 0, "cert_expires_in_h": 102, "lease_ok": true, "egress_denied_5m": 0, "budget_hour_used_pct": 42, "rejected_count": 0}}),
            json!({"type": "session.event", "payload": {"type": "attached", "session_id": "s", "operator": "op", "via": "session_broker", "mode": "view", "run_id": "r", "ts": ts}}),
        ]
    }

    /// Spec 014 A5-6: every frame type has a sample that round-trips through the envelope, and
    /// the samples cover the whole catalogue.
    #[test]
    fn every_frame_round_trips() {
        let mut seen = BTreeSet::new();
        for (i, sample) in samples().into_iter().enumerate() {
            let mut envelope = sample.clone();
            let object = envelope.as_object_mut().expect("object");
            object.insert("v".into(), json!(1));
            object.insert("id".into(), json!(format!("id-{i}")));
            object.insert("ts".into(), json!("2026-10-23T10:15:00Z"));
            let frame: Frame = serde_json::from_value(envelope.clone())
                .unwrap_or_else(|e| panic!("{}: {e}", sample["type"]));
            assert_eq!(frame.body.kind(), sample["type"].as_str().expect("type"));
            let back = serde_json::to_value(&frame).expect("serialise");
            let again: Frame = serde_json::from_value(back).expect("parse again");
            assert_eq!(again, frame);
            seen.insert(frame.body.kind());
            if let Body::Hello(_) = &frame.body {
                assert!(frame.may_travel(Direction::Up) && !frame.may_travel(Direction::Down));
            }
        }
        let catalogue: BTreeSet<&str> = FRAMES.iter().map(|f| f.kind).collect();
        assert_eq!(seen, catalogue, "a frame type has no sample");
    }
}
