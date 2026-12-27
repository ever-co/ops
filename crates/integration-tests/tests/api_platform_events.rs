// SPDX-License-Identifier: Apache-2.0
//! Ever One's events in (api-spec §8A; provisioning-spec §2A.4, inference-gateway-spec §3.2):
//! `POST /internal/platform-events` (pushed: service token + Ed25519 signature) and the worker's pull by cursor, both
//! into the inbox and applied by `platform.handle_event` in order per instance.
//!
//! Known-bad controls: no token, a wrong token, no signature, a signature by another key, a stale timestamp (`401`);
//! an event that is not the contract's envelope (`422`); an event naming another tenant's instance, machine or client
//! (`422 tenant_mismatch`, nothing stored); a pulled event of another tenant (skipped). The proofs: a redelivery and the
//! same event from the other path are stored once; events pushed out of order are applied in Ever One's order and a
//! late, older event never rolls a newer fact back; `machine.identity_issued` records the serial (from the event, or
//! from Ever One's machine view when the event carries none) that the instance role then accepts over real mTLS; an
//! event of a machine that is not the instance's current one touches only the mirror; an event of a machine not yet
//! mirrored waits for the provisioning job and is given up with an item after its attempts; `machine.resumed` moves
//! the instance to the new machine; `wipe.completed` → `destroyed` only after a current verified export; `budget.hard`
//! raises the provider's item and nothing reaches the buyer; NUL in an event never reaches Postgres.

use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, ensure};
use axum::http::StatusCode;
use base64::Engine as _;
use ever_ops_integration_tests::api::{Answer, Api, Req};
use ever_ops_platform_api::{
    EnrollmentToken, Event, EventStream, ImageChoice, MachineRequest, MachineSpec, Mode,
    Provisioner,
};
use rcgen::string::Ia5String;
use rcgen::{
    BasicConstraints, CertificateParams, CertifiedIssuer, DistinguishedName, DnType, IsCa, KeyPair,
    SanType, SerialNumber,
};
use ring::signature::{Ed25519KeyPair, KeyPair as _};
use serde_json::{Value, json};
use time::OffsetDateTime;
use uuid::Uuid;

const TOKEN: &str = "test-ever-one-events-token-0123456789abcdef";
const PATH: &str = "/internal/platform-events";

fn expect(a: &Answer, status: StatusCode, code: Option<&str>, what: &str) -> Result<()> {
    ensure!(
        a.status == status && code.is_none_or(|c| a.json["code"] == c),
        "{what}: expected {status} {code:?}, got {} {}",
        a.status,
        a.json
    );
    Ok(())
}

/// Ever One's event key (a throwaway pair).
struct Signer(Ed25519KeyPair);

impl Signer {
    fn new() -> Result<Self> {
        let rng = ring::rand::SystemRandom::new();
        let pkcs8 = Ed25519KeyPair::generate_pkcs8(&rng).map_err(|_| anyhow::anyhow!("keygen"))?;
        Ok(Self(
            Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).map_err(|_| anyhow::anyhow!("key"))?,
        ))
    }

    fn public(&self) -> String {
        base64::engine::general_purpose::STANDARD.encode(self.0.public_key().as_ref())
    }

    /// The two signature headers for `body` (as the harness sends it: `Value::to_string`).
    fn headers(&self, body: &Value, ts: i64) -> (String, String) {
        let mut msg = format!("{ts}.").into_bytes();
        msg.extend_from_slice(body.to_string().as_bytes());
        let sig = base64::engine::general_purpose::STANDARD.encode(self.0.sign(&msg).as_ref());
        (ts.to_string(), format!("ed25519={sig}"))
    }
}

#[allow(clippy::too_many_arguments)]
fn event(
    id: &str,
    kind: &str,
    at: OffsetDateTime,
    machine: Option<&str>,
    instance: Option<Uuid>,
    tenant: Uuid,
    client: Option<Uuid>,
    data: &Value,
) -> Value {
    json!({
        "id": id, "type": kind, "at": at.format(&time::format_description::well_known::Rfc3339).unwrap_or_default(),
        "machine_id": machine, "instance_id": instance, "tenant_id": tenant, "client_id": client,
        "labels": {}, "data": data,
    })
}

