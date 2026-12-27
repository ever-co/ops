// SPDX-License-Identifier: Apache-2.0
#![allow(
    clippy::print_stderr,
    reason = "the suite prints its evidence: operation counts"
)]
//! Instance identity + meter ingest + hours / balance / payout reads (api-spec §5.2,
//! §5A.4, §5A.6, §7).
//!
//! The instance role is served over **real mTLS** here: a throwaway Instance CA (rcgen) issues the
//! listener's certificate and an instance certificate with the URI SAN
//! `spiffe://one.ever.co/instance/<id>`; the client is `reqwest` with that identity. Known-bad
//! controls: no client certificate and a certificate of another CA never reach a handler (TLS
//! refuses them); a CA-valid certificate whose serial Ever Ops did not record, or of a destroyed
//! instance, answers `403 instance_refused`; an event naming another instance is rejected and
//! recorded as an `identity_mismatch` anomaly.

use std::time::Duration;

use anyhow::{Context, Result, ensure};
use axum::http::StatusCode;
use ever_ops_integration_tests::api::{Answer, Api, Req};
use rcgen::string::Ia5String;
use rcgen::{
    BasicConstraints, CertificateParams, CertifiedIssuer, DistinguishedName, DnType, IsCa, KeyPair,
    SanType, SerialNumber,
};
use serde_json::{Value, json};
use uuid::Uuid;

fn expect(a: &Answer, status: StatusCode, what: &str) -> Result<()> {
    ensure!(
        a.status == status,
        "{what}: expected {status}, got {} {}",
        a.status,
        a.json
    );
    Ok(())
}

struct Pki {
    ca: CertifiedIssuer<'static, KeyPair>,
}

impl Pki {
    fn new(name: &str) -> Result<Self> {
        let mut params = CertificateParams::default();
        let mut dn = DistinguishedName::new();
        dn.push(DnType::CommonName, name);
        params.distinguished_name = dn;
        params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        Ok(Self {
            ca: CertifiedIssuer::self_signed(params, KeyPair::generate()?)?,
        })
    }

    /// `(certificate PEM, key PEM)` for `sans`, with `serial`.
    fn issue(&self, sans: Vec<SanType>, serial: &[u8]) -> Result<(String, String)> {
        let mut params = CertificateParams::default();
        params.subject_alt_names = sans;
        params.serial_number = Some(SerialNumber::from_slice(serial));
        let key = KeyPair::generate()?;
        let cert = params.signed_by(&key, &self.ca)?;
        Ok((cert.pem(), key.serialize_pem()))
    }
}

fn instance_san(id: Uuid) -> Result<SanType> {
    Ok(SanType::URI(Ia5String::try_from(format!(
        "spiffe://one.ever.co/instance/{id}"
    ))?))
}

fn client(ca_pem: &str, identity: Option<(&str, &str)>) -> Result<reqwest::Client> {
    let mut b = reqwest::Client::builder()
        .tls_certs_only([reqwest::Certificate::from_pem(ca_pem.as_bytes())?])
        .timeout(Duration::from_secs(10));
    if let Some((cert, key)) = identity {
        b = b.identity(reqwest::Identity::from_pem(
            format!("{cert}\n{key}").as_bytes(),
        )?);
    }
    Ok(b.build()?)
}

fn event(
    instance: Uuid,
    boot: Uuid,
    seq: u64,
    state: &str,
    prev: Option<&str>,
    task: Option<Uuid>,
) -> Value {
    let mut e = json!({
        "schema": "ever-tech.meter.v1", "event_id": ulid_like(boot, seq), "instance_id": instance,
        "boot_id": boot, "seq": seq, "kind": "state_change", "state": state, "occurred_at": "2026-11-03T10:00:00Z",
        "mono_ms": seq * 60_000, "release": "fx-a-automated@1.0.0", "runtime": "claude-code"
    });
    if let Some(p) = prev {
        e["prev_state"] = json!(p);
    }
    if let Some(t) = task {
        e["task_id"] = json!(t);
        e["reason"] = json!("task_started");
    }
    if state == "waiting" {
        e["reason"] = json!("client_reply");
    }
    e
}