/// A push as Ever One sends it: the token and a signature by `signer`.
async fn push(api: &Api, signer: &Signer, body: Value) -> Result<Answer> {
    let (ts, sig) = signer.headers(&body, OffsetDateTime::now_utc().unix_timestamp());
    api.post(
        PATH,
        Req::as_(TOKEN)
            .header("ever-one-timestamp", &ts)
            .header("ever-one-signature", &sig)
            .json(body),
    )
    .await
}

async fn stored(api: &Api, signer: &Signer, body: Value) -> Result<()> {
    let a = push(api, signer, body).await?;
    expect(&a, StatusCode::ACCEPTED, None, "push")?;
    Ok(())
}

async fn run_jobs(api: &Api, jobs: &ever_ops_worker::Jobs) -> Result<usize> {
    Ok(ever_ops_worker::jobs::run_due(&api.sys, jobs, 100).await?)
}

async fn state_of(api: &Api, instance: Uuid) -> Result<String> {
    Ok(
        sqlx::query_scalar("SELECT state::text FROM agent_instances WHERE id = $1")
            .bind(instance)
            .fetch_one(&api.sys)
            .await?,
    )
}

async fn mirror_state(api: &Api, platform_id: &str) -> Result<String> {
    Ok(
        sqlx::query_scalar("SELECT state FROM machines WHERE platform_machine_id = $1")
            .bind(platform_id)
            .fetch_one(&api.sys)
            .await?,
    )
}

async fn machine(api: &Api, instance: Uuid, platform_id: &str) -> Result<()> {
    let row: Uuid = sqlx::query_scalar(
        "INSERT INTO machines (platform_machine_id, backend, backend_ref, region, server_type, image, state) \
         VALUES ($1, 'hetzner', $1, 'fsn1', 'cpx31', 'base', 'creating') RETURNING id",
    )
    .bind(platform_id)
    .fetch_one(&api.sys)
    .await?;
    sqlx::query("UPDATE agent_instances SET machine_id = $2 WHERE id = $1")
        .bind(instance)
        .bind(row)
        .execute(&api.sys)
        .await?;
    Ok(())
}

/// Another instance of the instance's agent on its engagement, in `state`.
async fn sibling(api: &Api, of: Uuid, ordinal: i32, state: &str) -> Result<Uuid> {
    Ok(sqlx::query_scalar(
        "INSERT INTO agent_instances (engagement_id, agent_profile_id, release_id, ordinal, runtime, state) \
         SELECT engagement_id, agent_profile_id, release_id, $2, runtime, $3::instance_state \
         FROM agent_instances WHERE id = $1 RETURNING id",
    )
    .bind(of)
    .bind(ordinal)
    .bind(state)
    .fetch_one(&api.sys)
    .await?)
}

async fn inbox_of(api: &Api, event_id: &str) -> Result<(i64, Option<String>, bool)> {
    Ok(sqlx::query_as(
        "SELECT id, last_error, acknowledged_at IS NOT NULL FROM webhook_inbox WHERE source_event = 'ever_one:' || $1",
    )
    .bind(event_id)
    .fetch_one(&api.sys)
    .await?)
}

async fn items(api: &Api, kind: &str, instance: Uuid) -> Result<Vec<(Uuid, String)>> {
    Ok(sqlx::query_as(
        "SELECT provider_id, severity FROM needs_a_look_items WHERE kind = $1 AND instance_id = $2",
    )
    .bind(kind)
    .bind(instance)
    .fetch_all(&api.sys)
    .await?)
}

fn ca(name: &str) -> Result<CertifiedIssuer<'static, KeyPair>> {
    let mut params = CertificateParams::default();
    let mut dn = DistinguishedName::new();
    dn.push(DnType::CommonName, name);
    params.distinguished_name = dn;
    params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    Ok(CertifiedIssuer::self_signed(params, KeyPair::generate()?)?)
}

fn issue(
    ca: &CertifiedIssuer<'static, KeyPair>,
    san: SanType,
    serial: &[u8],
) -> Result<(String, String)> {
    let mut params = CertificateParams::default();
    params.subject_alt_names = vec![san];
    params.serial_number = Some(SerialNumber::from_slice(serial));
    let key = KeyPair::generate()?;
    let cert = params.signed_by(&key, ca)?;
    Ok((cert.pem(), key.serialize_pem()))
}

async fn instance_of(api: &Api, code: &str) -> Result<(Uuid, Uuid)> {
    sqlx::query_as::<_, (Uuid, Uuid)>(
        "SELECT i.id, i.org_id FROM agent_instances i JOIN engagements e ON e.id = i.engagement_id \
         WHERE e.code = $1 ORDER BY i.ordinal, i.id LIMIT 1",
    )
    .bind(code)
    .fetch_one(&api.sys)
    .await
    .with_context(|| format!("instance of {code}"))
}

async fn configured(signer: &Signer) -> Result<Api> {
    Api::with_env(&[
        ("EVER_OPS_EVER_ONE_EVENTS_TOKEN", TOKEN),
        ("EVER_OPS_EVER_ONE_EVENTS_KEYS", &signer.public()),
    ])
    .await
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn pushed_events_are_authenticated_tenant_checked_and_applied_in_order() -> Result<()> {
    let signer = Signer::new()?;
    let api = configured(&signer).await?;
    let t = api.world.t.clone();
    let (a_inst, a_org) = instance_of(&api, "FX-A-01").await?;
    let (b_inst, _) = instance_of(&api, "FX-B-01").await?;
    let a_new = sibling(&api, a_inst, 2, "provisioning").await?;
    machine(&api, a_inst, "m-a").await?;
    machine(&api, a_new, "m-a2").await?;
    machine(&api, b_inst, "m-b").await?;
    let jobs = ever_ops_worker::Jobs::default();
    let now = OffsetDateTime::now_utc();
    let secs = |s: i64| now + time::Duration::seconds(s);

    // ── authentication and shape ───────────────────────────────────────────────────────────────────
    let running = event(
        "evt-a2-running",
        "machine.running",
        secs(1),
        Some("m-a2"),
        Some(a_new),
        t.provider_a,
        Some(a_org),
        &json!({ "provider_server_id": "hz-123", "ipv4": "203.0.113.7" }),
    );
    let (ts, sig) = signer.headers(&running, now.unix_timestamp());
    let (old_ts, old_sig) = signer.headers(&running, now.unix_timestamp() - 600);
    let (f_ts, f_sig) = Signer::new()?.headers(&running, now.unix_timestamp());
    for (what, req, code) in [
        (
            "no token (control)",
            Req::anonymous()
                .header("ever-one-timestamp", &ts)
                .header("ever-one-signature", &sig),
            "service_token_invalid",
        ),
        (
            "a wrong token (control)",
            Req::as_("not-the-token")
                .header("ever-one-timestamp", &ts)
                .header("ever-one-signature", &sig),
            "service_token_invalid",
        ),
        (
            "the token without a signature (control)",
            Req::as_(TOKEN).header("ever-one-timestamp", &ts),
            "signature_invalid",
        ),
        (
            "a stale signature (control)",
            Req::as_(TOKEN)
                .header("ever-one-timestamp", &old_ts)
                .header("ever-one-signature", &old_sig),
            "signature_invalid",
        ),
        (
            "another key's signature — a leaked token alone forges nothing (control)",
            Req::as_(TOKEN)
                .header("ever-one-timestamp", &f_ts)
                .header("ever-one-signature", &f_sig),
            "signature_invalid",
        ),
    ] {
        expect(
            &api.post(PATH, req.json(running.clone())).await?,
            StatusCode::UNAUTHORIZED,
            Some(code),
            what,
        )?;
    }
    let mut bad = running.clone();
    bad["type"] = json!("running");
    expect(
        &push(&api, &signer, bad).await?,
        StatusCode::UNPROCESSABLE_ENTITY,
        Some("validation"),
        "not a contract event type (control)",
    )?;
    expect(
        &push(&api, &signer, json!({ "hello": "world" })).await?,
        StatusCode::UNPROCESSABLE_ENTITY,
        Some("validation"),
        "not the envelope (control)",
    )?;

    // ── tenancy: one tenant's event never touches another's rows ────────────────────────────────────
    let none = json!({});
    for (what, e) in [
        (
            "A's tenant naming B's instance",
            event(
                "evt-x1",
                "machine.destroyed",
                secs(1),
                None,
                Some(b_inst),
                t.provider_a,
                None,
                &none,
            ),
        ),
        (
            "A's tenant naming B's machine",
            event(
                "evt-x2",
                "machine.destroyed",
                secs(1),
                Some("m-b"),
                None,
                t.provider_a,
                None,
                &none,
            ),
        ),
        (
            "B's machine under its instance but A's client",
            event(
                "evt-x3",
                "machine.destroyed",
                secs(1),
                Some("m-b"),
                Some(b_inst),
                t.provider_b,
                Some(a_org),
                &none,
            ),
        ),
        (
            "B's machine alone with A's client",
            event(
                "evt-x6",
                "machine.running",
                secs(1),
                Some("m-b"),
                None,
                t.provider_b,
                Some(a_org),
                &none,
            ),
        ),
        (
            "an unknown tenant",
            event(
                "evt-x4",
                "quota.warning",
                secs(1),
                None,
                None,
                Uuid::now_v7(),
                None,
                &none,
            ),
        ),
        (
            "A's machine under A's other instance",
            event(
                "evt-x5",
                "machine.destroyed",
                secs(1),
                Some("m-a"),
                Some(a_new),
                t.provider_a,
                Some(a_org),
                &none,
            ),
        ),
    ] {
        expect(
            &push(&api, &signer, e).await?,
            StatusCode::UNPROCESSABLE_ENTITY,
            Some("tenant_mismatch"),
            what,
        )?;
    }
    let refused: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM webhook_inbox WHERE source = 'ever_one' AND source_event LIKE 'ever_one:evt-x%'",
    )
    .fetch_one(&api.sys)
    .await?;
    ensure!(refused == 0, "a refused event is never stored");

    // ── stored once; applied in Ever One's order per instance ───────────────────────────────────────
    let first = push(&api, &signer, running.clone()).await?;
    expect(&first, StatusCode::ACCEPTED, None, "machine.running")?;
    ensure!(first.json["stored"] == true, "{}", first.json);
    let again = push(&api, &signer, running).await?;
    ensure!(
        again.status == StatusCode::ACCEPTED && again.json["stored"] == false,
        "a redelivery stores nothing: {}",
        again.json
    );
    // identity issued (at 2) arrives after the machine already failed (at 3): applied by `at`, so the instance enrols
    // first and then fails — the reverse order would leave it `enrolling`
    stored(
        &api,
        &signer,
        event(
            "evt-a2-failed",
            "machine.failed",
            secs(3),
            Some("m-a2"),
            Some(a_new),
            t.provider_a,
            Some(a_org),
            &json!({ "step": "P7", "code": "tailnet_timeout", "detail": "nul\u{0}inside" }),
        ),
    )
    .await?;
    stored(
        &api,
        &signer,
        event(
            "evt-a2-identity",
            "machine.identity_issued",
            secs(2),
            Some("m-a2"),
            Some(a_new),
            t.provider_a,
            Some(a_org),
            &json!({ "serial": "0A:1B", "expires_at": "2030-01-01T00:00:00Z" }),
        ),
    )
    .await?;
    run_jobs(&api, &jobs).await?;
    let (serial, m_state, server, ip): (Option<String>, String, Option<String>, Option<String>) =
        sqlx::query_as(
            "SELECT i.cert_serial, m.state, m.provider_server_id, host(m.ipv4) FROM agent_instances i \
             JOIN machines m ON m.id = i.machine_id WHERE i.id = $1",
        )
        .bind(a_new)
        .fetch_one(&api.sys)
        .await?;
    ensure!(
        serial.as_deref() == Some("a1b")
            && m_state == "failed"
            && server.as_deref() == Some("hz-123")
            && ip.as_deref() == Some("203.0.113.7"),
        "{serial:?} {m_state} {server:?} {ip:?}"
    );
    let path: Vec<String> = sqlx::query_scalar(
        "SELECT to_state::text FROM instance_state_transitions WHERE instance_id = $1 AND actor = 'platform' ORDER BY id",
    )
    .bind(a_new)
    .fetch_all(&api.sys)
    .await?;
    ensure!(path == ["enrolling", "failed"], "{path:?}");
    ensure!(
        items(&api, "provision_failed", a_new).await? == [(t.provider_a, "critical".to_owned())],
        "provision_failed for A's provider"
    );
    let detail: String = sqlx::query_scalar(
        "SELECT state_detail->>'detail' FROM machines WHERE platform_machine_id = 'm-a2'",
    )
    .fetch_one(&api.sys)
    .await?;
    ensure!(
        !detail.contains('\0') && detail.contains('\u{fffd}'),
        "NUL never reaches Postgres: {detail:?}"
    );
    let unacked: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM webhook_inbox WHERE source = 'ever_one' AND acknowledged_at IS NULL",
    )
    .fetch_one(&api.sys)
    .await?;
    ensure!(unacked == 0, "every stored event is acknowledged");

    // ── a late, older event never rolls a newer fact back ───────────────────────────────────────────
    stored(
        &api,
        &signer,
        event(
            "evt-a-stopped",
            "machine.stopped",
            secs(20),
            Some("m-a"),
            Some(a_inst),
            t.provider_a,
            Some(a_org),
            &none,
        ),
    )
    .await?;
    run_jobs(&api, &jobs).await?;
    stored(
        &api,
        &signer,
        event(
            "evt-a-running-late",
            "machine.running",
            secs(10),
            Some("m-a"),
            Some(a_inst),
            t.provider_a,
            Some(a_org),
            &none,
        ),
    )
    .await?;
    run_jobs(&api, &jobs).await?;
    ensure!(
        mirror_state(&api, "m-a").await? == "stopped",
        "a late running never undoes a newer stop"
    );
    stored(
        &api,
        &signer,
        event(
            "evt-a2-identity-old",
            "machine.identity_issued",
            secs(1),
            Some("m-a2"),
            Some(a_new),
            t.provider_a,
            Some(a_org),
            &json!({ "serial": "FF" }),
        ),
    )
    .await?;
    run_jobs(&api, &jobs).await?;
    let serial: Option<String> =
        sqlx::query_scalar("SELECT cert_serial FROM agent_instances WHERE id = $1")
            .bind(a_new)
            .fetch_one(&api.sys)
            .await?;
    ensure!(
        serial.as_deref() == Some("a1b"),
        "an older identity event never replaces the serial: {serial:?}"
    );

    // ── the serial the event recorded is the one the instance role accepts (real mTLS) ─────────────
    let instance_ca = ca("test Instance CA")?;
    let (server_cert, server_key) = issue(
        &instance_ca,
        SanType::DnsName(Ia5String::try_from("localhost")?),
        &[0x11; 16],
    )?;
    let san = |id: Uuid| -> Result<SanType> {
        Ok(SanType::URI(Ia5String::try_from(format!(
            "spiffe://one.ever.co/instance/{id}"
        ))?))
    };
    // the failed instance gets back to enrolling (a staff retry) to prove the serial path end to end
    sqlx::query("UPDATE agent_instances SET state = 'enrolling' WHERE id = $1")
        .bind(a_new)
        .execute(&api.sys)
        .await?;
    let (ok_cert, ok_key) = issue(&instance_ca, san(a_new)?, &[0x0a, 0x1b])?;
    let (other_cert, other_key) = issue(&instance_ca, san(a_new)?, &[0x0c, 0x1b])?;
    let tls = ever_ops_api::instance::InstanceTls::from_pem(
        server_cert.as_bytes(),
        server_key.as_bytes(),
        instance_ca.pem().as_bytes(),
    )
    .map_err(anyhow::Error::msg)?;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let port = listener.local_addr()?.port();
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    let server = tokio::spawn(ever_ops_api::instance::serve_mtls(
        listener,
        api.instance.clone(),
        tls,
        async {
            let _ = stopped.await;
        },
    ));
    let client = |cert: &str, key: &str| -> Result<reqwest::Client> {
        Ok(reqwest::Client::builder()
            .tls_certs_only([reqwest::Certificate::from_pem(
                instance_ca.pem().as_bytes(),
            )?])
            .identity(reqwest::Identity::from_pem(
                format!("{cert}\n{key}").as_bytes(),
            )?)
            .timeout(Duration::from_secs(10))
            .build()?)
    };
    let url = format!("https://localhost:{port}/v1/instance/meter-events");
    let ok = client(&ok_cert, &ok_key)?
        .post(&url)
        .json(&json!({ "events": [] }))
        .send()
        .await?;
    ensure!(
        ok.status() == 200,
        "the recorded serial is accepted: {}",
        ok.status()
    );
    let other = client(&other_cert, &other_key)?
        .post(&url)
        .json(&json!({ "events": [] }))
        .send()
        .await?;
    ensure!(
        other.status() == 403,
        "another serial of the same CA is refused (control): {}",
        other.status()
    );
    let _ = stop.send(());
    let _ = server.await;

    // ── destroy → archiving; the wipe needs a current verified export ───────────────────────────────
    for e in [
        event(
            "evt-a-wipe-early",
            "wipe.completed",
            secs(30),
            None,
            Some(a_inst),
            t.provider_a,
            Some(a_org),
            &none,
        ),
        event(
            "evt-a-destroyed",
            "machine.destroyed",
            secs(25),
            Some("m-a"),
            Some(a_inst),
            t.provider_a,
            Some(a_org),
            &json!({ "export_id": "exp-1", "audit_id": "aud-1" }),
        ),
    ] {
        stored(&api, &signer, e).await?;
    }
    run_jobs(&api, &jobs).await?;
    ensure!(
        state_of(&api, a_inst).await? == "archiving",
        "destroyed → archiving"
    );
    ensure!(
        items(&api, "wipe_without_export", a_inst).await?
            == [(t.provider_a, "critical".to_owned())],
        "a wipe without a verified export is a critical item (control)"
    );
    // an export Ever One verified before the instance last worked never covers a wipe (control); a fresh instance's
    // verified export lets the wipe end it. The fixture's seeded work (2026-11-02 08:30Z) is in the past once the
    // wall clock passes it, so the control records work an hour after the export instead of relying on the date.
    sqlx::query(
        "INSERT INTO instance_state_transitions (instance_id, from_state, to_state, actor, at) \
         VALUES ($1, 'ready', 'working', 'worker', $2)",
    )
    .bind(a_inst)
    .bind(secs(3600))
    .execute(&api.sys)
    .await?;
    let wipe_pair = |who: Uuid, prefix: &str, at: i64| {
        [
            event(
                &format!("{prefix}-export"),
                "export.verified",
                secs(at),
                None,
                Some(who),
                t.provider_a,
                Some(a_org),
                &json!({ "export_id": format!("{prefix}-exp"), "file_count": 3, "bytes": 1024 }),
            ),
            event(
                &format!("{prefix}-wipe"),
                "wipe.completed",
                secs(at + 1),
                None,
                Some(who),
                t.provider_a,
                Some(a_org),
                &json!({}),
            ),
        ]
    };
    for e in wipe_pair(a_inst, "evt-a", 31) {
        stored(&api, &signer, e).await?;
    }
    run_jobs(&api, &jobs).await?;
    ensure!(
        state_of(&api, a_inst).await? == "archiving",
        "an export older than the instance's last work never covers a wipe (control)"
    );
    let fresh = sibling(&api, a_inst, 5, "archiving").await?;
    for e in wipe_pair(fresh, "evt-f", 33) {
        stored(&api, &signer, e).await?;
    }
    run_jobs(&api, &jobs).await?;
    ensure!(
        state_of(&api, fresh).await? == "destroyed",
        "wiped after the verified export"
    );

    let uncovered = api.contract.uncovered_where(|o| o.template == PATH);
    ensure!(uncovered.is_empty(), "never exercised: {uncovered:?}");
    Ok(())
}