fn ulid_like(boot: Uuid, seq: u64) -> String {
    format!("01J{}{seq:04}", &boot.simple().to_string()[..19]).to_uppercase()
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn instance_mtls_meter_ingest_and_hours_balance_payouts() -> Result<()> {
    let api = Api::new().await?;
    let t = api.world.t.clone();
    let a_inst: Uuid = sqlx::query_scalar(
        "SELECT i.id FROM agent_instances i JOIN engagements e ON e.id = i.engagement_id WHERE e.code = 'FX-A-01'",
    )
    .fetch_one(&api.sys)
    .await?;
    let b_inst: Uuid = sqlx::query_scalar(
        "SELECT i.id FROM agent_instances i JOIN engagements e ON e.id = i.engagement_id WHERE e.code = 'FX-B-01' ORDER BY i.id LIMIT 1",
    )
    .fetch_one(&api.sys)
    .await?;

    // ── PKI: Ever One's Instance CA (throwaway), the listener, two instances ────────────────────────
    let pki = Pki::new("test Instance CA")?;
    let ca_pem = pki.ca.pem();
    let (server_cert, server_key) = pki.issue(
        vec![SanType::DnsName(Ia5String::try_from("localhost")?)],
        &[0x11; 16],
    )?;
    let serial_a = [0x0a; 16];
    let (a_cert, a_key) = pki.issue(vec![instance_san(a_inst)?], &serial_a)?;
    let (b_cert, b_key) = pki.issue(vec![instance_san(b_inst)?], &[0x0b; 16])?;
    // Enrollment would record the serial (enrollment is not built yet): the test records A's only.
    sqlx::query("UPDATE agent_instances SET cert_serial = $2 WHERE id = $1")
        .bind(a_inst)
        .bind(hex::encode(serial_a))
        .execute(&api.sys)
        .await?;
    let tls = ever_ops_api::instance::InstanceTls::from_pem(
        server_cert.as_bytes(),
        server_key.as_bytes(),
        ca_pem.as_bytes(),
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
    let url = format!("https://localhost:{port}/v1/instance/meter-events");

    // ── meter ingest as instance A ─────────────────────────────────────────────────────────────────
    let a = client(&ca_pem, Some((&a_cert, &a_key)))?;
    let boot = Uuid::now_v7();
    let task = Uuid::now_v7();
    let batch = json!({ "events": [
        event(a_inst, boot, 1, "working", Some("ready"), Some(task)),
        event(a_inst, boot, 2, "waiting", Some("working"), None),
        event(a_inst, boot, 3, "ready", Some("waiting"), None),
    ]});
    let res = a.post(&url).json(&batch).send().await?;
    ensure!(res.status() == 200, "ingest: {}", res.status());
    let ack: Value = res.json().await?;
    ensure!(
        ack["acked"][boot.to_string()] == 3
            && ack["rejected"].as_array().is_some_and(Vec::is_empty),
        "{ack}"
    );
    api.contract
        .check(
            "POST",
            "/v1/instance/meter-events",
            200,
            "application/json",
            &ack,
        )
        .map_err(anyhow::Error::msg)?;
    // A replay is acknowledged again and stored once.
    let again: Value = a.post(&url).json(&batch).send().await?.json().await?;
    ensure!(again["acked"][boot.to_string()] == 3, "{again}");
    let stored: i64 =
        sqlx::query_scalar("SELECT count(*) FROM meter_events WHERE instance_id = $1")
            .bind(a_inst)
            .fetch_one(&api.sys)
            .await?;
    ensure!(stored == 3, "stored once: {stored}");
    let dirty: i64 = sqlx::query_scalar("SELECT count(*) FROM meter_dirty WHERE instance_id = $1")
        .bind(a_inst)
        .fetch_one(&api.sys)
        .await?;
    ensure!(dirty == 1, "marked for the fold");
    // Rejections: another instance's event, a conflicting (boot, seq), a rule the contract breaks.
    let mut conflict = event(a_inst, boot, 2, "waiting", Some("working"), None);
    conflict["event_id"] = json!("01JC0NF1C7C0NF1C7C0NF1C702");
    let mut broken = event(a_inst, boot, 4, "working", Some("ready"), None); // working without task_id
    broken["event_id"] = json!("01JBR0KENBR0KENBR0KENBR004");
    let mixed = json!({ "events": [ event(b_inst, boot, 5, "ready", Some("waiting"), None), conflict, broken ] });
    let res: Value = a.post(&url).json(&mixed).send().await?.json().await?;
    let reasons: Vec<String> = res["rejected"]
        .as_array()
        .context("rejected")?
        .iter()
        .filter_map(|r| r["reason"].as_str().map(ToOwned::to_owned))
        .collect();
    ensure!(reasons.len() == 3, "{res}");
    let anomalies: Vec<String> =
        sqlx::query_scalar("SELECT kind FROM meter_anomalies WHERE instance_id = $1 ORDER BY id")
            .bind(a_inst)
            .fetch_all(&api.sys)
            .await?;
    ensure!(
        anomalies == ["identity_mismatch", "payload_conflict", "event_rejected"],
        "{anomalies:?}"
    );

    // ── known-bad controls: identity ───────────────────────────────────────────────────────────────
    ensure!(
        client(&ca_pem, None)?
            .post(&url)
            .json(&batch)
            .send()
            .await
            .is_err(),
        "no client certificate: the TLS handshake refuses"
    );
    let rogue = Pki::new("rogue CA")?;
    let (r_cert, r_key) = rogue.issue(vec![instance_san(a_inst)?], &serial_a)?;
    ensure!(
        client(&ca_pem, Some((&r_cert, &r_key)))?
            .post(&url)
            .json(&batch)
            .send()
            .await
            .is_err(),
        "another CA's certificate: the TLS handshake refuses"
    );
    let b = client(&ca_pem, Some((&b_cert, &b_key)))?;
    let refused = b.post(&url).json(&json!({ "events": [] })).send().await?;
    ensure!(refused.status() == 403, "a serial Ever Ops never recorded");
    let body: Value = refused.json().await?;
    ensure!(body["code"] == "instance_refused", "{body}");
    sqlx::query("UPDATE agent_instances SET cert_serial = $2 WHERE id = $1")
        .bind(a_inst)
        .bind("ffff")
        .execute(&api.sys)
        .await?;
    let rotated = a.post(&url).json(&json!({ "events": [] })).send().await?;
    ensure!(
        rotated.status() == 403,
        "a certificate that is no longer the current one"
    );
    sqlx::query("UPDATE agent_instances SET cert_serial = $2 WHERE id = $1")
        .bind(a_inst)
        .bind(hex::encode(serial_a))
        .execute(&api.sys)
        .await?;
    // The acknowledgement never runs ahead of a gap: seq 1, 2, 4 → acked 2; then 3 → acked 4; a refused
    // seq counts as settled (the runtime never retries it): 5 refused, 6 stored → acked 6.
    let boot2 = Uuid::now_v7();
    let ev = |seq: u64| event(a_inst, boot2, seq, "ready", Some("waiting"), None);
    let r: Value = a
        .post(&url)
        .json(&json!({ "events": [ev(1), ev(2), ev(4)] }))
        .send()
        .await?
        .json()
        .await?;
    ensure!(
        r["acked"][boot2.to_string()] == 2,
        "a gap holds the ack: {r}"
    );
    let r: Value = a
        .post(&url)
        .json(&json!({ "events": [ev(3)] }))
        .send()
        .await?
        .json()
        .await?;
    ensure!(r["acked"][boot2.to_string()] == 4, "the gap closed: {r}");
    let mut refused5 = event(a_inst, boot2, 5, "working", Some("ready"), None); // working without task_id
    refused5["event_id"] = json!(ulid_like(boot2, 5));
    let r: Value = a
        .post(&url)
        .json(&json!({ "events": [refused5, ev(6)] }))
        .send()
        .await?
        .json()
        .await?;
    ensure!(
        r["acked"][boot2.to_string()] == 6 && r["rejected"].as_array().map(Vec::len) == Some(1),
        "a refused seq is settled: {r}"
    );
    // Limits: more than 500 events, more than 512 KiB.
    let many: Vec<Value> = (1..=501).map(|n| ev(1000 + n)).collect();
    let too_many = a.post(&url).json(&json!({ "events": many })).send().await?;
    ensure!(
        too_many.status() == 413,
        "501 events: {}",
        too_many.status()
    );
    let mut fat = ev(2000);
    fat["release"] = json!("x".repeat(600 * 1024));
    // The limit answers 413 from the Content-Length before reading the body; hyper may then close the
    // connection while the client still writes, which the client sees as a send error — refused either way.
    let too_big = a.post(&url).json(&json!({ "events": [fat] })).send().await;
    ensure!(
        too_big.as_ref().map_or(true, |r| r.status()
            == StatusCode::PAYLOAD_TOO_LARGE.as_u16()),
        "600 KiB: {:?}",
        too_big.map(|r| r.status())
    );
    // A failed instance is refused even with its recorded certificate.
    sqlx::query("UPDATE agent_instances SET cert_serial = $2, state = 'failed' WHERE id = $1")
        .bind(b_inst)
        .bind(hex::encode([0x0b_u8; 16]))
        .execute(&api.sys)
        .await?;
    let failed = b.post(&url).json(&json!({ "events": [] })).send().await?;
    ensure!(
        failed.status() == 403,
        "a failed instance: {}",
        failed.status()
    );
    let _ = stop.send(());
    let _ = server.await;
    // The role without mTLS (plain HTTP): every call is refused before a handler runs.
    let plain = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let plain_port = plain.local_addr()?.port();
    let plain_server = tokio::spawn(axum::serve(plain, api.instance.clone()).into_future());
    let refused = reqwest::Client::new()
        .post(format!(
            "http://127.0.0.1:{plain_port}/v1/instance/meter-events"
        ))
        .json(&batch)
        .send()
        .await?;
    ensure!(
        refused.status() == 401,
        "no certificate over plain HTTP: {}",
        refused.status()
    );
    plain_server.abort();

    // ── hours, balance (customer + provider), provider balance + payout statements ─────────────────
    let a_eng: Uuid = sqlx::query_scalar("SELECT id FROM engagements WHERE code = 'FX-A-01'")
        .fetch_one(&api.sys)
        .await?;
    let b_eng: Uuid = sqlx::query_scalar("SELECT id FROM engagements WHERE code = 'FX-B-01'")
        .fetch_one(&api.sys)
        .await?;
    let buyer = api.sign_in(&t.org_a_owner.1, "web").await?;
    let hours = api
        .get(
            &format!("/v1/client/engagements/{a_eng}/hours?from=2026-11-01&to=2026-11-30"),
            Req::as_(&buyer),
        )
        .await?;
    expect(&hours, StatusCode::OK, "hours")?;
    ensure!(hours.json["unit"] == "instance_minutes", "{}", hours.json);
    let a_team_eng: Uuid = sqlx::query_scalar("SELECT id FROM engagements WHERE code = 'FX-A-02'")
        .fetch_one(&api.sys)
        .await?;
    let team_hours = api
        .get(
            &format!("/v1/client/engagements/{a_team_eng}/hours?from=2026-11-01&to=2026-11-30"),
            Req::as_(&buyer),
        )
        .await?;
    ensure!(
        team_hours.json["unit"] == "team_minutes"
            && team_hours.json["total_min"] == 30
            && team_hours.json["days"][0]["day"] == "2026-11-02"
            && team_hours.json["by_instance"][0]["minutes"] == 30,
        "{}",
        team_hours.json
    );
    let team_bal = api
        .get(
            &format!("/v1/client/engagements/{a_team_eng}/balance"),
            Req::as_(&buyer),
        )
        .await?;
    ensure!(
        team_bal.json["purchased_min"] == 1200
            && team_bal.json["remaining_min"] == 1170
            && team_bal.json["used_min"] == 30
            && team_bal.json["pools"]
                .as_array()
                .is_some_and(|p| p.iter().any(|x| x["kind"] == "ever_now_slot")),
        "{}",
        team_bal.json
    );
    let text = team_bal.json.to_string();
    ensure!(
        !text.contains("gross") && !text.contains("fee") && !text.contains("net_minor"),
        "no money in a buyer's balance: {text}"
    );
    expect(
        &api.get(
            &format!("/v1/client/engagements/{b_eng}/hours"),
            Req::as_(&buyer),
        )
        .await?,
        StatusCode::NOT_FOUND,
        "another org's hours",
    )?;
    let bal = api
        .get(
            &format!("/v1/client/engagements/{a_eng}/balance"),
            Req::as_(&buyer),
        )
        .await?;
    expect(&bal, StatusCode::OK, "balance")?;
    ensure!(
        bal.json["channel"] == "direct"
            && bal.json.get("remaining_min").is_none()
            && bal.json["note"]
                .as_str()
                .is_some_and(|n| n.contains("outside Ever Ops")),
        "{}",
        bal.json
    );
    let owner = api.sign_in(&t.provider_a_owner.1, "web").await?;
    api.second_factor(&owner, "/v1/provider/2fa").await?;
    for path in [
        format!("/v1/provider/agency-a/engagements/{a_eng}/hours"),
        format!("/v1/provider/agency-a/engagements/{a_eng}/balance"),
        "/v1/provider/agency-a/balance".to_owned(),
        "/v1/provider/agency-a/payout-statements".to_owned(),
    ] {
        expect(
            &api.get(&path, Req::as_(&owner)).await?,
            StatusCode::OK,
            &path,
        )?;
    }
    let statements = api
        .get("/v1/provider/agency-a/payout-statements", Req::as_(&owner))
        .await?;
    let items = statements.json["items"].as_array().context("items")?;
    ensure!(
        items.len() == 1 && items[0]["period"] == "2026-10",
        "provider A's own statement only: {}",
        statements.json
    );
    {
        let id = items[0]["id"].as_str().context("id")?;
        expect(
            &api.get(
                &format!("/v1/provider/agency-a/payout-statements/{id}"),
                Req::as_(&owner),
            )
            .await?,
            StatusCode::OK,
            "statement",
        )?;
    }
    expect(
        &api.get(
            &format!("/v1/provider/agency-a/engagements/{b_eng}/balance"),
            Req::as_(&owner),
        )
        .await?,
        StatusCode::NOT_FOUND,
        "another provider's balance",
    )?;

    let uncovered = api.contract.uncovered_where(|o| {
        o.template.ends_with("/hours")
            || o.template.ends_with("/balance")
            || o.template.contains("payout-statements")
            || o.template.starts_with("/v1/instance/")
    });
    ensure!(uncovered.is_empty(), "never exercised: {uncovered:?}");
    eprintln!(
        "meter + ledger: instance mTLS, ingest, hours / balance / payouts answered per contract"
    );
    api.world.db.drop_database().await?;
    Ok(())
}