fn spec(instance: Uuid, tenant: Uuid, client: Uuid) -> MachineSpec {
    MachineSpec {
        instance_id: instance.to_string(),
        tenant_id: tenant.to_string(),
        client_id: Some(client.to_string()),
        labels: std::collections::BTreeMap::from([("engagement".to_owned(), Some("e".to_owned()))]),
        managed: false,
        mode: Mode::Production,
        residency: "eu".to_owned(),
        backend: "auto".to_owned(),
        target_id: None,
        machine: MachineRequest::default(),
        egress_allow: None,
        image: ImageChoice::default(),
        enrollment: EnrollmentToken {
            token: "etie_test".to_owned(),
            expires_at: time::macros::datetime!(2030-01-01 0:00 UTC),
        },
    }
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn pulled_events_views_resumes_foreign_machines_and_stuck_events() -> Result<()> {
    let signer = Signer::new()?;
    let api = configured(&signer).await?;
    let t = api.world.t.clone();
    let (a_inst, a_org) = instance_of(&api, "FX-A-01").await?;
    let (b_inst, b_org) = instance_of(&api, "FX-B-01").await?;
    let now = OffsetDateTime::now_utc();
    let secs = |s: i64| now + time::Duration::seconds(s);
    let none = json!({});

    // Ever One (the in-memory fake) holds a machine for a provisioning instance of A, mirrored by Ever Ops
    let fake = Arc::new(ever_ops_plugin_platform_fake::FakeProvisioner::new());
    let p: Arc<dyn Provisioner> = fake.clone();
    p.ensure_tenant(&t.provider_a.to_string(), "k").await?;
    let a_new = sibling(&api, a_inst, 2, "provisioning").await?;
    let m1 = p
        .create_machine(&spec(a_new, t.provider_a, a_org), "k1")
        .await?
        .machine_id;
    machine(&api, a_new, &m1).await?;
    fake.issue_identity(&m1, "00:C0:FF:EE")?;
    // a forged event in Ever One's stream (another tenant naming B's instance) is skipped
    fake.push_event(
        EventStream::Inference,
        serde_json::from_value::<Event>(event(
            "evt-b-forged",
            "budget.hard",
            secs(1),
            None,
            Some(b_inst),
            t.provider_a,
            None,
            &none,
        ))?,
    );
    fake.push_event(
        EventStream::Inference,
        serde_json::from_value::<Event>(event(
            "evt-b-budget",
            "budget.hard",
            secs(2),
            None,
            Some(b_inst),
            t.provider_b,
            Some(b_org),
            &json!({ "attention": "needs_look" }),
        ))?,
    );

    let outcomes = ever_ops_domain_instances::platform_events::pull(&api.sys, fake.as_ref()).await;
    let names: Vec<(&str, &str)> = outcomes
        .iter()
        .map(|(s, o)| (s.as_str(), o.as_str()))
        .collect();
    ensure!(
        names == [("provisioner", "ok"), ("inference", "ok")],
        "{names:?}"
    );
    let cursors: Vec<(String, String)> =
        sqlx::query_as("SELECT stream, cursor FROM ever_one_event_cursors ORDER BY stream")
            .fetch_all(&api.sys)
            .await?;
    // creating + running from the create, identity_issued + ready from the identity; the inference stream holds 2
    ensure!(
        cursors
            == [
                ("inference".to_owned(), "2".to_owned()),
                ("provisioner".to_owned(), "4".to_owned())
            ],
        "the cursors moved to the end of each stream: {cursors:?}"
    );
    let forged_rows: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM webhook_inbox WHERE source_event = 'ever_one:evt-b-forged'",
    )
    .fetch_one(&api.sys)
    .await?;
    ensure!(
        forged_rows == 0,
        "a pulled event of another tenant is skipped (control)"
    );

    // the identity event carries no serial: it comes from Ever One's machine view
    let with_ever_one = ever_ops_worker::Jobs {
        provisioner: Some(p.clone()),
        ..Default::default()
    };
    run_jobs(&api, &with_ever_one).await?;
    let (state, serial): (String, Option<String>) =
        sqlx::query_as("SELECT state::text, cert_serial FROM agent_instances WHERE id = $1")
            .bind(a_new)
            .fetch_one(&api.sys)
            .await?;
    ensure!(
        state == "enrolling" && serial.as_deref() == Some("c0ffee"),
        "{state} {serial:?}"
    );
    ensure!(
        items(&api, "budget_stop", b_inst).await? == [(t.provider_b, "warn".to_owned())],
        "the provider's item"
    );
    let to_buyer: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM ops_outbox WHERE (topic LIKE 'org:%' OR topic LIKE 'webhooks:org:%') \
         AND data::text LIKE '%budget%'",
    )
    .fetch_one(&api.sys)
    .await?;
    ensure!(to_buyer == 0, "nothing about the budget reaches the buyer");

    // ── a resume: the instance moves to the new machine; the old machine's events touch only its mirror ─
    let m2 = p
        .create_machine(&spec(a_new, t.provider_a, a_org), "k2")
        .await?
        .machine_id;
    fake.push_event(
        EventStream::Provisioner,
        serde_json::from_value::<Event>(event(
            "evt-a2-resumed",
            "machine.resumed",
            secs(40),
            Some(&m2),
            Some(a_new),
            t.provider_a,
            Some(a_org),
            &json!({ "previous_machine_id": m1 }),
        ))?,
    );
    let more = ever_ops_domain_instances::platform_events::pull(&api.sys, fake.as_ref()).await;
    ensure!(more.iter().all(|(_, o)| o.as_str() == "ok"), "{more:?}");
    run_jobs(&api, &with_ever_one).await?;
    let now_on: String = sqlx::query_scalar(
        "SELECT m.platform_machine_id FROM agent_instances i JOIN machines m ON m.id = i.machine_id WHERE i.id = $1",
    )
    .bind(a_new)
    .fetch_one(&api.sys)
    .await?;
    ensure!(
        now_on == m2,
        "the instance moved to the resumed machine: {now_on}"
    );
    stored(
        &api,
        &signer,
        event(
            "evt-a2-old-destroyed",
            "machine.destroyed",
            secs(41),
            Some(&m1),
            Some(a_new),
            t.provider_a,
            Some(a_org),
            &none,
        ),
    )
    .await?;
    run_jobs(&api, &with_ever_one).await?;
    ensure!(
        mirror_state(&api, &m1).await? == "deleted",
        "the old machine's mirror is deleted"
    );
    ensure!(
        state_of(&api, a_new).await? == "enrolling",
        "the old machine's destruction never archives the instance on its new machine"
    );
    let (_, outcome, acked) = inbox_of(&api, "evt-a2-old-destroyed").await?;
    ensure!(
        acked && outcome.as_deref() == Some("not_current_machine"),
        "{outcome:?}"
    );

    // ── an event of a machine not mirrored yet waits for the provisioning job, then is given up with an item ─
    let unmirrored = sibling(&api, a_inst, 3, "provisioning").await?;
    stored(
        &api,
        &signer,
        event(
            "evt-u-running",
            "machine.running",
            secs(50),
            Some("m-unmirrored"),
            Some(unmirrored),
            t.provider_a,
            Some(a_org),
            &none,
        ),
    )
    .await?;
    let (id, _, _) = inbox_of(&api, "evt-u-running").await?;
    let waited =
        ever_ops_domain_instances::platform_events::handle(&api.sys, Some(p.as_ref()), id, 1).await;
    ensure!(
        matches!(waited, Err(ever_ops_domain_instances::provision::JobError::Retry(ref w)) if w.contains("machine_not_mirrored")),
        "{waited:?}"
    );
    let (_, why, acked) = inbox_of(&api, "evt-u-running").await?;
    ensure!(
        !acked && why.as_deref() == Some("machine_not_mirrored"),
        "{why:?}"
    );
    let gave_up = ever_ops_domain_instances::platform_events::handle(
        &api.sys,
        Some(p.as_ref()),
        id,
        ever_ops_domain_instances::platform_events::GIVE_UP_ATTEMPTS,
    )
    .await;
    ensure!(gave_up.is_ok(), "{gave_up:?}");
    let (_, why, acked) = inbox_of(&api, "evt-u-running").await?;
    ensure!(
        acked && why.as_deref() == Some("gave_up: machine_not_mirrored"),
        "{why:?}"
    );
    ensure!(
        items(&api, "platform_event_stuck", unmirrored).await?
            == [(t.provider_a, "warn".to_owned())],
        "a stuck event raises an item"
    );

    // ── an identity without a serial and no Ever One configured: parked, nothing guessed ─────────────
    let parked = sibling(&api, a_inst, 4, "provisioning").await?;
    machine(&api, parked, "m-parked").await?;
    stored(
        &api,
        &signer,
        event(
            "evt-p-identity",
            "machine.identity_issued",
            secs(60),
            Some("m-parked"),
            Some(parked),
            t.provider_a,
            Some(a_org),
            &none,
        ),
    )
    .await?;
    let (id, _, _) = inbox_of(&api, "evt-p-identity").await?;
    let no_view = ever_ops_domain_instances::platform_events::handle(&api.sys, None, id, 1).await;
    ensure!(
        matches!(
            no_view,
            Err(ever_ops_domain_instances::provision::JobError::Park(_))
        ),
        "{no_view:?}"
    );
    ensure!(
        state_of(&api, parked).await? == "provisioning",
        "nothing applied without the serial"
    );
    Ok(())
}

#[tokio::test]
async fn without_the_token_and_keys_the_route_does_not_exist() -> Result<()> {
    let api = Api::new().await?;
    let a = api
        .post(
            PATH,
            Req::as_(TOKEN).json(json!({ "id": "evt", "type": "machine.running" })),
        )
        .await?;
    ensure!(a.status == StatusCode::NOT_FOUND, "{} {}", a.status, a.json);
    Ok(())
}
